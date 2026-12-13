//! Tournament bracket server: signed-request HTTP API over a SQLite store.

use std::sync::Arc;
use std::time::Duration;

use std::net::SocketAddr;

use anyhow::Context;
use axum::extract::ConnectInfo;
use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore};
use tower::ServiceExt;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::GovernorLayer;

pub mod accounts;
pub mod anonymise;
pub mod art;
pub mod audit;
pub mod auth;
pub mod card_view;
pub mod cards;
pub mod channel;
pub mod clips;
pub mod config;
pub mod corpus;
pub mod db;
pub mod highlights;
pub mod identity;
pub mod judge;
pub mod jwks;
pub mod ladder;
pub mod lifecycle;
pub mod link;
pub mod live;
pub mod live_demo;
pub mod live_stats;
pub mod logging;
pub mod models;
pub mod moments;
pub mod movecards;
pub mod moves;
pub mod net;
pub mod packs;
pub mod recap;
pub mod resim;
pub mod results;
pub mod review;
pub mod routes;
pub mod rules;
pub mod series;
pub mod skins;
pub mod state;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod testdata;
pub mod verify_worker;
pub mod wipe;
pub mod worker;
pub mod zitadel;

pub use config::Config;
pub use resim::{ExternalResim, NoResim, Resim, Slpcheck};
pub use state::AppState;

/// How often the rate limiter forgets peers whose quota has fully replenished.
const RATE_LIMIT_TRIM_PERIOD: Duration = Duration::from_secs(60);

