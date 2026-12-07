//! A local ladder for the game's own client (game repo: docs/rust-port/notes/ladder-client.md): the ladder API on
//! 127.0.0.1 plus a fake identity provider for the game's native sign-in (authorization code + PKCE), so the game's
//! Sign in, Queue and auto-connect run end to end on one machine with nothing real involved.
//!
//! `cargo run -p autobracket-server --example ladder_game_demo [port]` (default 43470). The game then runs with
//! `MELEE_LADDER_ISSUER=http://127.0.0.1:<port> MELEE_LADDER_CLIENT_ID=native-test MELEE_LADDER_API_LOOPBACK=<port>`.
//!
//! - `GET /oauth/v2/authorize`: checks the client id, a loopback `redirect_uri`, S256 and a challenge, then answers 302
//!   to the redirect with a fresh code and the state (a browser following it is the player signing in).
//! - `POST /oauth/v2/token`: `authorization_code` (the code once, the verifier's S256 must be the challenge, the same
//!   redirect) or `refresh_token`; answers a native-app JWT as access and ID token (10 min) and a rotated refresh token.
//! - `GET /demo-game/opponent`: a stock Slippi player (`BBBB#002`, linked on the web) joins the queue.
//! - `GET /demo-game/state`: the queue, sets, links, install keys, games and uploads, for the test log.
//! - `GET /demo-game/bracket?code=1&stocks=4&name=Weekly%2012`: a two-player bracket event, the game's account
//!   against the stock player, started (src/ladder/bracket.rs makes the set the game sees). `code=0`: the opponent has
//!   no linked code yet (the game cannot connect, the ladder queue refuses `in_bracket`). `stocks`: the event's stocks
//!   (anything but 4 is a ruleset Slippi Direct cannot play). Answers `{event_id}`.
//! - `GET /demo-game/bracket-score?a=1&b=0`: the newest bracket set's counted games, as if played (side a = the game);
//!   a bracket set's procedure moves on to the next game.
//! - `GET /demo-game/bracket-done`: the newest bracket set's event awarded to the game's account (the set is over).
//! - `GET /demo-game/opponent-move`: the stock player plays its side of the newest bracket set's procedure
//!   (docs/set-procedure.md) up to the game's next step: it declares Fox and strikes, bans or picks the first open
//!   stage. A bracket set runs the event's procedure from the start (the demo has a procedure secret); the game reads
//!   and moves through `/ladder/api/sets/{id}/procedure`, or the set page at `/ladder/sets/{id}` does.
//!
//! - `GET /demo-game/web-headers`: the headers the auth proxy would add for the game's account on the web (made-up
//!   identity, test signer), with the test origin, for a headless browser driving the set page.
//!
//! `ART_DIR=<art pack>` shows art from a private art pack (`[art] dir`), such as the procedure panel's stage icons;
//! never one in the repo.
//!
//! Every account, token and code is made up; everything lives in a temporary directory that goes with the process.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use autobracket_server::db::now_unix;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::{TestApp, WebSigner, TEST_NATIVE_CLIENT_ID};
use autobracket_server::AppState;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The game's test account.
const GAME_SUB: &str = "game-player-1";
const OPPONENT_SUB: &str = "stock-player-2";
const OPPONENT_CODE: &str = "BBBB#002";
/// The game's account's code when a bracket is made (`/demo-game/bracket`).
const GAME_CODE: &str = "MAPL#001";


#[derive(Clone)]
struct Idp {
    state: AppState,
    signer: WebSigner,
    /// code -> (challenge, redirect_uri)
    codes: Arc<Mutex<HashMap<String, (String, String)>>>,
    refresh: Arc<Mutex<Vec<String>>>,
    next: Arc<Mutex<u64>>,
}

impl Idp {
    fn fresh(&self, prefix: &str) -> String {
        let mut n = self.next.lock().unwrap();
        *n += 1;
        format!("{prefix}-{}-{}", *n, now_unix())
    }
}

fn bad(code: StatusCode, error: &str) -> Response {
    (code, Json(json!({ "error": error }))).into_response()
}

