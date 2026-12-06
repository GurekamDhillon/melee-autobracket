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
//! - `/demo/as/<id>` signs in as test account `<id>` (a cookie). A middleware turns that cookie
//!   into the headers the real auth proxy adds (`X-Auth-Request-User`, a signed `X-Id-Token`,
//!   `X-Autobracket-Proxy`), so the identity layer runs exactly as in production.
//! - `/demo/out` signs out; `/oauth2/sign_in` (the site's own "Sign in") goes to `/demo`.
//! - `/demo/match`: a second test account joins the queue and the two are paired.
//! - `/demo/finish-set`: (matching first if needed) the set is played out with synthetic replays
//!   through the ladder's broadcast ingest, both players' streams, so the set is counted, rated
//!   and its recaps built; then the win% worker runs with a synthetic model.

use std::sync::Arc;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::recap;
use autobracket_server::testkit::{TestApp, WebSigner};
use autobracket_server::AppState;
use axum::extract::{Path, Request, State};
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

/// The demo bar's style (its hash goes into the page's CSP, which pins inline styles).
const BAR_CSS: &str = "#demo-bar{position:fixed;left:0;right:0;bottom:0;z-index:9999;display:flex;\
flex-wrap:wrap;gap:6px 14px;align-items:center;padding:7px 12px;background:#111;color:#ffd84a;\
font:13px/1.3 ui-monospace,monospace;border-top:2px solid #ffd84a}#demo-bar a{color:#fff}\
#demo-bar b{color:#111;background:#ffd84a;padding:1px 6px}body{padding-bottom:48px}";

