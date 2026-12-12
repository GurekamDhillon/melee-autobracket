//! A local full-flow demo of the ladder for clicking through the site on one machine: test
//! sign-in, linking a connect code, the queue and a match, a finished set with recaps, the
//! share image, the overlays and the leaderboard.
//!
//! `cargo run -p autobracket-server --example flow_demo [port]` (default 43460), then open
//! `http://127.0.0.1:<port>/demo`. Only this example has the `/demo` routes and the test sign-in;
//! the server binary never does. Everything lives in a temporary directory that goes when the
//! process ends. Tags, codes and hosts are made up.
//!
//! `ART_DIR=<art pack>` shows character art from a private art pack (`[art] dir`); never one
//! in the repo.
//!
//! `/demo` is the guide: who you are (one click to become any test player), the set flow as
//! numbered steps, the redesigned pages to look at, and a reset. A yellow strip on every page
//! ("Test site · you are <tag> · Guide ▸") links back to it.
//!
//! - `/demo/as/<id>` signs in as test account `<id>` (a cookie). A middleware turns that cookie
//!   into the headers the real auth proxy adds (`X-Auth-Request-User`, a signed `X-Id-Token`,
//!   `X-Autobracket-Proxy`), so the identity layer runs exactly as in production.
//! - `/demo/out` signs out; `/oauth2/sign_in` (the site's own "Sign in") goes to `/demo`.
//! - `/demo/join`: saves a connect code (unless one is linked) and joins the queue.
//! - `/demo/reset` (POST): wipes every table and the replay files and seeds the demo again.
//! - `/demo/match`: a second test account joins the queue and the two are paired.
//! - `/demo/finish-set`: (matching first if needed) the set is played out with synthetic replays
//!   through the ladder's broadcast ingest, both players' streams, so the set is counted, rated
//!   and its recaps built; then the win% worker runs with a synthetic model.
//! - `/demo/pick` (run with `DEMO_STAGE_RULE=1`): (matching first if needed) the ladder's stage
//!   rule at game 3, the signed-in player to pick with their last win (FD) excluded; opens the
//!   set page.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::recap;
use autobracket_server::testkit::{TestApp, WebSigner};
use autobracket_server::AppState;
use axum::extract::{Path, RawQuery, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine;
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use sha2::{Digest, Sha256};

/// The test accounts: id, tag, connect code linked at start (`None`: the tester links one).
const ACCOUNTS: [(i64, &str, Option<&str>); 14] = [
    (1, "Maple", None),
    (2, "Zest", Some("ZEST#2")),
    (3, "Arbour", Some("ARBR#3")),
    (4, "Map1e", Some("MAPL#4")),
    (5, "Quill", Some("QUIL#5")),
    (6, "Tansy", Some("TANS#6")),
    (7, "Brine", Some("BRIN#7")),
    (8, "Pike", Some("PIKE#8")),
    (9, "Larch", Some("LRCH#9")),
    (10, "Cobalt", Some("COBA#10")),
    (11, "Moss", Some("MOSS#11")),
    (12, "Ember", Some("EMBR#12")),
    (13, "Fennel", Some("FENL#13")),
    (14, "Rook", Some("ROOK#14")),
];
/// Each test account's character (external id) and costume, so pages with an art pack show
/// art. Mains repeat (Fox, Falco, Marth, Sheik) so the cards' best matchups have a sample. The
/// tags stay invented.
const MAINS: [(i64, u8, u8); 14] = [
    (1, 2, 1),
    (2, 9, 3),
    (3, 20, 2),
    (4, 19, 0),
    (5, 2, 0),
    (6, 9, 0),
    (7, 20, 0),
    (8, 20, 1),
    (9, 2, 2),
    (10, 12, 0),
    (11, 2, 3),
    (12, 15, 0),
    (13, 0, 0),
    (14, 2, 0),
];
/// The seeded season's players from strongest to weakest: each plays the next four down, the
/// stronger winning but for an upset every fourth pairing, so the board has a top 3, a top 10
/// and a tail (the cards' gold, silver and copper frames).
const STRENGTH: [i64; 13] = [5, 3, 6, 7, 8, 4, 9, 2, 10, 11, 12, 13, 14];
const COOKIE: &str = "demo_as";
const STAGE_BF: u16 = 31;

/// The test account that is also an organiser (in the admin group, signed in with a second
/// factor): `/admin/` opens for it.
const ADMIN: i64 = 1;

fn sub(id: i64) -> String {
    format!("demo-{id}")
}

fn uid(id: i64) -> String {
    format!("demo-uid-{id}")
}

fn main_of(id: i64) -> (u8, u8) {
    MAINS.iter().find(|m| m.0 == id).map_or((2, 0), |m| (m.1, m.2))
}

fn tag(id: i64) -> &'static str {
    ACCOUNTS.iter().find(|a| a.0 == id).map_or("?", |a| a.1)
}

#[derive(Clone)]
struct Demo {
    state: AppState,
    signer: WebSigner,
    origin: String,
    /// The last set id the seeding made: the tester's own sets come after it. -1 while seeding.
    seeded: Arc<AtomicI64>,
    /// One demo action at a time (a reset wipes what a set being played would write).
    busy: Arc<tokio::sync::Mutex<()>>,
}

// ---- test sign-in ---------------------------------------------------------------------------

/// The signed-in test account from the demo cookie.
fn who(headers: &HeaderMap) -> Option<i64> {
    let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
    let id: i64 = cookies
        .split(';')
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))?
        .parse()
        .ok()?;
    ACCOUNTS.iter().any(|a| a.0 == id).then_some(id)
}

/// The test banner's style (its hash goes into the page's CSP, which pins inline styles). A
/// strip of yellow "tape" across the top of every page, so a screenshot never passes for the
/// real site.
const BAR_CSS: &str = "#demo-bar{flex:none;display:flex;justify-content:center;align-items:center;\
gap:8px;min-height:30px;padding:4px 12px;background:#ffd84a;color:#17150b;\
font:600 13px/1.3 Inter,system-ui,sans-serif;position:relative;z-index:9999}\
#demo-bar a{color:#17150b;text-underline-offset:3px}\
#demo-bar a:focus-visible{outline:2px solid #17150b;outline-offset:2px}";

fn bar(me: Option<i64>) -> String {
    let who = match me {
        Some(id) => format!("you are {}", tag(id)),
        None => "you are not signed in".to_owned(),
    };
    format!(
        r#"<style>{BAR_CSS}</style><div id="demo-bar" role="note">Test site · {who} · <a href="/demo">Guide ▸</a></div>"#
    )
}

/// The middleware: turns the demo cookie into the auth proxy's headers, sends the site's
/// sign-in and sign-out links to the demo's own, and shows the demo bar on every page.
async fn sign_in_layer(State(demo): State<Demo>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    // While the demo data is being seeded (at start and on a reset), nobody can act: a tester's
    // queue join would collide with the seeding's own sets.
    if demo.seeded.load(Ordering::SeqCst) < 0 && !path.starts_with("/assets/") {
        let mut res = label_page(StatusCode::SERVICE_UNAVAILABLE, "Setting up the test site · reload in a minute");
        res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        return res;
    }
    if path.starts_with("/oauth2/sign_in") || path.starts_with("/oauth2/start") {
        return Redirect::to("/demo").into_response();
    }
    if path.starts_with("/oauth2/sign_out") {
        return Redirect::to("/demo/out").into_response();
    }
    // Stream overlays are transparent pictures for OBS: no banner on them.
    // Stream overlays and the pack overlay's frame (`?embed=1`) carry no test-site strip.
    let overlay = path.starts_with("/overlay/")
        || req.uri().query().is_some_and(|q| q.split('&').any(|kv| kv == "embed=1"));
    let me = who(req.headers());
    let h = req.headers_mut();
    // Never trust identity headers from the browser: only the cookie signs in.
    for name in ["x-auth-request-user", "x-id-token", "x-autobracket-proxy"] {
        h.remove(name);
    }
    if let Some(id) = me {
        let headers = if id == ADMIN { demo.signer.admin_headers(&sub(id)) } else { demo.signer.headers(&sub(id)) };
        for (name, value) in headers {
            h.insert(name, HeaderValue::from_str(&value).expect("header value"));
        }
    }
    // The page's own origin, whether opened as 127.0.0.1 or localhost, is the site's origin.
    let own = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|host| format!("http://{host}"));
    if own.is_some() && h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) == own.as_deref() {
        h.insert(header::ORIGIN, HeaderValue::from_str(&demo.origin).expect("origin"));
    }
    let res = next.run(req).await;
    if overlay {
        return res;
    }
    with_bar(res, me).await
}