async fn authorize(State(idp): State<Idp>, Query(q): Query<HashMap<String, String>>) -> Response {
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    let redirect = get("redirect_uri");
    if get("client_id") != TEST_NATIVE_CLIENT_ID
        || get("response_type") != "code"
        || get("code_challenge_method") != "S256"
        || get("code_challenge").len() < 43
        || !redirect.starts_with("http://127.0.0.1:")
        || !get("scope").split(' ').any(|s| s == "offline_access")
    {
        println!("authorize: refused {q:?}");
        return bad(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let code = idp.fresh("code");
    idp.codes.lock().unwrap().insert(code.clone(), (get("code_challenge"), redirect.clone()));
    println!("authorize: ok, redirect to the game's loopback listener");
    let loc = format!("{redirect}?code={code}&state={}", get("state"));
    (StatusCode::FOUND, [(header::LOCATION, loc)]).into_response()
}

#[derive(Deserialize)]
struct TokenReq {
    grant_type: String,
    client_id: String,
    code: Option<String>,
    code_verifier: Option<String>,
    redirect_uri: Option<String>,
    refresh_token: Option<String>,
}

async fn token(State(idp): State<Idp>, Form(t): Form<TokenReq>) -> Response {
    if t.client_id != TEST_NATIVE_CLIENT_ID {
        return bad(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    match t.grant_type.as_str() {
        "authorization_code" => {
            let Some((challenge, redirect)) = t.code.as_ref().and_then(|c| idp.codes.lock().unwrap().remove(c)) else {
                println!("token: unknown or used code");
                return bad(StatusCode::BAD_REQUEST, "invalid_grant");
            };
            let verifier = t.code_verifier.unwrap_or_default();
            let s256 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            if s256 != challenge || t.redirect_uri.as_deref() != Some(redirect.as_str()) {
                println!("token: PKCE or redirect mismatch");
                return bad(StatusCode::BAD_REQUEST, "invalid_grant");
            }
            println!("token: code exchanged (PKCE verified)");
        }
        "refresh_token" => {
            let rt = t.refresh_token.unwrap_or_default();
            let mut list = idp.refresh.lock().unwrap();
            let Some(i) = list.iter().position(|r| *r == rt) else {
                println!("token: unknown refresh token");
                return bad(StatusCode::BAD_REQUEST, "invalid_grant");
            };
            list.remove(i);
            println!("token: refreshed");
        }
        _ => return bad(StatusCode::BAD_REQUEST, "unsupported_grant_type"),
    }
    let jwt = idp.signer.native_token(GAME_SUB, 600);
    let rt = idp.fresh("rt");
    idp.refresh.lock().unwrap().push(rt.clone());
    Json(json!({
        "access_token": jwt,
        "id_token": jwt,
        "refresh_token": rt,
        "token_type": "Bearer",
        "expires_in": 600,
    }))
    .into_response()
}

/// The stock Slippi opponent: an account with a linked code, queued (as the web queue page does).
async fn opponent(State(idp): State<Idp>) -> Result<Json<Value>, (StatusCode, String)> {
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let now = now_unix();
    let db = &idp.state.db;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, ?, ?)
         ON CONFLICT (sub) DO UPDATE SET last_seen_at = excluded.last_seen_at RETURNING id",
    )
    .bind(OPPONENT_SUB)
    .bind(now)
    .bind(now)
    .fetch_one(db)
    .await
    .map_err(e)?;
    sqlx::query("INSERT OR IGNORE INTO ladder_links (account_id, code, linked_at) VALUES (?, ?, ?)")
        .bind(id)
        .bind(OPPONENT_CODE)
        .bind(now)
        .execute(db)
        .await
        .map_err(e)?;
    sqlx::query("INSERT OR IGNORE INTO ladder_queue (account_id, joined_at) VALUES (?, ?)")
        .bind(id)
        .bind(now)
        .execute(db)
        .await
        .map_err(e)?;
    println!("opponent {OPPONENT_CODE} (account {id}) queued");
    Ok(Json(json!({ "account_id": id, "code": OPPONENT_CODE })))
}

#[derive(Deserialize)]
struct BracketReq {
    #[serde(default = "one")]
    code: u8,
    #[serde(default = "four")]
    stocks: u8,
    name: Option<String>,
}

fn one() -> u8 {
    1
}

fn four() -> u8 {
    4
}

async fn upsert_account(db: &sqlx::SqlitePool, sub: &str, now: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, ?, ?)
         ON CONFLICT (sub) DO UPDATE SET last_seen_at = excluded.last_seen_at RETURNING id",
    )
    .bind(sub)
    .bind(now)
    .bind(now)
    .fetch_one(db)
    .await
}

