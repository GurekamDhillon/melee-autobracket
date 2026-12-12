//! Live games from our game's headless Slippi viewer (`melee slippi-viewer --notify`): a fake
//! viewer writes each player's copy of a game into `out_dir/<broadcastId>/` in chunks and POSTs
//! the viewer's notices. The set is counted and rated, the relay carries the file's event bytes,
//! and the listener refuses paths outside `out_dir` and senders that are not loopback.

use std::path::{Path, PathBuf};
use std::time::Duration;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::config::{ViewerSection, ViewerSource};
use autobracket_server::ladder::notify::{router, NOTIFY_PATH};
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb};
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use base64::Engine;
use futures_util::StreamExt;
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;

/// Game `n` between TEST#001 (port 1) and TEST#002 (port 2), won by port 1.
fn game(n: u32) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-viewer", n)
        .seed(n);
    for f in -123..120 {
        b = b.frame(f, 1, 4, 0.0).frame(f, 2, 4, f.max(0) as f32);
    }
    b.frame(4000, 1, 2, 40.0).frame(4000, 2, 0, 90.0).end(2, None).build()
}

/// The file as the viewer has it while the game runs: raw length 0, the first `n` raw bytes.
fn in_progress(file: &[u8], raw: &[u8], n: usize) -> Vec<u8> {
    let mut out = file[..11].to_vec();
    out.extend([0, 0, 0, 0]);
    out.extend_from_slice(&raw[..n]);
    out
}

fn who(id: &str) -> Value {
    let (code, uid) = if id == "b1" { ("TEST#001", "uid-1") } else { ("TEST#002", "uid-2") };
    json!({"broadcastId": id, "name": code, "broadcaster": {"name": code, "uid": uid}})
}

fn notice(op: &str, id: &str, extra: Value) -> Value {
    let mut v = who(id);
    v["op"] = op.into();
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

/// What the viewer's `http_post` sends.
async fn post(url: &str, body: &Value) -> u16 {
    reqwest::Client::new()
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
        .status()
        .as_u16()
}

/// The app with the notify listener; its tests pair web players before any notice, so the
/// broadcast gate is off ([`spawn_gated`] turns it on).
async fn spawn(out_dir: &Path) -> (TestApp, String) {
    spawn_with(out_dir, false).await
}

async fn spawn_gated(out_dir: &Path) -> (TestApp, String) {
    spawn_with(out_dir, true).await
}

async fn spawn_with(out_dir: &Path, gate: bool) -> (TestApp, String) {
    let out = out_dir.to_path_buf();
    let app = TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: false,
            require_broadcast_to_pair: gate,
            site: "http://127.0.0.1:1".into(),
            viewer: Some(ViewerSection {
                source: ViewerSource::SlippiViewer,
                out_dir: Some(out),
                notify_listen: "127.0.0.1:0".into(),
                ..ViewerSection::default()
            }),
            ..LadderConfig::default()
        })
    })
    .await;
    let mut addr = None;
    for _ in 0..50 {
        addr = app.state.ladder.notify_addr.get().copied();
        if addr.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let url = format!("http://{}{NOTIFY_PATH}", addr.expect("notify listener bound"));
    (app, url)
}

/// The ready check: both clients are seen again, so a fresh pairing becomes an active set.
async fn activate(app: &TestApp) {
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
}

async fn paired(app: &TestApp) -> i64 {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let w = app.web(&TestWeb::player(sub));
        assert_eq!(w.post_json("/ladder/api/link", &json!({"code": code})).await.status(), 204);
        assert_eq!(w.request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap().status(), 204);
    }
    let _ = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    activate(app).await;
    let id = sqlx::query_scalar("SELECT id FROM ladder_sets ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    ladder::tick(&app.state, now_unix()).await.unwrap();
    id
}

async fn get_json(app: &TestApp, path: &str) -> Value {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap().json().await.unwrap()
}

fn file_of(out: &Path, id: &str, n: u32) -> PathBuf {
    let dir = out.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("Game_20261205T12000{n}.slp"))
}