async fn with_bar(res: Response, me: Option<i64>) -> Response {
    let html = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    if !html {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 16 << 20).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    // Just inside `<body ...>`, so the banner is the page's first line.
    let at = text.find("<body").and_then(|b| text[b..].find('>').map(|e| b + e + 1)).unwrap_or(0);
    text.insert_str(at, &bar(me));
    parts.headers.remove(header::CONTENT_LENGTH);
    if let Some(csp) = parts.headers.get(header::CONTENT_SECURITY_POLICY).and_then(|v| v.to_str().ok()) {
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(BAR_CSS.as_bytes()));
        let csp = csp.replacen("style-src ", &format!("style-src 'sha256-{hash}' "), 1);
        parts.headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&csp).expect("csp"));
    }
    Response::from_parts(parts, axum::body::Body::from(text))
}

fn cookie_redirect(cookie: String, to: &str) -> Response {
    let mut res = Redirect::to(to).into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).expect("cookie"));
    res
}

async fn sign_in_as(Path(id): Path<i64>) -> Response {
    if !ACCOUNTS.iter().any(|a| a.0 == id) {
        return (StatusCode::NOT_FOUND, Html("<p>No such test account</p><a href=\"/demo\">Back to the guide</a>")).into_response();
    }
    cookie_redirect(format!("{COOKIE}={id}; Path=/; HttpOnly; SameSite=Lax"), "/demo")
}

async fn sign_out() -> Response {
    cookie_redirect(format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"), "/demo")
}

fn label_page(status: StatusCode, label: &str) -> Response {
    let page = format!(
        "<!DOCTYPE html><html><head><title>Demo</title></head><body><h1>{label}</h1>\
         <p><a href=\"/demo\">Back to the guide</a> · <a href=\"/ladder/queue\">Queue page</a></p></body></html>"
    );
    (status, Html(page)).into_response()
}

// ---- the match and the set ------------------------------------------------------------------

async fn active_set(state: &AppState, account: i64) -> Option<i64> {
    sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state = 'active' AND (a = ? OR b = ?) ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .bind(account)
    .fetch_optional(&state.db)
    .await
    .expect("active set")
}

/// The queue as of `now`: every queued player's client and both players of each new pairing are
/// seen (queue liveness and the ready check, queue.rs), so the demo pairs at any time it likes
/// and a pairing becomes an active set at once.
async fn ready(state: &AppState, now: i64) {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT account_id FROM ladder_queue UNION SELECT a FROM ladder_sets WHERE state = 'pending'
         UNION SELECT b FROM ladder_sets WHERE state = 'pending'",
    )
    .fetch_all(&state.db)
    .await
    .expect("queued players");
    for account in rows {
        ladder::queue::touch(state, account, now, false).await.expect("touch");
    }
}

/// `account`'s active set, pairing it first with another test account when `account` is in the
/// queue: that account joins the queue (the queue's own join) and the queue's pairing runs.
async fn match_for(state: &AppState, account: i64) -> Result<i64, &'static str> {
    if let Some(set) = active_set(state, account).await {
        return Ok(set);
    }
    let queued: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_queue WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&state.db)
        .await
        .expect("queue row");
    if queued.is_none() {
        return Err("Join queue first");
    }
    let now = now_unix();
    let mut joined = false;
    for (other, _, _) in ACCOUNTS.iter().filter(|a| a.0 != account && a.2.is_some()) {
        if let Ok(Ok(())) = ladder::queue::join(state, *other, now).await {
            joined = true;
            break;
        }
    }
    if !joined {
        return Err("No opponent free");
    }
    // The pairing (the ladder's tick may already have done it), then once more as if the two
    // had waited long enough for the rating window to cover any gap.
    for at in [now, now + 3600] {
        ready(state, at).await;
        ladder::queue::pair(state, at).await.expect("pairing");
        ready(state, at).await;
        if let Some(set) = active_set(state, account).await {
            return Ok(set);
        }
    }
    Err("No match")
}

/// A synthetic online game of set side `a` (port 1) against side `b` (port 2), game `n` of
/// Direct match `match_id`, won by side a when `a_wins`. Stocks and percent move every frame,
/// so the win% line has a shape: the winner drops behind before coming back.
fn game(sides: [(i64, &str); 2], match_id: &str, n: u32, a_wins: bool) -> Vec<u8> {
    let end: i32 = 4800 + 600 * n as i32;
    // The frames at which each side loses a stock: the loser all four, the winner two or three.
    let loser = [end / 4, end / 2, end * 3 / 4, end];
    let winner: &[i32] = if n % 2 == 1 { &[end / 6, end / 3, end * 2 / 5] } else { &[end / 5, end * 3 / 5] };
    let lost = |losses: &[i32], f: i32| losses.iter().filter(|&&l| l <= f).count() as u8;
    let percent = |losses: &[i32], f: i32| {
        let start = losses.iter().copied().filter(|&l| l <= f).max().unwrap_or(0);
        let next = losses.iter().copied().find(|&l| l > f).unwrap_or(end + 600);
        140.0 * (f - start) as f32 / (next - start).max(1) as f32
    };
    let (la, lb): (&[i32], &[i32]) = if a_wins { (winner, &loser) } else { (&loser, winner) };
    let ((ca, cos_a), (cb, cos_b)) = (main_of(sides[0].0), main_of(sides[1].0));
    let mut g = SlpBuilder::new()
        .stage(STAGE_BF)
        .player(1, ca, PlayerKind::Human)
        .player(2, cb, PlayerKind::Human)
        .costume(1, cos_a)
        .costume(2, cos_b)
        .online(1, tag(sides[0].0), sides[0].1, &uid(sides[0].0))
        .online(2, tag(sides[1].0), sides[1].1, &uid(sides[1].0))
        .match_id(match_id, n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0);
    let mut f = 0;
    while f <= end {
        g = g
            .frame(f, 1, 4 - lost(la, f), percent(la, f))
            .frame(f, 2, 4 - lost(lb, f), percent(lb, f));
        f += 1;
    }
    g.end(2, None).build()
}

fn broadcast(account: i64, code: &str) -> Broadcast {
    Broadcast {
        id: format!("demo-b{account}"),
        name: code.to_owned(),
        broadcaster: Broadcaster { name: code.to_owned(), uid: uid(account) },
    }
}