/// A bracket event between the game's account (seed 0) and the stock player, started.
async fn bracket(State(idp): State<Idp>, Query(q): Query<BracketReq>) -> Result<Json<Value>, (StatusCode, String)> {
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let now = now_unix();
    let db = &idp.state.db;
    let me = upsert_account(db, GAME_SUB, now).await.map_err(e)?;
    let opp = upsert_account(db, OPPONENT_SUB, now).await.map_err(e)?;
    sqlx::query("INSERT OR IGNORE INTO ladder_links (account_id, code, linked_at) VALUES (?, ?, ?)")
        .bind(me)
        .bind(GAME_CODE)
        .bind(now)
        .execute(db)
        .await
        .map_err(e)?;
    if q.code == 1 {
        sqlx::query("INSERT OR IGNORE INTO ladder_links (account_id, code, linked_at) VALUES (?, ?, ?)")
            .bind(opp)
            .bind(OPPONENT_CODE)
            .bind(now)
            .execute(db)
            .await
            .map_err(e)?;
    } else {
        sqlx::query("DELETE FROM ladder_links WHERE account_id = ?").bind(opp).execute(db).await.map_err(e)?;
    }
    for (acc, key, tag) in [(me, "demo-game-player", "Maple"), (opp, "demo-stock-player", "Zest")] {
        sqlx::query("INSERT OR IGNORE INTO players (key, tag, created_at, account_id) VALUES (?, ?, ?, ?)")
            .bind(key)
            .bind(tag)
            .bind(now)
            .bind(acc)
            .execute(db)
            .await
            .map_err(e)?;
    }
    let ruleset = proto::Ruleset { stocks: q.stocks, ..proto::Ruleset::default() };
    let event: i64 = sqlx::query_scalar(
        "INSERT INTO events (name, format, ruleset_json, state, created_at) VALUES (?, 'single_elim', ?, 'signup', ?)
         RETURNING id",
    )
    .bind(q.name.as_deref().unwrap_or("Weekly 12"))
    .bind(serde_json::to_string(&ruleset).unwrap_or_default())
    .bind(now)
    .fetch_one(db)
    .await
    .map_err(e)?;
    for (seed, key) in ["demo-game-player", "demo-stock-player"].into_iter().enumerate() {
        sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, ?, ?, 'web')")
            .bind(event)
            .bind(key)
            .bind(seed as i64)
            .execute(db)
            .await
            .map_err(e)?;
    }
    autobracket_server::lifecycle::start_event(&idp.state, event)
        .await
        .map_err(|x| (StatusCode::INTERNAL_SERVER_ERROR, x.to_string()))?;
    let mut tx = db.begin().await.map_err(e)?;
    autobracket_server::ladder::bracket::sync(&mut tx, now).await.map_err(e)?;
    if let Some(cfg) = idp.state.cfg.ladder.as_ref() {
        // The set's procedure starts with its row (game 1's coin), as the queue's tick does it.
        autobracket_server::ladder::procedure::start_new(&mut tx, cfg, now).await.map_err(e)?;
    }
    tx.commit().await.map_err(e)?;
    println!("bracket event {event} started (opponent code: {}, stocks {})", q.code == 1, q.stocks);
    Ok(Json(json!({ "event_id": event })))
}

#[derive(Deserialize)]
struct ScoreReq {
    a: u8,
    b: u8,
}

