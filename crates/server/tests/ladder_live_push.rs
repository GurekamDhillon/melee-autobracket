//! A ladder player's own game client pushing its live game (ladder/live_push.rs): the shared
//! fixture (`tests/fixtures/ladder_live_push.jsonl`, the same file the game's sender is tested
//! against) reaches `/v1/live/0/{set}` viewers and `/v1/live?event=0`; the auth, game and set
//! checks; resume after a reconnect; the caps; first source wins against the other player's
//! client and the ladder viewer.

use std::time::Duration;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::live::Source;
use autobracket_server::testkit::{TestApp, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use reqwest::Method;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const FIXTURE: &str = include_str!("fixtures/ladder_live_push.jsonl");

/// The fixture: the input's raw event bytes, concatenated, and the client's messages in order
/// (the `connect_request` first).
fn fixture() -> (Vec<u8>, Vec<String>) {
    let mut lines = FIXTURE.lines();
    let head: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(head["fixture"], "ladder-live-push");
    assert_eq!(head["version"], 1);
    let mut raw = Vec::new();
    for i in head["input"].as_array().unwrap() {
        raw.extend(base64::engine::general_purpose::STANDARD.decode(i["raw"].as_str().unwrap()).unwrap());
    }
    (raw, lines.map(str::to_owned).collect())
}

fn token(app: &TestApp, sub: &str) -> String {
    let now = now_unix();
    app.sign_id_token(
        "t1",
        &json!({"iss": TEST_ISSUER, "aud": [TEST_NATIVE_CLIENT_ID], "sub": sub, "iat": now, "exp": now + 3600}),
    )
}

async fn call(app: &TestApp, sub: &str, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let mut r = reqwest::Client::new()
        .request(method, format!("{}{path}", app.url))
        .header("authorization", format!("Bearer {}", token(app, sub)));
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

async fn spawn() -> TestApp {
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("warn").try_init();
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, verify_sample_pct: 0, ..LadderConfig::default() })
    })
    .await
}

/// sub-1 (TEST#001, side a) and sub-2 (TEST#002, side b) in an active ladder set; sub-3
/// (TEST#003) linked, in no set. Returns the set id.
async fn paired(app: &TestApp) -> i64 {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002"), ("sub-3", "TEST#003")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    }
    for sub in ["sub-1", "sub-2"] {
        let r = call(app, sub, Method::POST, "/ladder/api/queue", None).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
    let id = sqlx::query_scalar("SELECT id FROM ladder_sets WHERE state = 'active' ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    ladder::tick(&app.state, now_unix()).await.unwrap();
    id
}

fn ws_url(app: &TestApp, path: &str) -> String {
    format!("{}{path}", app.url.replacen("http", "ws", 1))
}

/// Opens the push WebSocket as `sub` (None: no Authorization). `Err((status, body))` when the
/// upgrade is refused.
async fn push(app: &TestApp, sub: Option<&str>, set: i64, n: i64) -> Result<Ws, (u16, String)> {
    let mut req = ws_url(app, &format!("/ladder/api/sets/{set}/games/{n}/live")).into_client_request().unwrap();
    if let Some(sub) = sub {
        req.headers_mut().insert("authorization", format!("Bearer {}", token(app, sub)).parse().unwrap());
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => {
            let body = res.body().as_ref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            Err((res.status().as_u16(), body))
        }
        Err(e) => panic!("push connect: {e}"),
    }
}

/// Sends the `connect_request` and returns the server's `connect_reply` cursor.
async fn handshake(ws: &mut Ws, cursor: u64) -> u64 {
    ws.send(Message::Text(json!({"type": "connect_request", "cursor": cursor, "version": 1}).to_string().into()))
        .await
        .unwrap();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("a reply in time").unwrap().unwrap();
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            assert_eq!(v["type"], "connect_reply");
            return v["cursor"].as_u64().unwrap();
        }
    }
}

async fn send_all(ws: &mut Ws, msgs: &[String]) {
    for m in msgs {
        ws.send(Message::Text(m.clone().into())).await.unwrap();
    }
}

/// A viewer's messages until `end_game`: the kinds, the game numbers and the payload bytes.
async fn watch_game(ws: &mut Ws) -> (Vec<String>, Vec<i64>, Vec<u8>) {
    let (mut kinds, mut games, mut bytes) = (Vec::new(), Vec::new(), Vec::new());
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("in time").unwrap().unwrap();
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        let kind = v["type"].as_str().unwrap().to_owned();
        games.push(v["game_no"].as_i64().unwrap());
        if kind == "game_event" {
            bytes.extend(base64::engine::general_purpose::STANDARD.decode(v["payload"].as_str().unwrap()).unwrap());
        }
        kinds.push(kind.clone());
        if kind == "end_game" {
            return (kinds, games, bytes);
        }
    }
}

async fn viewer(app: &TestApp, set: i64) -> Ws {
    tokio_tungstenite::connect_async(ws_url(app, &format!("/v1/live/0/{set}"))).await.unwrap().0
}