/// Plays set `set` out, `first` winning it (its games alternate, `first` taking game 1 and the
/// last): each game reaches the ladder from both players' broadcasts, as the Launcher viewer
/// hands them over. Then the win% worker runs until no game waits. A code the replay writer
/// cannot hold, or a game it fails on, ends it with a label.
async fn play_out(state: &AppState, set: i64, first: i64) -> Result<(), &'static str> {
    let (a, b, code_a, code_b, best_of): (i64, i64, String, String, i64) =
        sqlx::query_as("SELECT a, b, code_a, code_b, best_of FROM ladder_sets WHERE id = ?")
            .bind(set)
            .fetch_one(&state.db)
            .await
            .expect("set row");
    if replay::normalize_code(&code_a).is_none() || replay::normalize_code(&code_b).is_none() {
        return Err("Bad code");
    }
    let need = best_of / 2 + 1;
    let match_id = format!("mode.direct-demo-{set}");
    let (ba, bb) = (broadcast(a, &code_a), broadcast(b, &code_b));
    let mut n = 1;
    loop {
        let (st, wa, wb): (String, i64, i64) =
            sqlx::query_as("SELECT state, wins_a, wins_b FROM ladder_sets WHERE id = ?")
                .bind(set)
                .fetch_one(&state.db)
                .await
                .expect("set state");
        if st != "active" || wa >= need || wb >= need || n > 9 {
            break;
        }
        let first_wins = n % 2 == 1 || (wa + wb + 1 == 2 * need - 1);
        let a_wins = (first == a) == first_wins;
        let sides = [(a, code_a.as_str()), (b, code_b.as_str())];
        let bytes = std::panic::catch_unwind(|| game(sides, &match_id, n, a_wins)).map_err(|_| "Replay failed")?;
        for bc in [&ba, &bb] {
            let out = ladder::ingest(state, Some(bc), &bytes, now_unix()).await.map_err(|_| "Replay failed")?;
            println!("set {set} game {n} from {}: {out:?}", bc.name);
        }
        n += 1;
    }
    // Real weights when `WINPROB_MODEL` names a file; else the tiny synthetic model, whose line
    // is flat, so the lines are then shaped below.
    let real = std::env::var_os("WINPROB_MODEL")
        .and_then(|p| winprob::WinProb::load(std::path::Path::new(&p)).ok());
    let shaped = real.is_none();
    let model = Arc::new(real.unwrap_or_else(|| {
        winprob::WinProb::from_bytes(&winprob::synthetic_model_bytes()).expect("synthetic model")
    }));
    loop {
        match recap::worker::step(state, &model, now_unix()).await {
            Ok(0) => break,
            Ok(k) => println!("win% for {k} games"),
            Err(e) => {
                println!("win% worker: {e}");
                break;
            }
        }
    }
    if shaped {
        shape_win_lines(state, set).await;
    }
    Ok(())
}

/// The synthetic model is not real weights and its line is flat, so each game's win% line is
/// replaced by one read off the stock and percent lead. The swings and the decisive moment are
/// then found by the ladder's own code (`winprob::swings`, `winprob::decisive_moment`) and the
/// set's recaps rebuilt, as the win% worker does.
async fn shape_win_lines(state: &AppState, set: i64) {
    type Row = (i64, String, Option<i64>, Option<i64>, Option<i64>);
    let games: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.replay_sha256, g.winner_side, g.port_a, g.port_b FROM ladder_games g
         JOIN game_winprob w ON w.game_id = g.id WHERE g.set_id = ? AND w.state = 'done'",
    )
    .bind(set)
    .fetch_all(&state.db)
    .await
    .expect("games");
    for (id, sha, winner_side, port_a, port_b) in games {
        let path = state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{sha}.slp"));
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let Ok(frames) = replay::frames(&bytes) else { continue };
        let lead = |f: &replay::FrameState| {
            let (x, y) = (&f.p[0], &f.p[1]);
            f32::from(x.stocks) - f32::from(y.stocks) + (y.percent - x.percent) / 100.0
        };
        let mut points: Vec<(i32, f32)> = frames
            .iter()
            .step_by(10)
            .map(|f| (f.frame, 1.0 / (1.0 + (-1.1 * lead(f)).exp())))
            .collect();
        if let Some(last) = frames.last() {
            let p = if last.p[0].stocks > last.p[1].stocks { 0.99 } else { 0.01 };
            points.push((last.frame, p));
        }
        let series = winprob::Series { lower_port: frames[0].p[0].port, points };
        let winner_port = match (winner_side, port_a, port_b) {
            (Some(0), Some(a), _) => u8::try_from(a).ok(),
            (Some(1), _, Some(b)) => u8::try_from(b).ok(),
            _ => None,
        };
        let moment = winner_port.and_then(|p| winprob::decisive_moment(&series, &frames, p));
        let swings = winprob::swings(&series, &frames, 0.08);
        sqlx::query("UPDATE game_winprob SET series_json = ?, moment_json = ?, swings_json = ? WHERE game_id = ?")
            .bind(serde_json::to_string(&series).expect("json"))
            .bind(moment.map(|m| serde_json::to_string(&m).expect("json")))
            .bind(serde_json::to_string(&swings).expect("json"))
            .bind(id)
            .execute(&state.db)
            .await
            .expect("store line");
    }
    let mut conn = state.db.acquire().await.expect("conn");
    recap::build_set_recaps(&mut conn, set, now_unix()).await.expect("recaps");
}

/// The connect code the guide's one-click step saves for `id`: up to four letters of its tag and
/// its id (`MAPL#1`), within what a replay can hold.
fn demo_code(id: i64) -> String {
    let letters: String = tag(id).chars().filter(char::is_ascii_alphabetic).take(4).collect();
    format!("{}#{id}", letters.to_ascii_uppercase())
}

/// Step 2 in one click: saves a connect code (unless one is linked already) the way the queue
/// page's own Save does, then joins the queue.
async fn save_and_join(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    let _busy = demo.busy.lock().await;
    let state = &demo.state;
    let linked: Option<String> = sqlx::query_scalar("SELECT code FROM ladder_links WHERE account_id = ?")
        .bind(me)
        .fetch_optional(&state.db)
        .await
        .expect("link row");
    if linked.is_none() {
        let Some(code) = replay::normalize_code(&demo_code(me)) else {
            return label_page(StatusCode::UNPROCESSABLE_ENTITY, "Bad code");
        };
        let now = now_unix();
        exec(state, &format!("INSERT INTO ladder_links (account_id, code, linked_at) VALUES ({me}, '{code}', {now})")).await;
        exec(state, &format!("UPDATE accounts SET connect_code = '{code}' WHERE id = {me}")).await;
    }
    match ladder::queue::join(state, me, now_unix()).await.expect("join") {
        Ok(()) | Err(ladder::queue::Refusal::InSet(_)) => Redirect::to("/ladder/queue").into_response(),
        Err(r) => label_page(StatusCode::CONFLICT, &r.message()),
    }
}

async fn opponent_joins(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    let _busy = demo.busy.lock().await;
    match match_for(&demo.state, me).await {
        Ok(_) => Redirect::to("/ladder/queue").into_response(),
        Err(label) => label_page(StatusCode::CONFLICT, label),
    }
}

async fn finish_set(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    let _busy = demo.busy.lock().await;
    let set = match match_for(&demo.state, me).await {
        Ok(set) => set,
        Err(label) => return label_page(StatusCode::CONFLICT, label),
    };
    if let Err(label) = play_out(&demo.state, set, me).await {
        return label_page(StatusCode::UNPROCESSABLE_ENTITY, label);
    }
    Redirect::to(&format!("/ladder/sets/{set}")).into_response()
}

/// `/demo/pick`: (matching first if needed) the ladder's stage rule at game 3: the signed-in
/// player won game 1 on FD and lost game 2 on PS, so they pick game 3's stage with FD excluded
/// (ladder/procedure.rs `random_then_loser_picks`). Opens the set page.
async fn loser_pick(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    let _busy = demo.busy.lock().await;
    let state = &demo.state;
    let set = match match_for(state, me).await {
        Ok(set) => set,
        Err(label) => return label_page(StatusCode::CONFLICT, label),
    };
    let cfg = state.cfg.ladder.clone().expect("ladder on");
    let now = now_unix();
    let mut tx = autobracket_server::db::begin_write(&state.db).await.expect("write");
    ladder::procedure::start_new(&mut tx, &cfg, now).await.expect("start");
    let (a,): (i64,) = sqlx::query_as("SELECT a FROM ladder_sets WHERE id = ?")
        .bind(set)
        .fetch_one(&mut *tx)
        .await
        .expect("set");
    let mine = i64::from(a != me);
    let have: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_one(&mut *tx)
        .await
        .expect("games");
    if have == 0 {
        for (n, stage, winner) in [(1i64, 32i64, mine), (2, 3, 1 - mine)] {
            sqlx::query(
                "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b,
                     winner_side, last_frame, client, replay_sha256)
                 VALUES (?, ?, ?, 'counted', ?, ?, 20, 2, ?, 4000, 'demo', '')",
            )
            .bind(set)
            .bind(format!("demo-pick-{set}-{n}"))
            .bind(n)
            .bind(now - 600 + n * 200)
            .bind(stage)
            .bind(winner)
            .execute(&mut *tx)
            .await
            .expect("game");
        }
        sqlx::query("UPDATE ladder_sets SET wins_a = 1, wins_b = 1, last_activity_at = ? WHERE id = ?")
            .bind(now)
            .bind(set)
            .execute(&mut *tx)
            .await
            .expect("score");
        ladder::procedure::advance(&mut tx, set, 2, now).await.expect("advance");
    }
    tx.commit().await.expect("commit");
    Redirect::to(&format!("/ladder/sets/{set}")).into_response()
}