/// The newest bracket set's counted games, as if played.
async fn bracket_score(State(idp): State<Idp>, Query(q): Query<ScoreReq>) -> Result<Json<Value>, (StatusCode, String)> {
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let db = &idp.state.db;
    let set: i64 = sqlx::query_scalar("SELECT id FROM ladder_sets WHERE event_id IS NOT NULL ORDER BY id DESC LIMIT 1")
        .fetch_one(db)
        .await
        .map_err(e)?;
    let now = now_unix();
    let sides = std::iter::repeat_n(0, usize::from(q.a)).chain(std::iter::repeat_n(1, usize::from(q.b)));
    for (n, side) in sides.enumerate() {
        sqlx::query(
            "INSERT INTO ladder_games (set_id, game_key, state, first_seen_at, stage, char_a, char_b, winner_side,
                 last_frame, client, replay_sha256)
             VALUES (?, ?, 'counted', ?, 31, 20, 2, ?, 4000, 'demo', '')",
        )
        .bind(set)
        .bind(format!("demo:{now}:{n}"))
        .bind(now + n as i64)
        .bind(side)
        .execute(db)
        .await
        .map_err(e)?;
    }
    // The procedure moves on to the next game, as an uploaded game's ingest does.
    let counted: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ? AND state = 'counted'")
        .bind(set)
        .fetch_one(db)
        .await
        .map_err(e)?;
    let mut conn = db.acquire().await.map_err(e)?;
    autobracket_server::ladder::procedure::advance(&mut conn, set, usize::try_from(counted).unwrap_or(0), now)
        .await
        .map_err(e)?;
    println!("bracket set {set}: {}-{} counted", q.a, q.b);
    Ok(Json(json!({ "set_id": set })))
}

/// The newest bracket set awarded to the game's account (slot 0).
async fn bracket_done(State(idp): State<Idp>) -> Result<Json<Value>, (StatusCode, String)> {
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let (event, set): (i64, i64) =
        sqlx::query_as("SELECT event_id, bracket_set FROM ladder_sets WHERE event_id IS NOT NULL ORDER BY id DESC LIMIT 1")
            .fetch_one(&idp.state.db)
            .await
            .map_err(e)?;
    autobracket_server::lifecycle::award_set(&idp.state, event, u32::try_from(set).unwrap_or(0), 0)
        .await
        .map_err(|x| (StatusCode::INTERNAL_SERVER_ERROR, x.to_string()))?;
    println!("bracket set {event}/{set} awarded");
    Ok(Json(json!({ "event_id": event })))
}

/// The stock player (side b) plays its steps of the newest bracket set's procedure, until it is
/// the game's turn (or the site's, or the procedure is done). Answers the moves it made.
async fn opponent_move(State(idp): State<Idp>) -> Result<Json<Value>, (StatusCode, String)> {
    use autobracket_server::ladder::procedure;
    use bracket::procedure::{By, CharCell, Mv, MvKind, StageCell, StepKind};
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let db = &idp.state.db;
    let set: i64 = sqlx::query_scalar("SELECT id FROM ladder_sets WHERE event_id IS NOT NULL ORDER BY id DESC LIMIT 1")
        .fetch_one(db)
        .await
        .map_err(e)?;
    let mut made = Vec::new();
    for _ in 0..16 {
        let mut tx = autobracket_server::db::begin_write(db).await.map_err(e)?;
        let Some(l) = procedure::load(&mut tx, set).await.map_err(e)? else { break };
        let Ok(st) = l.state() else { break };
        let Some(step) = st.step else { break };
        // Side b's step: its own, or a declaration both make that it has not made yet.
        let mine = step.slot == Some(1) || (step.slot.is_none() && st.chars[1] == CharCell::Waiting);
        if !mine || step.kind.immediate() {
            break;
        }
        let (kind, value) = match step.kind {
            StepKind::Character => (MvKind::Character, 2),
            StepKind::Strike | StepKind::Ban | StepKind::Pick => {
                let Some(open) = st.stages.iter().find(|s| s.cell == StageCell::Open) else { break };
                let kind = match step.kind {
                    StepKind::Strike => MvKind::Strike,
                    StepKind::Ban => MvKind::Ban,
                    _ => MvKind::Pick,
                };
                (kind, i32::from(open.id))
            }
            _ => break,
        };
        let mv = Mv { seq: 0, slot: 1, kind, value, by: By::Player, at: 0 };
        let r = procedure::append(&mut tx, set, l.row.rev, l.row.game, mv, now_unix(), Some("demo")).await.map_err(e)?;
        tx.commit().await.map_err(e)?;
        if let Err(x) = r {
            println!("opponent move refused: {x}");
            break;
        }
        made.push(json!({"kind": kind.as_str(), "value": value}));
        if let Ok(Some(row)) = procedure::set_row(&mut *db.acquire().await.map_err(e)?, set).await {
            idp.state.ladder.procs.publish(set, row.rev);
        }
    }
    println!("bracket set {set}: the opponent made {} moves", made.len());
    Ok(Json(json!({ "set_id": set, "moves": made })))
}