#[tokio::test]
async fn viewer_games_are_counted_rated_and_relayed() {
    let out = tempfile::tempdir().unwrap();
    let (app, url) = spawn(out.path()).await;
    let set = paired(&app).await;
    for id in ["b1", "b2"] {
        let dir = out.path().join(id);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(post(&url, &notice("broadcast-start-event", id, json!({"dir": dir}))).await, 204);
    }
    assert!(app.state.ladder.is_broadcasting("TEST#001") && app.state.ladder.is_broadcasting("TEST#002"));

    for n in 1..=2u32 {
        let file = game(n);
        let raw = replay::raw_element(&file).unwrap().to_vec();
        let (p1, p2) = (file_of(out.path(), "b1", n), file_of(out.path(), "b2", n));
        // Both players' streams of the game start together, each in its own folder.
        std::fs::write(&p1, in_progress(&file, &raw, raw.len() / 4)).unwrap();
        std::fs::write(&p2, in_progress(&file, &raw, raw.len() / 4)).unwrap();
        assert_eq!(post(&url, &notice("new-file-event", "b1", json!({"filePath": p1}))).await, 204);
        assert_eq!(post(&url, &notice("new-file-event", "b2", json!({"filePath": p2}))).await, 204);

        // A viewer of the relay joins mid-game (game 1 only); the files keep growing in chunks.
        let mut ws = None;
        if n == 1 {
            let mut live = false;
            for _ in 0..50 {
                if reqwest::get(format!("{}/ladder/api/spectate/TEST-001", app.url)).await.unwrap().status() == 200 {
                    live = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(live, "the set is not live on the relay");
            let (s, _) = tokio_tungstenite::connect_async(format!("{}/v1/live/0/{set}", app.url.replacen("http", "ws", 1)))
                .await
                .unwrap();
            ws = Some(s);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        for k in 2..4 {
            std::fs::write(&p1, in_progress(&file, &raw, raw.len() * k / 4)).unwrap();
            std::fs::write(&p2, in_progress(&file, &raw, raw.len() * k / 4)).unwrap();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        std::fs::write(&p1, &file).unwrap();
        std::fs::write(&p2, &file).unwrap();
        assert_eq!(post(&url, &notice("game-end-event", "b1", json!({"filePath": p1}))).await, 204);
        assert_eq!(post(&url, &notice("game-end-event", "b2", json!({"filePath": p2}))).await, 204);

        if let Some(mut ws) = ws {
            let mut bytes = Vec::new();
            let mut kinds = Vec::new();
            loop {
                let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("in time").unwrap().unwrap();
                let Message::Text(t) = m else { continue };
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                let kind = v["type"].as_str().unwrap().to_owned();
                if kind == "game_event" {
                    bytes.extend(base64::engine::general_purpose::STANDARD.decode(v["payload"].as_str().unwrap()).unwrap());
                }
                kinds.push(kind.clone());
                if kind == "end_game" {
                    break;
                }
            }
            assert_eq!(kinds.first().map(String::as_str), Some("start_game"));
            assert_eq!(bytes, raw, "the relayed events are the file's raw element");
        }

        // Both copies are ingested: the game counts.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let s = get_json(&app, &format!("/ladder/api/sets/{set}")).await;
            let counted = s["games"].as_array().unwrap().iter().filter(|g| g["state"] == "counted").count();
            if counted == n as usize {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "game {n} not counted: {s}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    let s = get_json(&app, &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["wins"], json!([2, 0]));
    let seen: Vec<(i64, i64)> = sqlx::query_as("SELECT seen_a, seen_b FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    // Game 1 came in on both players' streams; game 2 ended the set on its first copy (the other
    // player was broadcasting), so the second copy found no active set.
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], (1, 1), "both players' streams delivered game 1");
    assert!(seen[1].0 + seen[1].1 >= 1, "{seen:?}");
    let (a, b): (i64, i64) = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
        .bind(set)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let pa = get_json(&app, &format!("/ladder/api/players/{a}")).await;
    let pb = get_json(&app, &format!("/ladder/api/players/{b}")).await;
    assert!(pa["rating"].as_f64().unwrap() > 1500.0, "{pa}");
    assert!(pb["rating"].as_f64().unwrap() < 1500.0, "{pb}");

    // A stopped broadcast leaves the list.
    assert_eq!(post(&url, &notice("broadcast-stop-event", "b2", json!({"reason": "gone"}))).await, 204);
    assert!(!app.state.ladder.is_broadcasting("TEST#002"));
}

#[tokio::test]
async fn a_path_outside_the_out_dir_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("spectate");
    std::fs::create_dir_all(out.join("b1")).unwrap();
    let (app, url) = spawn(&out).await;
    let _ = paired(&app).await;

    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let outside = elsewhere.join("Game_20261205T120000.slp");
    std::fs::write(&outside, game(1)).unwrap();
    let up = out.join("b1").join("..").join("..").join("elsewhere").join("Game_20261205T120000.slp");
    let not_slp = out.join("b1").join("notes.txt");
    std::fs::write(&not_slp, b"x").unwrap();
    for op in ["new-file-event", "game-end-event"] {
        for p in [outside.to_string_lossy().into_owned(), up.to_string_lossy().into_owned(),
                  "b1/Game_20261205T120000.slp".into(), not_slp.to_string_lossy().into_owned(), String::new()] {
            assert_eq!(post(&url, &notice(op, "b1", json!({"filePath": p}))).await, 403, "{op} {p}");
        }
    }
    #[cfg(unix)]
    {
        // A link inside the folder that leads out of it.
        let link = out.join("b1").join("Game_20261205T120009.slp");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(post(&url, &notice("game-end-event", "b1", json!({"filePath": link}))).await, 403);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(games, 0, "nothing outside out_dir was read");
    let live = get_json(&app, "/v1/live?event=0").await;
    assert_eq!(live, json!([]));
}

#[tokio::test]
async fn a_notify_from_a_non_loopback_sender_is_refused() {
    let out = tempfile::tempdir().unwrap();
    let (app, url) = spawn(out.path()).await;
    let routes = router(app.state.clone(), out.path()).unwrap();
    let body = notice("broadcast-start-event", "b1", json!({})).to_string();
    let send = |peer: &str, forwarded: bool, ctype: &str| {
        let mut req = Request::post(NOTIFY_PATH).header("content-type", ctype);
        if forwarded {
            req = req.header("x-forwarded-for", "203.0.113.9");
        }
        let mut req = req.body(Body::from(body.clone())).unwrap();
        req.extensions_mut().insert(ConnectInfo::<std::net::SocketAddr>(peer.parse().unwrap()));
        routes.clone().oneshot(req)
    };
    assert_eq!(send("192.0.2.7:5000", false, "application/json").await.unwrap().status(), 403);
    assert_eq!(send("[2001:db8::1]:5000", false, "application/json").await.unwrap().status(), 403);
    // A reverse proxy's loopback connection is not the viewer.
    assert_eq!(send("127.0.0.1:5000", true, "application/json").await.unwrap().status(), 403);
    assert_eq!(send("127.0.0.1:5000", false, "text/plain").await.unwrap().status(), 415);
    assert!(!app.state.ladder.is_broadcasting("TEST#001"));
    assert_eq!(send("127.0.0.1:5000", false, "application/json").await.unwrap().status(), 204);
    assert!(app.state.ladder.is_broadcasting("TEST#001"));

    // The public listener does not serve the route at all.
    let res = reqwest::Client::new()
        .post(format!("{}{NOTIFY_PATH}", app.url))
        .header("content-type", "application/json")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    // The notify listener is bound to loopback.
    assert!(url.starts_with("http://127.0.0.1:"));
}

#[test]
fn the_viewer_is_the_default_source_and_needs_an_out_dir() {
    let v: ViewerSection = toml::from_str("").unwrap();
    assert_eq!(v.source, ViewerSource::SlippiViewer);
    let cfg = |viewer: &str| -> anyhow::Result<()> {
        let l: LadderConfig = toml::from_str(&format!("members_only = false\n[viewer]\n{viewer}")).unwrap();
        l.validate()
    };
    assert!(cfg("").is_err(), "out_dir is required");
    assert!(cfg("out_dir = \"/var/lib/ladder/spectate\"").is_ok());
    assert!(cfg("out_dir = \"/x\"\nnotify_listen = \"0.0.0.0:8791\"").is_err());
    assert!(cfg("out_dir = \"/x\"\nnotify_listen = \"[::1]:8791\"").is_ok());
    assert!(cfg("source = \"launcher\"\nurl = \"ws://127.0.0.1:49809\"").is_ok());
    assert!(cfg("source = \"launcher\"\nurl = \"ws://10.0.0.2:49809\"").is_err());
}

/// No broadcast, no pairing: two players queued from the website wait until the viewer's
/// broadcast-start notices name them, then pair; a stop notice puts a queued player back to waiting.
#[tokio::test]
async fn broadcast_start_notices_make_web_players_pairable() {
    let dir = tempfile::tempdir().unwrap();
    let (app, url) = spawn_gated(dir.path()).await;
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let w = app.web(&TestWeb::player(sub));
        assert_eq!(w.post_json("/ladder/api/link", &json!({"code": code})).await.status(), 204);
        assert_eq!(w.request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap().status(), 204);
    }
    assert!(ladder::queue::pair(&app.state, now_unix()).await.unwrap().is_empty(), "nobody broadcasting");
    let st: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert!(st["broadcast_wait"].is_object(), "{st}");
    // One starts and stops: still nobody to pair with, and back to waiting.
    assert_eq!(post(&url, &notice("broadcast-start-event", "b1", json!({}))).await, 204);
    let st: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert!(st.get("broadcast_wait").is_none(), "{st}");
    assert_eq!(post(&url, &notice("broadcast-stop-event", "b1", json!({}))).await, 204);
    let st: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert!(st["broadcast_wait"].is_object(), "{st}");
    // Both start: the pairing is made (by the woken tick or this call).
    for id in ["b1", "b2"] {
        assert_eq!(post(&url, &notice("broadcast-start-event", id, json!({}))).await, 204);
    }
    let _ = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 1);
}