/// Everything back to how the process started: every row of every table goes (one write
/// transaction, foreign keys checked at commit, when nothing is left), the ladder's in-memory
/// lists and the replay and share-image files with them, and the demo data is seeded again.
async fn reset(State(demo): State<Demo>) -> Response {
    let _busy = demo.busy.lock().await;
    let state = &demo.state;
    demo.seeded.store(-1, Ordering::SeqCst);
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE '%sqlx%'",
    )
    .fetch_all(&state.db)
    .await
    .expect("tables");
    let mut tx = autobracket_server::db::begin_write(&state.db).await.expect("write");
    sqlx::query("PRAGMA defer_foreign_keys = ON").execute(&mut *tx).await.expect("defer");
    for t in &tables {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM \"{t}\""))).execute(&mut *tx).await.expect("wipe");
    }
    // Ids start from 1 again (the table exists once any AUTOINCREMENT table does).
    let _ = sqlx::query("DELETE FROM sqlite_sequence").execute(&mut *tx).await;
    tx.commit().await.expect("commit");
    let rt = &state.ladder;
    rt.set_broadcasts(Vec::new());
    rt.linked.lock().unwrap_or_else(|e| e.into_inner()).clear();
    rt.sets.lock().unwrap_or_else(|e| e.into_inner()).clear();
    rt.next_b.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let _ = std::fs::remove_dir_all(state.cfg.replay_dir.join("ladder"));
    if let Ok(dir) = std::fs::read_dir(state.cfg.recap_image_dir()) {
        for f in dir.flatten() {
            let _ = std::fs::remove_file(f.path());
        }
    }
    let top = seed(state).await;
    demo.seeded.store(top, Ordering::SeqCst);
    Redirect::to("/demo?did=reset").into_response()
}

// ---- the guide --------------------------------------------------------------------------------

fn character(ext: u8) -> &'static str {
    const NAMES: [&str; 26] = [
        "Captain Falcon", "Donkey Kong", "Fox", "Mr. Game & Watch", "Kirby", "Bowser", "Link", "Luigi",
        "Mario", "Marth", "Mewtwo", "Ness", "Peach", "Pikachu", "Ice Climbers", "Jigglypuff", "Samus",
        "Yoshi", "Zelda", "Sheik", "Falco", "Young Link", "Dr. Mario", "Roy", "Pichu", "Ganondorf",
    ];
    NAMES.get(usize::from(ext)).copied().unwrap_or("?")
}

/// The site's stylesheet (fonts and Signal tokens), then the guide's own rules.
const SITE_CSS: &str = include_str!("../assets/site.css");
const GUIDE_CSS: &str = r#"
body { display: block; }
.g { max-width: 760px; margin: 0 auto; padding: 40px var(--gutter) 96px; }
.g-head { display: flex; align-items: center; gap: 12px; margin-bottom: 28px; color: var(--c-text-2); text-decoration: none; }
.g-head svg { width: 28px; height: 28px; color: var(--c-text); }
.g-head span { font: 700 20px var(--f-display); letter-spacing: .04em; color: var(--c-text); }
.g h1 { font-size: clamp(2.6rem, 2rem + 2.6vw, 4.2rem); line-height: .95; margin: 0 0 14px; }
.g-lede { max-width: 60ch; margin: 0 0 40px; color: var(--c-text-2); font-size: 16px; }
.g-flash { margin: 0 0 28px; padding: 12px 16px; border-left: 4px solid var(--tape); background: var(--c-raised); }
.g section { margin-top: 56px; }
.g h2 { display: flex; align-items: baseline; gap: 14px; margin-bottom: 8px; }
.g-sub { margin: 0 0 20px; color: var(--c-text-2); max-width: 62ch; }
.g a { text-underline-offset: 3px; }
.g a:focus-visible, .g button:focus-visible { outline: 2px solid var(--tape); outline-offset: 3px; }

/* Who you are */
.g-me { display: flex; flex-wrap: wrap; align-items: center; gap: 12px 20px; padding: 18px 20px; border: 1px solid var(--c-rule); border-radius: 12px; background: var(--c-raised); }
.g-me-name { font: 700 34px/1 var(--f-display); text-transform: uppercase; }
.g-me-meta { color: var(--c-text-2); }
.g-me form { margin-left: auto; }
.g-people { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 8px; margin-top: 12px; }
.g-people form { margin: 0; }
.g-person { width: 100%; display: flex; flex-direction: column; align-items: flex-start; gap: 2px; padding: 10px 12px; border: 1px solid var(--c-rule); border-radius: 8px; background: none; color: var(--c-text); font: inherit; text-align: left; cursor: pointer; }
.g-person:hover { border-color: var(--c-text-2); }
.g-person b { font: 700 19px/1.1 var(--f-display); text-transform: uppercase; letter-spacing: .02em; }
.g-person small { color: var(--c-text-2); font-size: 12.5px; }
.g-person[aria-current="true"] { border-color: var(--tape); box-shadow: inset 0 0 0 1px var(--tape); }
.g-person.is-start { position: relative; }
.g-person.is-start { border-color: rgba(255, 216, 74, .45); }
.g-person.is-start small::after { content: " · start here"; color: var(--tape); }