async fn live_list(app: &TestApp) -> Value {
    reqwest::get(format!("{}/v1/live?event=0", app.url)).await.unwrap().json().await.unwrap()
}

#[tokio::test]
async fn a_pushed_game_reaches_viewers_and_the_listing() {
    let app = spawn().await;
    let set = paired(&app).await;
    let (raw, msgs) = fixture();
    let mut ws = push(&app, Some("sub-1"), set, 1).await.expect("the push is taken");
    assert_eq!(handshake(&mut ws, 0).await, 0);
    // The start and the first frames, then a viewer joins mid-game, then the rest.
    send_all(&mut ws, &msgs[1..5]).await;
    let mut v = None;
    for _ in 0..50 {
        if live_list(&app).await.as_array().is_some_and(|a| !a.is_empty()) {
            v = Some(viewer(&app, set).await);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut v = v.expect("the set is listed live");
    let list = live_list(&app).await;
    assert_eq!(list[0]["event_id"], 0);
    assert_eq!(list[0]["set_id"], set);
    assert_eq!(list[0]["game_no"], 1);
    // Bracket listings stay bracket-only.
    let all: Value = reqwest::get(format!("{}/v1/live", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(all, json!([]));
    send_all(&mut ws, &msgs[5..]).await;
    // The client's end check: a connect_request on the open link answers what the server has.
    assert_eq!(handshake(&mut ws, 0).await, (msgs.len() - 1) as u64);
    let (kinds, games, bytes) = watch_game(&mut v).await;
    assert_eq!(kinds.first().map(String::as_str), Some("start_game"));
    assert!(games.iter().all(|g| *g == 1));
    assert_eq!(bytes, raw, "the viewer gets the pushed game's event bytes, in order, once");
    assert!(matches!(app.state.live.get(0, set).unwrap().source(), Some(Source::Push(_))));
    let list = live_list(&app).await;
    assert_eq!(list[0]["ended"], true);
    assert_eq!(list[0]["gaps"], 0);
}

#[tokio::test]
async fn a_reconnect_resumes_from_the_servers_cursor() {
    let app = spawn().await;
    let set = paired(&app).await;
    let (raw, msgs) = fixture();
    let mut ws = push(&app, Some("sub-2"), set, 1).await.expect("the push is taken");
    assert_eq!(handshake(&mut ws, 0).await, 0);
    send_all(&mut ws, &msgs[1..7]).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut v = viewer(&app, set).await;
    drop(ws); // the link drops without a close
    let mut ws = push(&app, Some("sub-2"), set, 1).await.expect("the same player reconnects");
    let at = handshake(&mut ws, 0).await;
    assert_eq!(at, 6, "the server needs cursor 6 next (six messages stored)");
    // (msgs[0] is the connect_request: the message with cursor c is msgs[c + 1].)
    // A client that resends a little before the server's cursor is deduplicated.
    send_all(&mut ws, &msgs[(at as usize + 1)..]).await;
    send_all(&mut ws, &msgs[3..4]).await;
    let (_, _, bytes) = watch_game(&mut v).await;
    assert_eq!(bytes, raw);
    assert_eq!(live_list(&app).await[0]["gaps"], 0);
}

#[tokio::test]
async fn only_a_signed_in_player_of_an_active_ladder_set_may_push() {
    let app = spawn().await;
    let set = paired(&app).await;
    let tok = token(&app, "sub-1");
    let check = |r: Result<Ws, (u16, String)>, want: u16, what: &str| {
        let (status, body) = r.err().unwrap_or_else(|| panic!("{what}: taken"));
        assert_eq!(status, want, "{what}: {body}");
        assert!(!body.contains(&tok) && !body.contains("eyJ"), "{what}: no token in the answer");
        body
    };
    let b = check(push(&app, None, set, 1).await, 401, "no sign-in");
    assert!(b.contains("bearer_required"));
    check(push(&app, Some("sub-3"), set, 1).await, 404, "a player not in the set");
    check(push(&app, Some("sub-1"), set + 100, 1).await, 404, "no such set");
    check(push(&app, Some("sub-1"), set, 0).await, 400, "game 0");
    check(push(&app, Some("sub-1"), set, 99).await, 400, "game 99");
    // A browser's session is not a game's sign-in.
    let w = app.web(&autobracket_server::testkit::TestWeb::player("sub-1"));
    let r = w.request(Method::GET, &format!("/ladder/api/sets/{set}/games/1/live"), &[]).send().await.unwrap();
    assert_eq!(r.status(), 401);
    // A bracket set's row is not pushed here.
    sqlx::query("UPDATE ladder_sets SET event_id = 1 WHERE id = ?").bind(set).execute(&app.state.db).await.unwrap();
    let b = check(push(&app, Some("sub-1"), set, 1).await, 409, "a bracket set");
    assert!(b.contains("bracket_set"));
    sqlx::query("UPDATE ladder_sets SET event_id = NULL, state = 'done' WHERE id = ?").bind(set).execute(&app.state.db).await.unwrap();
    let b = check(push(&app, Some("sub-1"), set, 1).await, 409, "a set no longer in play");
    assert!(b.contains("not_active"));
    assert_eq!(live_list(&app).await, json!([]));
}

#[tokio::test]
async fn the_first_source_wins() {
    let app = spawn().await;
    let set = paired(&app).await;
    let (_, msgs) = fixture();
    let mut a = push(&app, Some("sub-1"), set, 1).await.expect("the first push is taken");
    assert_eq!(handshake(&mut a, 0).await, 0);
    send_all(&mut a, &msgs[1..4]).await;
    // The other player's client: refused while the first one's connection holds the set.
    let (s, body) = push(&app, Some("sub-2"), set, 1).await.err().expect("the second push is refused");
    assert_eq!(s, 409);
    assert!(body.contains("fed_elsewhere"));
    // The viewer: a broadcast's game of the set is not followed while the push holds it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game_20261211T120000.slp");
    std::fs::write(&path, b"{U\x03raw[$U#l\0\0\0\0").unwrap();
    let bc = ladder_viewer::Broadcast {
        id: "b1".into(),
        name: "TEST#002".into(),
        broadcaster: ladder_viewer::Broadcaster { name: "TEST#002".into(), uid: "uid-2".into() },
    };
    ladder::handle_viewer_event(&app.state, ladder_viewer::ViewerEvent::GameStarted { broadcast: bc, path }).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(matches!(app.state.live.get(0, set).unwrap().source(), Some(Source::Push(_))));
    assert_eq!(live_list(&app).await[0]["messages"], 3, "only the push's messages");
    // Once the first push lets go, its game number stays its own: the other player cannot feed
    // game 1 again; a later game while game 1 runs (fresh, not ended) is refused too.
    send_all(&mut a, &msgs[4..6]).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.close(None).await.unwrap();
    drop(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, _) = push(&app, Some("sub-2"), set, 1).await.err().expect("game 1 is the first source's");
    assert_eq!(s, 409);
    let (s, _) = push(&app, Some("sub-2"), set, 2).await.err().expect("game 1 still runs");
    assert_eq!(s, 409);
    // The first player's client comes back and finishes its game; then the next game is anyone's.
    let mut a = push(&app, Some("sub-1"), set, 1).await.expect("the first source resumes");
    let at = handshake(&mut a, 0).await;
    send_all(&mut a, &msgs[(at as usize + 1)..]).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.close(None).await.unwrap();
    drop(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut b = push(&app, Some("sub-2"), set, 2).await.expect("game 2 after game 1 ended");
    assert_eq!(handshake(&mut b, 0).await, 0);
    assert_eq!(live_list(&app).await[0]["game_no"], 2);
}

#[tokio::test]
async fn a_push_is_refused_while_the_viewer_follows_the_set() {
    let app = spawn().await;
    let set = paired(&app).await;
    // The viewer follows a broadcast's growing file (nothing written past the header yet).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game_20261211T120001.slp");
    std::fs::write(&path, b"{U\x03raw[$U#l\0\0\0\0").unwrap();
    let bc = ladder_viewer::Broadcast {
        id: "b1".into(),
        name: "TEST#002".into(),
        broadcaster: ladder_viewer::Broadcaster { name: "TEST#002".into(), uid: "uid-2".into() },
    };
    ladder::handle_viewer_event(&app.state, ladder_viewer::ViewerEvent::GameStarted { broadcast: bc, path }).await;
    for _ in 0..50 {
        if app.state.live.get(0, set).and_then(|l| l.source()).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(app.state.live.get(0, set).unwrap().source(), Some(Source::Viewer));
    let (s, body) = push(&app, Some("sub-1"), set, 1).await.err().expect("refused");
    assert_eq!(s, 409);
    assert!(body.contains("fed_elsewhere"));
}

#[tokio::test]
async fn oversized_messages_and_connection_storms_are_refused() {
    let app = spawn().await;
    let set = paired(&app).await;
    let mut ws = push(&app, Some("sub-1"), set, 1).await.unwrap();
    assert_eq!(handshake(&mut ws, 0).await, 0);
    let big = json!({"type": "game_event", "cursor": 0, "next_cursor": 1, "payload": "A".repeat(80 * 1024)}).to_string();
    let _ = ws.send(Message::Text(big.into())).await;
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "a message over 64 KiB ends the connection");
    assert_eq!(live_list(&app).await[0]["messages"], 0);
    // Connection attempts per set are capped (the first one above counted).
    let mut refused = None;
    for i in 0..autobracket_server::ladder::live_push::PUSH_CONNECTS_PER_MINUTE {
        if let Err((s, _)) = push(&app, Some("sub-1"), set, 1).await {
            refused = Some((i, s));
            break;
        }
    }
    assert_eq!(refused.map(|r| r.1), Some(429));
}