/// How many times the general rate and burst the art pack's pictures get (`/art/…`).
pub const ART_RATE_FACTOR: u64 = 16;
/// How long a connection may take to send a request's headers, and how long an idle
/// keep-alive connection is kept open.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Validates `cfg`, opens the store (running migrations), assembles the router, and spawns the background
/// tasks (the judging worker when `cfg.worker_enabled`, and rate-limiter trimming). Their
/// abort handles are kept in `AppState::tasks`.
pub async fn build_app(cfg: Config, resim: Arc<dyn Resim>) -> anyhow::Result<(Router, AppState)> {
    cfg.validate().context("invalid configuration")?;
    worker::check_verifier_build(&cfg, resim.as_ref())?;
    std::fs::create_dir_all(&cfg.replay_dir)
        .with_context(|| format!("creating replay directory {}", cfg.replay_dir.display()))?;
    let db = db::open(&cfg.db_path)
        .await
        .with_context(|| format!("opening database {}", cfg.db_path.display()))?;
    resim
        .attach(&db)
        .await
        .context("attaching the verifier to the store")?;

    // Replenish one request every 1/rate_per_sec seconds, per client address (`validate`
    // checked that both rates are positive and that `trusted_proxies` parses).
    let trusted: Arc<[net::Cidr]> = net::parse_cidrs(&cfg.trusted_proxies)
        .context("trusted_proxies")?
        .into();
    let governor = GovernorConfigBuilder::default()
        .per_nanosecond(1_000_000_000 / cfg.rate_per_sec)
        .burst_size(cfg.rate_burst)
        .key_extractor(net::ClientKey {
            trusted: trusted.clone(),
        })
        .finish()
        .context("invalid rate limit: rate_per_sec and rate_burst must be positive")?;

    // The art pack's pictures have their own, larger bucket: a page of cards asks for dozens at
    // once, and they must not spend (or be refused by) the page's and the API's budget.
    let art_governor = GovernorConfigBuilder::default()
        .per_nanosecond((1_000_000_000 / cfg.rate_per_sec.saturating_mul(ART_RATE_FACTOR)).max(1))
        .burst_size(cfg.rate_burst.saturating_mul(ART_RATE_FACTOR as u32))
        .key_extractor(net::ClientKey {
            trusted: trusted.clone(),
        })
        .finish()
        .context("invalid art rate limit")?;

    let models = models::ModelStore::load(&cfg.models);
    let zitadel = match &cfg.identity {
        Some(identity) => zitadel::ZitadelApi::from_config(identity)?.map(Arc::new),
        None => None,
    };
    // The win% weights: the recap worker's, and the live stats'. Never served to pages.
    let win_model = cfg.recaps.model_path.as_deref().and_then(|path| {
        winprob::WinProb::load(path)
            .map(Arc::new)
            .map_err(|e| tracing::warn!(error = %logging::detail(&e), "win% model did not load"))
            .ok()
    });
    let live_stats = Arc::new(live_stats::LiveStats::new(win_model, models.analysis().clone(), cfg.live_moments));
    let channel = Arc::new(channel::Channel::from_config(&cfg)?);
    let corpus = corpus::Corpus::from_config(&cfg.corpus, db.clone()).map(Arc::new);
    let state = AppState {
        cfg: Arc::new(cfg),
        db,
        resim,
        wake: Arc::new(Notify::new()),
        tasks: Arc::default(),
        rejections: Arc::default(),
        started_at: db::now_unix(),
        peer_only_alarm: Arc::default(),
        live: Arc::default(),
        ladder: Arc::default(),
        hook_seen: Arc::default(),
        zitadel,
        trusted,
        jwks: Arc::new(jwks::Jwks::new().context("building the JWKS client")?),
        models: Arc::new(models),
        live_stats,
        channel,
        corpus,
    };

    if state.cfg.worker_enabled {
        let st = state.clone();
        let worker = tokio::spawn(async move {
            if let Err(e) = worker::recover(&st).await {
                tracing::error!(
                    error = %logging::detail(format_args!("{e:#}")),
                    "recovering interrupted judging failed"
                );
            }
            worker::run(st).await;
        });
        state.tasks.add(worker.abort_handle());
    }
    ladder::start(&state);
    live_stats::start(&state);
    live_demo::start(&state);
    let st = state.clone();
    let series = tokio::spawn(series::run(st));
    state.tasks.add(series.abort_handle());
    packs::start(&state);
    moves::start(&state);
    if state.cfg.ladder.is_some() {
        let model = state.live_stats.win_model();
        let st = state.clone();
        let win = tokio::spawn(recap::worker::run(st, model));
        state.tasks.add(win.abort_handle());
        // Picking and the 30-day purge run with or without a win% model.
        if state.cfg.highlights_loop {
            highlights::start(&state);
        }
    }
    let limiter = governor.limiter().clone();
    let art_limiter = art_governor.limiter().clone();
    let trim = tokio::spawn(async move {
        let mut tick = tokio::time::interval(RATE_LIMIT_TRIM_PERIOD);
        loop {
            tick.tick().await;
            limiter.retain_recent();
            art_limiter.retain_recent();
        }
    });
    state.tasks.add(trim.abort_handle());

    let app = routes::router()
        .merge(identity::probe_router())
        // The page-transition wipe, when the art pack has one (pages only; overlays skip it).
        .layer(axum::middleware::from_fn_with_state(state.clone(), wipe::layer))
        .layer(GovernorLayer::new(governor))
        .merge(
            axum::Router::new()
                .route("/art/{*rest}", axum::routing::get(art::serve))
                // The pack opener's ~24 modules load at once on a first open: on the page budget they
                // spent most of a visitor's burst (32 of 40), so they share the art's larger bucket.
                .route(
                    "/pack/{*path}",
                    axum::routing::get(routes::pack_assets::file).layer(routes::wasm_compression()),
                )
                .layer(GovernorLayer::new(art_governor)),
        )
        // A browser's 404 on a page path becomes the HTML page; inside `json_errors`, which
        // lets the marked page through.
        .layer(axum::middleware::from_fn(routes::html_not_found));
    // `[site] legal_pages = false`: no Privacy or Terms link in any page's footer (the 404
    // page's too), chosen once here.
    let app = if state.cfg.site.legal_pages {
        app
    } else {
        app.layer(axum::middleware::map_response(routes::without_legal_links))
    };
    let app = app
        // Outermost, so the rate limiter's refusals are JSON too.
        .layer(axum::middleware::map_response(routes::json_errors))
        .with_state(state.clone());
    Ok((app, state))
}

/// Serves `app` on `listener` until the listener fails: HTTP/1.1, at most `max_connections`
/// connections at once (further ones wait in the listen backlog), and a connection that takes
/// longer than [`HEADER_READ_TIMEOUT`] to send a request's headers, or sits idle that long
/// between requests, is closed. Each request carries the peer address as
/// `ConnectInfo<SocketAddr>`.
pub async fn serve(listener: TcpListener, app: Router, max_connections: usize) {
    let slots = Arc::new(Semaphore::new(max_connections));
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return; // The semaphore is never closed.
        };
        let (stream, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                // E.g. out of file descriptors: back off instead of spinning.
                tracing::warn!(error = %logging::detail(&e), "accepting a connection failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let app = app.clone();
        tokio::spawn(async move {
            let service = app.map_request(move |mut req: hyper::Request<Incoming>| {
                req.extensions_mut().insert(ConnectInfo::<SocketAddr>(peer));
                req
            });
            let served = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_READ_TIMEOUT)
                .serve_connection(TokioIo::new(stream), TowerToHyperService::new(service))
                // the live relay's WebSockets
                .with_upgrades()
                .await;
            if let Err(e) = served {
                tracing::debug!(error = %logging::detail(&e), "connection ended with an error");
            }
            drop(slot);
        });
    }
}