/* Try a set */
.g-steps { list-style: none; margin: 0; padding: 0; counter-reset: step; }
.g-step { display: grid; grid-template-columns: 76px 1fr; gap: 4px 18px; padding: 22px 0; border-top: 1px solid var(--c-rule); }
.g-step:last-child { border-bottom: 1px solid var(--c-rule); }
.g-num { grid-row: span 3; font: 700 76px/.8 var(--f-display); color: var(--c-chart); text-align: right; }
.g-step h3 { margin: 4px 0 2px; font-size: 24px; text-transform: uppercase; display: flex; align-items: center; gap: 10px; }
.g-step p { margin: 0; color: var(--c-text-2); max-width: 58ch; }
.g-act { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 16px; margin-top: 14px; }
.g-act form { margin: 0; }
.g-go { display: inline-flex; align-items: center; justify-content: center; min-height: 52px; padding: 0 26px; border: 2px solid var(--c-chart); border-radius: 10px; background: none; color: var(--c-text); font: 700 20px var(--f-display); text-transform: uppercase; letter-spacing: .04em; text-decoration: none; cursor: pointer; }
.g-go:hover { border-color: var(--c-text-2); }
.g-go:disabled { cursor: not-allowed; opacity: .55; }
.g-why { color: var(--c-muted); font-size: 13.5px; }
.g-tick { display: inline-grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; background: var(--tape); color: #17150b; font: 700 16px/1 var(--f-sans); }
.g-step[data-s="now"] .g-num { color: var(--tape); }
.g-step[data-s="now"] .g-go { background: var(--tape); border-color: var(--tape); color: #17150b; }
.g-step[data-s="now"] .g-go:hover { border-color: var(--c-text); }
.g-step[data-s="done"] .g-num { color: var(--c-rule); }
.g-step[data-s="later"] { opacity: .42; }
.g-links { display: flex; flex-wrap: wrap; gap: 8px; }

/* What's new */
.g-new { list-style: none; margin: 0; padding: 0; }
.g-new li { display: grid; grid-template-columns: 210px 1fr; gap: 4px 20px; padding: 14px 0; border-top: 1px solid var(--c-rule-soft); }
.g-new a.g-page { font: 700 20px/1.2 var(--f-display); text-transform: uppercase; color: var(--c-text); }
.g-new span { color: var(--c-text-2); }
.g-new .g-also { grid-column: 2; display: flex; flex-wrap: wrap; gap: 6px 14px; font-size: 14px; }

/* Reset */
.g-reset { display: flex; flex-wrap: wrap; align-items: center; gap: 14px 24px; padding: 20px; border: 1px dashed var(--c-chart); border-radius: 12px; }
.g-reset p { margin: 0; flex: 1 1 320px; color: var(--c-text-2); }
.g-reset .g-go { border-color: var(--c-accent); color: var(--c-accent); }
.g-reset .g-go:hover { background: var(--c-accent); color: var(--c-bg); }

@media (max-width: 560px) {
  .g-step { grid-template-columns: 44px 1fr; gap: 4px 12px; }
  .g-num { font-size: 46px; }
  .g-new li { grid-template-columns: 1fr; }
  .g-new .g-also { grid-column: 1; }
  .g-me form { margin-left: 0; }
}
"#;

fn post_button(action: &str, label: &str, enabled: bool) -> String {
    let dis = if enabled { "" } else { " disabled" };
    format!(r#"<form method="post" action="{action}"><button class="g-go" type="submit"{dis}>{label}</button></form>"#)
}

async fn index(State(demo): State<Demo>, headers: HeaderMap, RawQuery(query): RawQuery) -> Response {
    let db = &demo.state.db;
    let me = who(&headers);
    let seeded = demo.seeded.load(Ordering::SeqCst);

    // Where the signed-in tester is in the set flow. Only sets made after the seeding count.
    let (mut code, mut queued, mut set, mut share, mut key) = (None, false, None, None, None);
    if let Some(id) = me {
        code = sqlx::query_scalar::<_, String>("SELECT code FROM ladder_links WHERE account_id = ?")
            .bind(id)
            .fetch_optional(db)
            .await
            .unwrap_or(None);
        queued = sqlx::query_scalar::<_, i64>("SELECT 1 FROM ladder_queue WHERE account_id = ?")
            .bind(id)
            .fetch_optional(db)
            .await
            .unwrap_or(None)
            .is_some();
        set = sqlx::query_as::<_, (i64, String)>(
            "SELECT id, state FROM ladder_sets WHERE id > ? AND (a = ? OR b = ?) ORDER BY id DESC LIMIT 1",
        )
        .bind(seeded)
        .bind(id)
        .bind(id)
        .fetch_optional(db)
        .await
        .unwrap_or(None);
        if let Some((s, _)) = &set {
            share = sqlx::query_scalar::<_, String>(
                "SELECT share_id FROM recaps WHERE account_id = ? AND scope = 'set' AND subject_id = ?",
            )
            .bind(id)
            .bind(s)
            .fetch_optional(db)
            .await
            .unwrap_or(None);
        }
        key = sqlx::query_scalar::<_, String>("SELECT key FROM overlay_keys WHERE account_id = ?")
            .bind(id)
            .fetch_optional(db)
            .await
            .unwrap_or(None);
    }
    let signed = me.is_some();
    let matched = set.is_some();
    let finished = set.as_ref().is_some_and(|(_, st)| st != "active");
    let joined = queued || matched;
    let done = [signed, joined, matched, finished, false];
    let ready = [true, signed, joined, matched, finished];
    let now = (0..5).find(|&i| ready[i] && !done[i]).unwrap_or(4);
    let state_of = |i: usize| {
        if done[i] {
            "done"
        } else if i == now {
            "now"
        } else if ready[i] {
            "open"
        } else {
            "later"
        }
    };

    let mut o = String::new();
    o += &format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark\"><title>Test site guide · melee.rs</title>\
         <style>{SITE_CSS}\n:root{{--tape:#ffd84a}}\n{GUIDE_CSS}</style></head><body><main class=\"g\">\
         <a class=\"g-head\" href=\"/\"><svg viewBox=\"0 0 32 32\" aria-hidden=\"true\">\
         <path d=\"M5 8H13V24H5M13 16H27\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"3.6\" stroke-linecap=\"square\"/>\
         <circle cx=\"26\" cy=\"16\" r=\"3.4\" fill=\"#ff5a36\"/></svg><span>MELEE.RS</span> test site</a>\
         <h1>Test site guide</h1>\
         <p class=\"g-lede\">This is a private copy of the site with made-up players. Nothing here is real \
         and nothing you do leaves this computer. Pick who you are, play a set with the big buttons below, \
         then look around. The yellow strip at the top of every page brings you back here.</p>"
    );
    if query.as_deref().is_some_and(|q| q.contains("did=reset")) {
        o += "<p class=\"g-flash\" role=\"status\">Everything is back to the start: the made-up season, \
              the brackets and no sets of your own.</p>";
    }

    // Who you are
    o += "<section aria-labelledby=\"who\"><h2 id=\"who\">Who you are</h2>";
    match me {
        Some(id) => {
            let (c, _) = main_of(id);
            let code_txt = code.as_deref().map_or("no connect code yet".to_owned(), |c| format!("connect code {c}"));
            o += &format!(
                "<div class=\"g-me\"><div><div class=\"g-me-name\">{}</div>\
                 <div class=\"g-me-meta\">Test player {id} · plays {} · {code_txt}</div></div>{}</div>",
                tag(id),
                character(c),
                post_button("/demo/out", "Sign out", true)
            );
        }
        None => {
            o += "<div class=\"g-me\"><div><div class=\"g-me-name\">Not signed in</div>\
                  <div class=\"g-me-meta\">You are a visitor. Pick a player below to sign in as them.</div></div></div>";
        }
    }
    o += "<p class=\"g-sub\" style=\"margin-top:14px\">Click a player to become them. Maple is new and has \
          no sets yet, which makes Maple the one to start with; the others already have a season behind them.</p>\
          <div class=\"g-people\">";
    for (id, t, _) in ACCOUNTS {
        let (c, _) = main_of(id);
        let cur = if me == Some(id) { " aria-current=\"true\"" } else { "" };
        let start = if id == 1 { " is-start" } else { "" };
        o += &format!(
            "<form method=\"post\" action=\"/demo/as/{id}\"><button class=\"g-person{start}\" type=\"submit\"{cur}>\
             <b>{t}</b><small>{}</small></button></form>",
            character(c)
        );
    }
    o += "</div></section>";

    // Try a set
    o += "<section aria-labelledby=\"try\"><h2 id=\"try\">Try a set</h2>\
          <p class=\"g-sub\">Five steps, top to bottom. Each one lights up when it is your turn and gets a tick \
          when it is done. The buttons take you to the real page; use Guide ▸ in the yellow strip to come back.</p>\
          <ol class=\"g-steps\">";
    let step = |i: usize, title: &str, text: &str, action: String| {
        let s = state_of(i);
        let tick = if s == "done" { "<span class=\"g-tick\" aria-label=\"done\">✓</span>" } else { "" };
        format!(
            "<li class=\"g-step\" data-s=\"{s}\"><div class=\"g-num\" aria-hidden=\"true\">{}</div>\
             <h3>{title}{tick}</h3><p>{text}</p><div class=\"g-act\">{action}</div></li>",
            i + 1
        )
    };
    let why = |text: &str| format!("<span class=\"g-why\">{text}</span>");
    o += &step(
        0,
        "Sign in as Maple",
        "The site signs you in with Discord; here one click does it.",
        if me == Some(1) {
            why("You are Maple.")
        } else if signed {
            format!("{}{}", post_button("/demo/as/1", "Become Maple", true), why(&format!("You are {} now: that works too.", tag(me.unwrap_or(1)))))
        } else {
            post_button("/demo/as/1", "Sign in as Maple", true)
        },
    );
    let code_for = me.map(|id| code.clone().unwrap_or_else(|| demo_code(id))).unwrap_or_default();
    o += &step(
        1,
        "Save a code and join the queue",
        &format!(
            "To play on the ladder you save your Slippi connect code, then join the queue. This button does both{}. \
             You land on the queue page, which says you are waiting for an opponent.",
            if signed { format!(" with the code {code_for}") } else { String::new() }
        ),
        if !signed {
            format!("{}{}", post_button("/demo/join", "Save code and join", false), why("Sign in first."))
        } else if finished {
            format!("{}{}", post_button("/demo/join", "Queue for another set", true), why("Done. You can go again."))
        } else {
            post_button("/demo/join", "Save code and join", !joined)
        },
    );
    o += &step(
        2,
        "Get matched",
        "On the real site another player joins and the two of you are paired. This button brings in a made-up \
         opponent. The queue page then shows who you play and the code to dial.",
        if !joined {
            format!("{}{}", post_button("/demo/match", "Find me an opponent", false), why("Join the queue first."))
        } else {
            post_button("/demo/match", "Find me an opponent", !matched)
        },
    );
    o += &step(
        3,
        "Finish the set",
        "Normally you play the games in Slippi. This button plays them for you with made-up games and you win \
         the set. Give it a few seconds, then the set page opens with the score.",
        if !matched {
            format!("{}{}", post_button("/demo/finish-set", "Play the set for me", false), why("Get matched first."))
        } else {
            post_button("/demo/finish-set", "Play the set for me", !finished)
        },
    );
    let results = match (me, &set) {
        (Some(id), Some((s, _))) if finished => {
            let recap = share.as_deref().map_or(String::new(), |sh| format!("<a class=\"g-go\" href=\"/r/{sh}\">The recap</a>"));
            format!(
                "<div class=\"g-links\"><a class=\"g-go\" href=\"/ladder/sets/{s}\">The set page</a>{recap}\
                 <a class=\"g-go\" href=\"/ladder/players/{id}\">Your card</a>\
                 <a class=\"g-go\" href=\"/ladder\">The ladder</a><a class=\"g-go\" href=\"/\">Home</a></div>"
            )
        }
        _ => why("Finish a set first. Links to its pages show up here."),
    };
    o += &step(
        4,
        "See the results",
        "The set page has the score game by game. The recap tells the story of the set with the win chance swinging \
         back and forth. Your card now has a rank. The ladder lists you, and home shows the latest set.",
        results,
    );
    o += "</ol></section>";

    // What's new to look at
    let mine = me.map_or("/ladder/players/1".to_owned(), |id| format!("/ladder/players/{id}"));
    let overlays = match &key {
        Some(k) => format!(
            "<div class=\"g-also\"><a href=\"/overlay/{k}/scorebug\">Score bug</a><a href=\"/overlay/{k}/swing\">Swing</a>\
             <a href=\"/overlay/{k}/recap\">Recap</a></div>"
        ),
        None => String::new(),
    };
    let rows: [(&str, String, String); 8] = [
        ("Home", "/".into(), "The Broadcast card near the top: the latest set laid out like a TV score graphic.".into()),
        ("Ladder", "/ladder".into(), "The podium for the top three and the medals on the players' cards.".into()),
        ("Underdog card", "/ladder/players/13".into(), "Fennel ranks near the bottom but won a bracket: a gold medal on a copper card, and a shine for the win.".into()),
        ("Players", "/players".into(), "The binder: every player's card in a sleeve, all the same size, empty sleeves too.".into()),
        ("Schedule", "/schedule".into(), "The flip-clock countdown to the next bracket and the week's calendar.".into()),
        ("Brackets", "/events/1".into(), "One bracket in each state: 1 and 2 finished, 3 running now, 4 and 5 open for sign-ups. On 4 or 5, the Sign up button enters you right there on the page.".into()),
        ("Packs", "/packs".into(), format!("{}Every test player has three card packs waiting: an event pack, a season pack and a weekly collection pack. Open one and its cards go into your binder on Players (Mine). The Open pack button in the corner of the home page and of bracket 2 opens one over the page.", if signed { "" } else { "Sign in first. " })),
        ("Stream overlays", mine.clone(), format!("{} The overlays a streamer adds to OBS. On your own player page, the links are in the Overlays box on the side.", if signed { "" } else { "Sign in first." })),
    ];
    o += "<section aria-labelledby=\"new\"><h2 id=\"new\">What's new to look at</h2>\
          <p class=\"g-sub\">The redesigned pages. Each line says what changed, so you know where to look.</p><ul class=\"g-new\">";
    for (name, href, what) in rows {
        let extra = match name {
            "Brackets" => "<div class=\"g-also\">Brackets: <a href=\"/events/1\">1 finished</a><a href=\"/events/2\">2 finished</a>\
                           <a href=\"/events/3\">3 running</a><a href=\"/events/4\">4 sign-ups</a><a href=\"/events/5\">5 sign-ups</a></div>"
                .to_owned(),
            "Stream overlays" => overlays.clone(),
            _ => String::new(),
        };
        o += &format!("<li><a class=\"g-page\" href=\"{href}\">{name}</a><span>{what}</span>{extra}</li>");
    }
    o += "</ul></section>";

    // Reset
    o += &format!(
        "<section aria-labelledby=\"reset\"><h2 id=\"reset\">Reset everything</h2><div class=\"g-reset\">\
         <p>Puts the test site back to how it started: the made-up season and brackets come back, and every set, \
         code and queue spot you made goes. You stay signed in. It takes about two minutes: the page keeps loading until it is done.</p>{}</div></section>",
        post_button("/demo/reset", "Reset everything", true)
    );
    o += "</main></body></html>";
    Html(o).into_response()
}

// ---- setup ----------------------------------------------------------------------------------

/// The demo's finished brackets: a made-up name and the entrants (account ids) in the order
/// they finish, which is also their seeding.
const DEMO_EVENTS: [(&str, [i64; 4]); 2] = [("Harbour Weekly 12", [13, 11, 12, 14]), ("Lantern Cup 3", [3, 8, 6, 7])];

/// The schedule's other test events (invented names, the demo only): one live today, two open
/// for sign-ups, each with its start relative to now (seconds) and its entrants.
const DEMO_SCHEDULE: [(&str, &str, i64, [i64; 4]); 3] = [
    ("Harbour Weekly 13", "running", -3600, [1, 2, 4, 5]),
    ("Tidepool Open 1", "signup", 26 * 3600 + 14 * 60, [9, 10, 11, 12]),
    ("Lantern Cup 4", "signup", 4 * 86_400 + 2 * 3600, [3, 6, 7, 8]),
];

/// A single-elimination event `id` in which the earlier of `finish` wins every set: complete,
/// or (`state` "running") with only its first set played, or ("signup") not drawn yet.
async fn seed_event(state: &AppState, id: i64, name: &str, finish: &[i64; 4], at: i64) {
    seed_event_as(state, id, name, finish, at, "complete").await;
}

async fn seed_event_as(state: &AppState, id: i64, name: &str, finish: &[i64; 4], at: i64, st: &str) {
    let mut b = bracket::build(bracket::Format::SingleElim, 4).expect("bracket");
    let mut played = 0;
    loop {
        if (st == "running" && played == 1) || st == "signup" {
            break;
        }
        played += 1;
        let ready = b.ready_sets();
        let Some(&set) = ready.first() else { break };
        let slot = |i: usize| match b.sets[set as usize].slots[i] {
            bracket::Slot::Entrant(e) => e,
            _ => u32::MAX,
        };
        // Entrant ids are seeds, and seeds are the finishing order: the lower id wins.
        let winner = u8::from(slot(1) < slot(0));
        b.report(set, winner).expect("report");
    }
    assert_eq!(b.is_complete(), st == "complete");
    let ruleset = serde_json::to_string(&state.cfg.ruleset).expect("ruleset");
    let json = (st != "signup").then(|| serde_json::to_string(&b).expect("bracket json"));
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at, starts_at)
         VALUES (?, ?, 'single_elim', ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(name)
    .bind(ruleset)
    .bind(st)
    .bind(json)
    .bind(at.min(now_unix()))
    .bind(at)
    .execute(&state.db)
    .await
    .expect("event");
    for (seed, account) in finish.iter().enumerate() {
        exec(state, &format!(
            "INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES ({id}, 'demo-key-{account}', {seed}, 'demo')"
        )).await;
    }
}

async fn exec(state: &AppState, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(&state.db).await.expect(sql);
}

/// The demo data: the test accounts, a season of sets between them, finished brackets and the
/// schedule's events. Returns the last set id it made.
async fn seed(state: &AppState) -> i64 {
    for (id, t, code) in ACCOUNTS {
        exec(state, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, '{}', 1, 1)", sub(id))).await;
        exec(state, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('demo-key-{id}', '{t}', 1, {id})")).await;
        if let Some(code) = code {
            exec(state, &format!("INSERT INTO ladder_links (account_id, code, linked_at) VALUES ({id}, '{code}', 1)")).await;
        }
    }
    // A season of earlier sets through the same queue and ingest (STRENGTH), so the leaderboard,
    // the recent sets and the players' cards have rows before the tester's own.
    //
    // They are a season from before the ladder's stage rule (`DEMO_STAGE_RULE=1`): each becomes
    // active through a state whose config has no `procedure_secret`, so the ready check gives it
    // no `proc_def` (procedure.rs `assign_ladder_def`, the rule's cut-off) and the queue's tick
    // never starts a procedure on it, however its timing falls against the seeding. Their
    // synthetic games are on Battlefield; under the rule each would be a wrong stage and the set
    // would never end.
    let mut pre_rule = (*state.cfg).clone();
    if let Some(l) = pre_rule.ladder.as_mut() {
        l.procedure_secret = None;
    }
    let mut pre_rule_state = state.clone();
    pre_rule_state.cfg = Arc::new(pre_rule);
    let now = now_unix();
    let mut k = 0;
    for gap in 1..=4 {
        for i in 0..STRENGTH.len() - gap {
            let (hi, lo) = (STRENGTH[i], STRENGTH[i + gap]);
            k += 1;
            let winner = if k % 4 == 0 { lo } else { hi };
            for id in [hi, lo] {
                ladder::queue::join(&pre_rule_state, id, now).await.expect("join").expect("joined");
            }
            // Alive in the queue past the pairing below (queue liveness), which is late enough
            // that the rating window covers any gap between the two (the background tick may pair
            // them first); then both clients are seen, so the pairing starts (the ready check,
            // through `pre_rule_state`: no stage rule).
            exec(state, &format!("UPDATE ladder_queue SET client_until = {} WHERE account_id IN ({hi}, {lo})", now + 100_000)).await;
            ladder::queue::pair(&pre_rule_state, now + 3600).await.expect("pair");
            for id in [hi, lo] {
                ladder::queue::touch(&pre_rule_state, id, now, false).await.expect("seen");
            }
            let seed = active_set(state, hi).await.expect("seed set");
            play_out(state, seed, winner).await.expect("seed set played");
        }
    }

    // Two finished brackets this season, so the cards wear medals and the foil: an underdog
    // from the copper tail wins one (a gold medal on a copper frame, and the event win's foil),
    // the ladder's top players place in the other.
    // Past events on the evenings before today, so the schedule's calendar and posters have a week.
    // The season began a week ago, so those events count toward its cards' medals.
    exec(state, &format!("UPDATE ladder_seasons SET started_at = {}", now - 7 * 86_400)).await;
    for (n, (name, finish)) in DEMO_EVENTS.iter().enumerate() {
        seed_event(state, n as i64 + 1, name, finish, now - (4 - 2 * n as i64) * 86_400).await;
    }
    for (n, (name, st, start, entrants)) in DEMO_SCHEDULE.iter().enumerate() {
        let id = (DEMO_EVENTS.len() + n) as i64 + 1;
        // FLOW_DEMO_QUIET=1: nothing live (the running bracket is finished), for the landing's
        // quiet state.
        let st = if *st == "running" && std::env::var_os("FLOW_DEMO_QUIET").is_some() { "complete" } else { st };
        seed_event_as(state, id, name, entrants, now + start, st).await;
    }

    seed_packs(state).await;
    seed_admin(state).await;

    sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM ladder_sets")
        .fetch_one(&state.db)
        .await
        .expect("last seeded set")
}

/// What the organiser page (`/admin/`, as [`ADMIN`]) has to show: two series (one paused; the
/// series tick makes the live one's next event within seconds), an event starting in twenty
/// minutes with check-in open (two of its five entrants checked in, [`ADMIN`] not yet), the
/// last seeded ladder set disputed, a report on a game of the set before it and a review-queue
/// item on the running bracket's open set.
async fn seed_admin(state: &AppState) {
    use autobracket_server::audit::Actor;
    use autobracket_server::series::{insert_event, NewEvent};
    let now = now_unix();
    exec(state, &format!(
        "INSERT INTO event_series (name_pattern, format, best_of, cadence, weekday, time_mins, tz, checkin_mins, created_at)
         VALUES ('Harbour Weekly #{{n}}', 'single_elim', 3, 'weekly', 3, 1170, 'Europe/London', 30, {now})"
    )).await;
    exec(state, &format!(
        "INSERT INTO event_series (name_pattern, format, cadence, every, monthday, time_mins, tz, checkin_mins, paused_at, created_at)
         VALUES ('Lantern Monthly #{{n}}', 'double_elim', 'monthly', 1, 1, 1080, 'America/New_York', 45, {now}, {now})"
    )).await;
    let mut conn = state.db.acquire().await.expect("conn");
    let ruleset = autobracket_server::rules::current(&mut conn, &state.cfg).await.expect("ruleset");
    let ev = NewEvent {
        name: "Driftwood Doubles 2".into(),
        format: bracket::Format::SingleElim,
        ruleset,
        starts_at: Some(now + 20 * 60),
        description: None,
        series_id: None,
        checkin_mins: Some(30),
    };
    let id = insert_event(&mut conn, &Actor::System, &ev, now).await.expect("check-in event");
    for (seed, account) in [ADMIN, 3, 6, 7, 8].into_iter().enumerate() {
        let checked = if seed == 1 || seed == 2 { format!("{}", now - 120) } else { "NULL".into() };
        exec(state, &format!(
            "INSERT INTO entrants (event_id, player_key, seed, engine_build, checked_in_at) VALUES ({id}, 'demo-key-{account}', {seed}, 'demo', {checked})"
        )).await;
    }
    exec(state, &format!("UPDATE events SET checkin_posted_at = {now}, signup_posted_at = {now} WHERE id = {id}")).await;

    let last: i64 = sqlx::query_scalar("SELECT MAX(id) FROM ladder_sets").fetch_one(&state.db).await.expect("sets");
    exec(state, &format!("UPDATE ladder_sets SET state = 'disputed', reason = 'mismatch' WHERE id = {last}")).await;
    exec(state, &format!(
        "UPDATE ladder_games SET state = 'disputed', reason = 'mismatch' WHERE id = (SELECT MAX(id) FROM ladder_games WHERE set_id = {last})"
    )).await;
    let (game, who): (i64, i64) = sqlx::query_as(
        "SELECT g.id, s.b FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE g.set_id = ? ORDER BY g.id LIMIT 1",
    )
    .bind(last - 1)
    .fetch_one(&state.db)
    .await
    .expect("reported game");
    exec(state, &format!("INSERT INTO game_reports (game_id, account_id, created_at) VALUES ({game}, {who}, {})", now - 900)).await;
    exec(state, &format!(
        "INSERT INTO queue (event_id, set_id, game_id, reason, state, created_at, detail) VALUES (3, 1, NULL, 'no-show', 'open', {}, NULL)",
        now - 600
    )).await;

    // Live sets: an active ladder set 1–0 in game 2, on the relay and pinned on the channel; an
    // active one idle for a while with one side unseen; a pending pairing.
    let season: i64 = sqlx::query_scalar("SELECT MAX(id) FROM ladder_seasons").fetch_one(&state.db).await.expect("season");
    let live_set = |a: i64, b: i64, st: &str, ago: i64, alive: (i64, i64), wins: (i64, i64)| {
        let db = state.db.clone();
        let st = st.to_owned();
        async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b, created_at,
                     last_activity_at, ready_by, seen_a, seen_b, alive_a, alive_b)
                 VALUES (?1, ?2, ?3, (SELECT code FROM ladder_links WHERE account_id = ?2),
                         (SELECT code FROM ladder_links WHERE account_id = ?3), 3, ?4, ?5, ?6, ?7, ?7,
                         CASE WHEN ?4 = 'pending' THEN ?7 + 180 END, 1, 0, ?8, ?9) RETURNING id",
            )
            .bind(season)
            .bind(a)
            .bind(b)
            .bind(&st)
            .bind(wins.0)
            .bind(wins.1)
            .bind(now - ago)
            .bind(alive.0)
            .bind(alive.1)
            .fetch_one(&db)
            .await
            .expect("live set")
        }
    };
    let on = live_set(4, 5, "active", 420, (now - 3, now - 2), (1, 0)).await;
    exec(state, &format!(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b, winner_side,
             stocks_a, stocks_b, last_frame, client, replay_sha256, uploaded_a, uploaded_b, end_kind)
         VALUES ({on}, 'live-1', 1, 'counted', {}, 31, 2, 20, 0, 2, 0, 9000, 'gd-rust', '', 1, 0, 'game')",
        now - 200
    )).await;
    state.live.set(ladder::relay::LADDER_EVENT, on).connect(2, now);
    state.channel.pin(Some((ladder::relay::LADDER_EVENT, on)));
    let _idle = live_set(9, 10, "active", 900, (now - 840, now - 20), (0, 0)).await;
    let _pending = live_set(11, 12, "pending", 30, (0, 0), (0, 0)).await;
}