fn bar(me: Option<i64>) -> String {
    let state = match me {
        Some(id) => format!("signed in as test {id} ({})", tag(id)),
        None => "signed out".to_owned(),
    };
    let switch: Vec<String> = ACCOUNTS
        .iter()
        .map(|(id, t, _)| format!(r#"<a href="/demo/as/{id}">test {id} ({t})</a>"#))
        .collect();
    format!(
        r#"<style>{BAR_CSS}</style><div id="demo-bar"><b>DEMO</b><span>{state}</span>
<span>switch: {}</span><a href="/demo/out">sign out</a><a href="/demo/match">opponent joins</a>
<a href="/demo/finish-set">finish set</a><a href="/demo">demo index</a></div>"#,
        switch.join(" ")
    )
}

/// The middleware: turns the demo cookie into the auth proxy's headers, sends the site's
/// sign-in and sign-out links to the demo's own, and shows the demo bar on every page.
async fn sign_in_layer(State(demo): State<Demo>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path.starts_with("/oauth2/sign_in") || path.starts_with("/oauth2/start") {
        return Redirect::to("/demo").into_response();
    }
    if path.starts_with("/oauth2/sign_out") {
        return Redirect::to("/demo/out").into_response();
    }
    let me = who(req.headers());
    let h = req.headers_mut();
    // Never trust identity headers from the browser: only the cookie signs in.
    for name in ["x-auth-request-user", "x-id-token", "x-autobracket-proxy"] {
        h.remove(name);
    }
    if let Some(id) = me {
        for (name, value) in demo.signer.headers(&sub(id)) {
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
    let at = text.rfind("</body>").unwrap_or(text.len());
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
        return (StatusCode::NOT_FOUND, Html("<p>No such test account</p><a href=\"/demo\">Demo</a>")).into_response();
    }
    cookie_redirect(format!("{COOKIE}={id}; Path=/; HttpOnly; SameSite=Lax"), "/ladder/queue")
}

async fn sign_out() -> Response {
    cookie_redirect(format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"), "/ladder/queue")
}

fn label_page(status: StatusCode, label: &str) -> Response {
    let page = format!(
        "<!DOCTYPE html><html><head><title>Demo</title></head><body><h1>{label}</h1>\
         <p><a href=\"/ladder/queue\">Queue</a> · <a href=\"/demo\">Demo</a></p></body></html>"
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
        ladder::queue::pair(state, at).await.expect("pairing");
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

async fn opponent_joins(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    match match_for(&demo.state, me).await {
        Ok(_) => Redirect::to("/ladder/queue").into_response(),
        Err(label) => label_page(StatusCode::CONFLICT, label),
    }
}

async fn finish_set(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let Some(me) = who(&headers) else { return Redirect::to("/demo").into_response() };
    let set = match match_for(&demo.state, me).await {
        Ok(set) => set,
        Err(label) => return label_page(StatusCode::CONFLICT, label),
    };
    if let Err(label) = play_out(&demo.state, set, me).await {
        return label_page(StatusCode::UNPROCESSABLE_ENTITY, label);
    }
    Redirect::to(&format!("/ladder/sets/{set}")).into_response()
}

// ---- the index --------------------------------------------------------------------------------

async fn index(State(demo): State<Demo>, headers: HeaderMap) -> Response {
    let db = &demo.state.db;
    let me = who(&headers);
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Demo</title></head><body>\
         <h1>melee.rs ladder · local demo</h1><h2>Test accounts</h2><ul>",
    );
    for (id, t, code) in ACCOUNTS {
        out += &format!(
            "<li><a href=\"/demo/as/{id}\">sign in as test {id}</a> · {t} · {}</li>",
            code.unwrap_or("no code")
        );
    }
    out += "</ul><h2>Click path</h2><ol>\
        <li><a href=\"/demo/as/1\">Sign in as test 1 (Maple)</a></li>\
        <li>Queue page: save a code (e.g. MAPL#1), then Join queue</li>\
        <li><a href=\"/demo/match\">Opponent joins</a> (Zest): the queue page shows Matched</li>\
        <li><a href=\"/demo/finish-set\">Finish set</a>: the set page, 2–1</li>\
        <li>Player page: recap links per set, the overlay URLs</li>\
        <li><a href=\"/ladder\">Ladder</a>: the leaderboard</li></ol>\
        <h2>Pages</h2><ul><li><a href=\"/ladder\">/ladder</a></li><li><a href=\"/ladder/queue\">/ladder/queue</a></li>";
    if let Some(id) = me {
        out += &format!("<li><a href=\"/ladder/players/{id}\">/ladder/players/{id}</a> (yours)</li>");
        let key: Option<String> = sqlx::query_scalar("SELECT key FROM overlay_keys WHERE account_id = ?")
            .bind(id)
            .fetch_optional(db)
            .await
            .unwrap_or(None);
        if let Some(key) = key {
            for kind in ["scorebug", "swing", "recap"] {
                out += &format!("<li><a href=\"/overlay/{key}/{kind}\">overlay · {kind}</a></li>");
            }
        }
        let recaps: Vec<(i64, String)> = sqlx::query_as(
            "SELECT subject_id, share_id FROM recaps WHERE account_id = ? AND scope = 'set' ORDER BY subject_id",
        )
        .bind(id)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        for (set, share) in recaps {
            out += &format!(
                "<li><a href=\"/ladder/sets/{set}\">set {set}</a> · <a href=\"/r/{share}\">recap</a> · \
                 <a href=\"/l/recap/{share}\">share link</a></li>"
            );
        }
    }
    out += "</ul></body></html>";
    Html(out).into_response()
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

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args().nth(1).and_then(|p| p.parse().ok()).unwrap_or(43460);
    // The identity layer wants an https origin; the middleware maps the page's own to it.
    let origin = autobracket_server::testkit::TEST_ORIGIN.to_owned();
    let app = TestApp::spawn_identity_wrapped(
        move |cfg| {
            cfg.bind = format!("127.0.0.1:{port}");
            cfg.ladder = Some(LadderConfig {
                members_only: false,
                // Nobody is timed out of a set while clicking around.
                no_show_secs: 7 * 86_400,
                idle_secs: 7 * 86_400,
                // The seeded players are established after a few sets, so the board orders
                // them by rating.
                provisional_sets: 3,
                ..LadderConfig::default()
            });
            cfg.art = std::env::var_os("ART_DIR")
                .map(|dir| autobracket_server::art::ArtConfig { dir: dir.into() });
        },
        move |router, state, signer| {
            let demo = Demo { state: state.clone(), signer, origin };
            let routes = Router::new()
                .route("/demo", get(index))
                .route("/demo/as/{id}", get(sign_in_as))
                .route("/demo/out", get(sign_out))
                .route("/demo/match", get(opponent_joins).post(opponent_joins))
                .route("/demo/finish-set", get(finish_set).post(finish_set))
                .with_state(demo.clone());
            routes.merge(router).layer(middleware::from_fn_with_state(demo, sign_in_layer))
        },
    )
    .await;
    let state = &app.state;
    for (id, t, code) in ACCOUNTS {
        exec(state, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, '{}', 1, 1)", sub(id))).await;
        exec(state, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('demo-key-{id}', '{t}', 1, {id})")).await;
        if let Some(code) = code {
            exec(state, &format!("INSERT INTO ladder_links (account_id, code, linked_at) VALUES ({id}, '{code}', 1)")).await;
        }
    }
    // A season of earlier sets through the same queue and ingest (STRENGTH), so the leaderboard,
    // the recent sets and the players' cards have rows before the tester's own.
    let now = now_unix();
    let mut k = 0;
    for gap in 1..=4 {
        for i in 0..STRENGTH.len() - gap {
            let (hi, lo) = (STRENGTH[i], STRENGTH[i + gap]);
            k += 1;
            let winner = if k % 4 == 0 { lo } else { hi };
            for id in [hi, lo] {
                ladder::queue::join(state, id, now).await.expect("join").expect("joined");
            }
            // Late enough that the rating window covers any gap between the two.
            ladder::queue::pair(state, now + 3600).await.expect("pair");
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
        seed_event_as(state, id, name, entrants, now + start, st).await;
    }

    let url = &app.url;
    println!("flow demo: {url}/demo");
    println!("sign in as test 1 (Maple): {url}/demo/as/1");
    println!("queue: {url}/ladder/queue · ladder: {url}/ladder");
    println!("opponent joins: {url}/demo/match · finish set: {url}/demo/finish-set");
    println!("ready");
    std::future::pending::<()>().await;
}