/// The game account's web headers (`X-Auth-Request-User`, `X-Id-Token`, `X-Autobracket-Proxy`) and the test origin.
async fn web_headers(State(idp): State<Idp>) -> Json<Value> {
    let mut h: serde_json::Map<String, Value> =
        idp.signer.headers(GAME_SUB).into_iter().map(|(k, v)| (k.to_owned(), Value::String(v))).collect();
    h.insert("origin".into(), Value::String(autobracket_server::testkit::TEST_ORIGIN.into()));
    Json(Value::Object(h))
}

async fn demo_state(State(idp): State<Idp>) -> Result<Json<Value>, (StatusCode, String)> {
    let e = |e: sqlx::Error| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    let db = &idp.state.db;
    let queue: Vec<(i64, i64)> = sqlx::query_as("SELECT account_id, joined_at FROM ladder_queue").fetch_all(db).await.map_err(e)?;
    let sets: Vec<(i64, String, String, String)> =
        sqlx::query_as("SELECT id, code_a, code_b, state FROM ladder_sets ORDER BY id").fetch_all(db).await.map_err(e)?;
    let links: Vec<(i64, String)> = sqlx::query_as("SELECT account_id, code FROM ladder_links").fetch_all(db).await.map_err(e)?;
    let keys: Vec<(i64, i64, Option<i64>)> =
        sqlx::query_as("SELECT id, account_id, revoked_at FROM ladder_client_keys ORDER BY id").fetch_all(db).await.map_err(e)?;
    let games: Vec<(i64, i64, String, Option<String>, i64, i64, i64, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, set_id, state, reason, uploaded_a, uploaded_b, held, end_kind, winner_side FROM ladder_games ORDER BY id",
    )
    .fetch_all(db)
    .await
    .map_err(e)?;
    let uploads: Vec<(i64, i64, i64, String, String)> =
        sqlx::query_as("SELECT game_id, side, client_game_no, opp_code, end_kind FROM ladder_uploads ORDER BY id")
            .fetch_all(db)
            .await
            .map_err(e)?;
    Ok(Json(json!({ "queue": queue, "sets": sets, "links": links, "keys": keys, "games": games, "uploads": uploads })))
}

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(43470);
    let app = TestApp::spawn_identity_wrapped(
        move |cfg| {
            cfg.bind = format!("127.0.0.1:{port}");
            cfg.ladder = Some(LadderConfig {
                members_only: false,
                no_show_secs: 7 * 86_400,
                idle_secs: 7 * 86_400,
                // Made up, like everything here: bracket sets run their event's procedure.
                procedure_secret: Some(autobracket_server::ladder::config::ProcedureSecret(
                    "ladder-game-demo-procedure-secret-0123456789".into(),
                )),
                ..LadderConfig::default()
            });
            cfg.art = std::env::var_os("ART_DIR").map(|dir| autobracket_server::art::ArtConfig { dir: dir.into() });
        },
        move |router, state, signer| {
            let idp = Idp {
                state: state.clone(),
                signer,
                codes: Arc::default(),
                refresh: Arc::default(),
                next: Arc::default(),
            };
            Router::new()
                .route("/oauth/v2/authorize", get(authorize))
                .route("/oauth/v2/token", post(token))
                .route("/demo-game/opponent", get(opponent))
                .route("/demo-game/state", get(demo_state))
                .route("/demo-game/web-headers", get(web_headers))
                .route("/demo-game/bracket", get(bracket))
                .route("/demo-game/bracket-score", get(bracket_score))
                .route("/demo-game/bracket-done", get(bracket_done))
                .route("/demo-game/opponent-move", get(opponent_move))
                .with_state(idp)
                .merge(router)
        },
    )
    .await;
    println!("ladder game demo: {}", app.url);
    println!("ready");
    std::future::pending::<()>().await;
}