/// One card pack of each kind for every test account, to open on `/packs`: the grant jobs'
/// own packs where the account qualifies (an event it entered, the sets it played this week),
/// and for the rest the same kind of pack made here. The season pack is of the open season
/// (the demo has no ended one): the account's card and those of the players it beat, or the
/// board's top five for an account without a card.
async fn seed_packs(state: &AppState) {
    use autobracket_server::cards::Deck;
    use autobracket_server::packs::{self, Kind};
    let now = now_unix();
    for (n, _) in DEMO_EVENTS.iter().enumerate() {
        packs::grant_event(state, n as i64 + 1, now).await.expect("event packs");
    }
    packs::grant_week(state, now, now).await.expect("collection packs");
    let cfg = state.cfg.ladder.as_ref().expect("ladder");
    let mut conn = state.db.acquire().await.expect("conn");
    let season = ladder::current_season(&mut conn, now).await.expect("season");
    let deck = Deck::open(&state.db, &mut conn, cfg, season).await.expect("deck").expect("season");
    let top: Vec<i64> = STRENGTH[..5].to_vec();
    let week = packs::week_start(now);
    // The last demo event's podium, for accounts that did not enter it.
    let podium: Vec<i64> = DEMO_EVENTS[DEMO_EVENTS.len() - 1].1[..3].to_vec();
    let event = DEMO_EVENTS.len() as i64;
    for (id, _, _) in ACCOUNTS {
        let has = |kind: &'static str| {
            let db = state.db.clone();
            async move {
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM pack_grants WHERE account_id = ? AND kind = ?")
                    .bind(id)
                    .bind(kind)
                    .fetch_one(&db)
                    .await
                    .expect("grants")
                    > 0
            }
        };
        if !has("event").await {
            let mut who = podium.clone();
            who.push(id);
            let cards = packs::snapshot(&mut conn, cfg, &deck, &who).await.expect("cards");
            packs::grant(state, id, Kind::Event, event, &cards, now).await.expect("event pack");
        }
        if !has("collection").await {
            let cards = packs::snapshot(&mut conn, cfg, &deck, &top).await.expect("cards");
            packs::grant(state, id, Kind::Collection, week, &cards, now).await.expect("collection pack");
        }
        let beaten: Vec<i64> = sqlx::query_scalar(
            "SELECT CASE WHEN a = ?1 THEN b ELSE a END AS opp FROM ladder_sets
             WHERE season_id = ?2 AND state = 'done' AND winner = ?1 GROUP BY opp ORDER BY COUNT(*) DESC, opp",
        )
        .bind(id)
        .bind(season)
        .fetch_all(&mut *conn)
        .await
        .expect("beaten");
        let mut who = vec![id];
        who.extend(beaten);
        let mut cards = packs::snapshot(&mut conn, cfg, &deck, &who).await.expect("cards");
        if cards.first().is_none_or(|c| c.account != id) {
            cards = packs::snapshot(&mut conn, cfg, &deck, &top).await.expect("cards");
        }
        packs::grant(state, id, Kind::Season, season, &cards, now).await.expect("season pack");
    }
}

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(43460);
    // The identity layer wants an https origin; the middleware maps the page's own to it.
    let origin = autobracket_server::testkit::TEST_ORIGIN.to_owned();
    // -1 until the demo data is seeded: the middleware answers "setting up" until then.
    let seeded = Arc::new(AtomicI64::new(-1));
    let seeded_r = seeded.clone();
    let app = TestApp::spawn_identity_wrapped(
        move |cfg| {
            cfg.bind = format!("127.0.0.1:{port}");
            cfg.ladder = Some(LadderConfig {
                members_only: false,
                // Nobody is timed out of a set while clicking around.
                no_show_secs: 7 * 86_400,
                idle_secs: 7 * 86_400,
                abandoned_set_secs: 0,
                left_set_secs: 0,
                // The seeded players are established after a few sets, so the board orders
                // them by rating.
                provisional_sets: 3,
                // The ladder's stage rule (`/demo/pick`), with `DEMO_STAGE_RULE=1` only: the
                // synthetic set of `/demo/finish-set` is not played on the drawn stages. A
                // made-up key for this demo.
                procedure_secret: std::env::var_os("DEMO_STAGE_RULE").map(|_| {
                    ladder::config::ProcedureSecret("flow-demo-procedure-key-not-a-secret-0123".into())
                }),
                ..LadderConfig::default()
            });
            // A channel key, so the organiser page's Live sets shows the stream actions.
            let key = std::env::temp_dir().join(format!("flow-demo-channel-{port}"));
            std::fs::write(&key, "flowdemoc0ffee00flowdemoc0ffee00flowdemo").expect("channel key file");
            cfg.stream.channel_overlay_key_file = Some(key);
            cfg.art = std::env::var_os("ART_DIR")
                .map(|dir| autobracket_server::art::ArtConfig { dir: dir.into() });
        },
        move |router, state, signer| {
            let demo = Demo {
                state: state.clone(),
                signer,
                origin,
                seeded: seeded_r,
                busy: Arc::default(),
            };
            let routes = Router::new()
                .route("/demo", get(index))
                .route("/demo/as/{id}", get(sign_in_as).post(sign_in_as))
                .route("/demo/out", get(sign_out).post(sign_out))
                .route("/demo/join", get(save_and_join).post(save_and_join))
                .route("/demo/reset", get(|| async { Redirect::to("/demo") }).post(reset))
                .route("/demo/match", get(opponent_joins).post(opponent_joins))
                .route("/demo/finish-set", get(finish_set).post(finish_set))
                .route("/demo/pick", get(loser_pick).post(loser_pick))
                .with_state(demo.clone());
            routes.merge(router).layer(middleware::from_fn_with_state(demo, sign_in_layer))
        },
    )
    .await;
    seeded.store(seed(&app.state).await, Ordering::SeqCst);

    let url = &app.url;
    println!("flow demo guide: {url}/demo");
    println!("ready");
    std::future::pending::<()>().await;
}
