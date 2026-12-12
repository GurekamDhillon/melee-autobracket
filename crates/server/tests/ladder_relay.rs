//! Ladder sets on the live relay: a game the Launcher is writing for a watched broadcast is
//! fed into the relay as event 0, the game's `spectate?code=` lookup finds the set, and a
//! viewer gets the same event bytes as the finished file.

use std::time::Duration;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb};
use base64::Engine;
use futures_util::StreamExt;
use ladder_viewer::{Broadcast, Broadcaster, ViewerEvent};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

fn game() -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("m1", 1);
    for f in -123..60 {
        b = b.frame(f, 1, 4, 0.0).frame(f, 2, 4, f.max(0) as f32);
    }
    b.end(2, None).build()
}

fn bc(id: &str, code: &str, uid: &str) -> Broadcast {
    Broadcast { id: id.into(), name: code.into(), broadcaster: Broadcaster { name: code.into(), uid: uid.into() } }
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
    // These tests are about what happens after pairing, not the broadcast gate
    // (ladder_broadcast_gate.rs): the page joins pair as if no broadcast were needed.
    sqlx::query("UPDATE ladder_queue SET web = 0").execute(&app.state.db).await.unwrap();
    let _ = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    activate(app).await;
    let id = sqlx::query_scalar("SELECT id FROM ladder_sets ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    ladder::tick(&app.state, now_unix()).await.unwrap();
    id
}

async fn status(app: &TestApp, path: &str) -> u16 {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap().status().as_u16()
}

/// The file as the Launcher has it while the game runs: raw length 0, the first `n` raw bytes.
fn in_progress(file: &[u8], raw: &[u8], n: usize) -> Vec<u8> {
    let mut out = file[..11].to_vec();
    out.extend([0, 0, 0, 0]);
    out.extend_from_slice(&raw[..n]);
    out
}

#[tokio::test]
async fn a_watched_ladder_game_is_relayed_and_found_by_code() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, site: "http://127.0.0.1:1".into(), ..LadderConfig::default() })
    })
    .await;
    let set = paired(&app).await;
    // Paired but nothing streamed yet: not live.
    assert_eq!(status(&app, "/ladder/api/spectate/TEST-001").await, 404);

    let file = game();
    let raw = replay::raw_element(&file).unwrap().to_vec();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game_20261205T120000.slp");
    std::fs::write(&path, in_progress(&file, &raw, raw.len() / 3)).unwrap();
    ladder::handle_viewer_event(
        &app.state,
        ViewerEvent::GameStarted { broadcast: bc("b1", "TEST#002", "uid-2"), path: path.clone() },
    )
    .await;

    // Either player's code finds the set, in link form or with '#'.
    let mut found = Value::Null;
    for _ in 0..50 {
        let res = reqwest::get(format!("{}/ladder/api/spectate/test-001", app.url)).await.unwrap();
        if res.status() == 200 {
            found = res.json().await.unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(found, json!({"event_id": 0, "set_id": set, "watch_url": format!("ws://127.0.0.1:1/v1/live/0/{set}")}));
    assert_eq!(status(&app, "/ladder/api/spectate/TEST%23002").await, 200);
    assert_eq!(status(&app, "/ladder/api/spectate/NOPE-9").await, 404);
    assert_eq!(status(&app, "/ladder/api/spectate/not a code").await, 404);
    // Bracket listings stay bracket-only; the ladder's are asked for by event.
    let all: Value = reqwest::get(format!("{}/v1/live", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(all, json!([]));
    let ladder_live: Value = reqwest::get(format!("{}/v1/live?event=0", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(ladder_live[0]["set_id"], set);

    // A viewer joins mid-game, then the rest of the game is written.
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}/v1/live/0/{set}", app.url.replacen("http", "ws", 1)))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(&path, in_progress(&file, &raw, raw.len() * 2 / 3)).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::write(&path, &file).unwrap(); // finished: length set, metadata after the raw

    let mut kinds = Vec::new();
    let mut bytes = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.expect("in time").unwrap().unwrap();
        let Message::Text(t) = m else { continue };
        let v: Value = serde_json::from_str(t.as_str()).unwrap();
        assert_eq!(v["game_no"], 1);
        let kind = v["type"].as_str().unwrap().to_owned();
        if kind == "game_event" {
            let p = base64::engine::general_purpose::STANDARD.decode(v["payload"].as_str().unwrap()).unwrap();
            assert!(p.len() <= 16 * 1024);
            bytes.extend(p);
        }
        kinds.push(kind.clone());
        if kind == "end_game" {
            break;
        }
    }
    assert_eq!(kinds.first().map(String::as_str), Some("start_game"));
    assert_eq!(bytes, raw, "the relayed events are the file's raw element");

    // Once the set is no longer active the tick forgets its stream and the lookup is 404.
    sqlx::query("UPDATE ladder_sets SET state = 'void' WHERE id = ?").bind(set).execute(&app.state.db).await.unwrap();
    ladder::tick(&app.state, now_unix()).await.unwrap();
    assert_eq!(status(&app, "/ladder/api/spectate/TEST-001").await, 404);
    let ladder_live: Value = reqwest::get(format!("{}/v1/live?event=0", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(ladder_live, json!([]));
}

#[tokio::test]
async fn a_broadcast_outside_any_active_set_is_not_relayed() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() })
    })
    .await;
    let _ = paired(&app).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Game_20261205T120001.slp");
    std::fs::write(&path, game()).unwrap();
    ladder::handle_viewer_event(
        &app.state,
        ViewerEvent::GameStarted { broadcast: bc("b9", "OTHR#9", "uid-9"), path },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ladder_live: Value = reqwest::get(format!("{}/v1/live?event=0", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(ladder_live, json!([]));
}

#[tokio::test]
async fn the_lookup_is_404_when_the_ladder_is_off() {
    let app = TestApp::spawn(|_| {}).await;
    assert_eq!(status(&app, "/ladder/api/spectate/TEST-001").await, 404);
}
