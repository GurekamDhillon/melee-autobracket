//! No broadcast, no pairing (ladder/queue.rs, `require_broadcast_to_pair`): a player who joined
//! from the website's queue page (stock Slippi) waits in the queue until their broadcast is seen,
//! goes back to waiting when it stops, and is dropped after `broadcast_wait_secs` without one.
//! Players on our game client never wait.
//!
//! The background tick pairs with the real clock while these tests run, so every pairing here
//! is between two players 600 points apart who joined "in the future": the tick's window (100)
//! never covers them, while `pair` called a few seconds later with a wide `window_per_sec` does.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use ladder_viewer::{Broadcast, Broadcaster};
use serde_json::{json, Value};

fn ladder_cfg() -> LadderConfig {
    LadderConfig {
        members_only: false,
        window_base: 100.0,
        window_per_sec: 100.0,
        window_max: 700.0,
        ..LadderConfig::default()
    }
}

fn app_cfg(cfg: &mut autobracket_server::config::Config) {
    cfg.ladder = Some(ladder_cfg());
}

fn bc(id: &str, code: &str) -> Broadcast {
    Broadcast {
        id: id.into(),
        name: code.into(),
        broadcaster: Broadcaster { name: code.into(), uid: format!("uid-{id}") },
    }
}

fn bearer(app: &TestApp, sub: &str) -> String {
    let now = now_unix();
    let jwt = app.sign_id_token(
        "t1",
        &json!({"iss": TEST_ISSUER, "aud": [TEST_NATIVE_CLIENT_ID], "sub": sub, "iat": now, "exp": now + 3600}),
    );
    format!("Bearer {jwt}")
}

/// Links both players (web sessions) and returns their account ids, rated 1500 and 2100.
async fn two_players(app: &TestApp) -> (i64, i64) {
    let mut ids = Vec::new();
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = app.web(&TestWeb::player(sub)).post_json("/ladder/api/link", &json!({"code": code})).await;
        assert_eq!(r.status(), 204);
        let me: Value = app.web(&TestWeb::player(sub)).get("/ladder/api/me").await.json().await.unwrap();
        ids.push(me["account_id"].as_i64().unwrap());
    }
    let now = now_unix();
    let mut conn = app.state.db.acquire().await.unwrap();
    let season = ladder::current_season(&mut conn, now).await.unwrap();
    for (acc, r) in [(ids[0], 1500.0), (ids[1], 2100.0)] {
        sqlx::query("INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, rated_at) VALUES (?, ?, ?, 60, 0.06, ?)")
            .bind(acc)
            .bind(season)
            .bind(r)
            .bind(now)
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    (ids[0], ids[1])
}

/// Queues `acc` directly, joined at `joined` and alive for an hour: from the website (`web`)
/// or from our game client.
async fn queue_row(app: &TestApp, acc: i64, joined: i64, web: bool) {
    let until = now_unix() + 3600;
    sqlx::query(
        "INSERT INTO ladder_queue (account_id, joined_at, client_until, page_until, web, wait_since)
         VALUES (?1, ?2, CASE WHEN ?4 THEN 0 ELSE ?3 END, CASE WHEN ?4 THEN ?3 ELSE 0 END, ?4,
                 CASE WHEN ?4 THEN ?2 END)",
    )
    .bind(acc)
    .bind(joined)
    .bind(until)
    .bind(web)
    .execute(&app.state.db)
    .await
    .unwrap();
}

/// The queue status the web queue page reads (`GET /ladder/api/queue`).
async fn page_status(app: &TestApp, sub: &str) -> Value {
    app.web(&TestWeb::player(sub)).get("/ladder/api/queue").await.json().await.unwrap()
}

async fn sets(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM ladder_sets").fetch_one(&app.state.db).await.unwrap()
}

async fn queued_rows(app: &TestApp) -> Vec<i64> {
    sqlx::query_scalar("SELECT account_id FROM ladder_queue ORDER BY account_id")
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn joining_from_the_page_without_a_broadcast_waits() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (_a, b) = two_players(&app).await;
    let now = now_unix();
    let r = app.web(&TestWeb::player("sub-2")).request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap();
    assert_eq!(r.status(), 204);
    let (web, since): (bool, Option<i64>) = sqlx::query_as("SELECT web <> 0, wait_since FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(web, "a page join is a web entry");
    assert!(since.is_some_and(|t| (now..=now + 5).contains(&t)), "{since:?}");
    let st = page_status(&app, "sub-2").await;
    assert_eq!(st["state"], "queued", "{st}");
    let until = st["broadcast_wait"]["until"].as_i64().expect("waiting for the broadcast");
    assert!((now + 600..=now + 605).contains(&until), "{until}");
}

#[tokio::test]
async fn a_waiting_player_is_not_paired() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, false).await;
    queue_row(&app, b, now + 50, true).await;
    // At now + 58 the window (100 + 100 * 8) covers the 600 gap, but b is not broadcasting.
    assert!(ladder::queue::pair(&app.state, now + 58).await.unwrap().is_empty());
    assert_eq!(sets(&app).await, 0);
    assert_eq!(queued_rows(&app).await, vec![a.min(b), a.max(b)], "both still queued");
}

#[tokio::test]
async fn a_broadcast_start_makes_a_waiting_player_pairable() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, false).await;
    queue_row(&app, b, now + 50, true).await;
    assert!(page_status(&app, "sub-2").await["broadcast_wait"].is_object());
    // The viewer's broadcast-start notice (or the Launcher's list) names b's code.
    app.state.ladder.set_broadcasts(vec![bc("b2", "TEST#002")]);
    let st = page_status(&app, "sub-2").await;
    assert_eq!(st["state"], "queued", "{st}");
    assert!(st.get("broadcast_wait").is_none(), "no longer waiting: {st}");
    let made = ladder::queue::pair(&app.state, now + 58).await.unwrap();
    assert_eq!(made.len(), 1);
    let (web_a, web_b): (bool, bool) = sqlx::query_as("SELECT web_a <> 0, web_b <> 0 FROM ladder_sets WHERE id = ?")
        .bind(made[0])
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    // a is the older entry's side or b's, whichever pair() took first: one web side, b's.
    assert!(web_a != web_b, "the set keeps each side's flag");
}

#[tokio::test]
async fn a_broadcast_stop_sends_a_queued_player_back_to_waiting() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, false).await;
    queue_row(&app, b, now + 50, true).await;
    app.state.ladder.set_broadcasts(vec![bc("b2", "TEST#002")]);
    ladder::queue::broadcast_waits(&app.state, now).await.unwrap();
    let since: Option<i64> = sqlx::query_scalar("SELECT wait_since FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(since, None, "broadcasting: no wait");
    // The broadcast stops before a pairing.
    app.state.ladder.set_broadcasts(vec![]);
    let st = page_status(&app, "sub-2").await;
    assert!(st["broadcast_wait"].is_object(), "waiting again: {st}");
    assert!(ladder::queue::pair(&app.state, now + 58).await.unwrap().is_empty());
    // The wait starts again from the stop, for the full broadcast_wait_secs.
    ladder::queue::broadcast_waits(&app.state, now + 100).await.unwrap();
    let since: Option<i64> = sqlx::query_scalar("SELECT wait_since FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    // The background tick may have started it first, with the real clock.
    assert!(since.is_some_and(|t| t >= now), "{since:?}");
}

#[tokio::test]
async fn a_player_waiting_too_long_is_dropped_without_penalty() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now, true).await;
    queue_row(&app, b, now, true).await;
    // a broadcasts, b does not: at the cap only b is dropped.
    app.state.ladder.set_broadcasts(vec![bc("b1", "TEST#001")]);
    assert_eq!(ladder::queue::broadcast_waits(&app.state, now + 599).await.unwrap(), 0, "not yet");
    assert_eq!(ladder::queue::broadcast_waits(&app.state, now + 600).await.unwrap(), 1);
    assert_eq!(queued_rows(&app).await, vec![a], "b dropped, a kept");
    let cooldowns: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_cooldowns").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(cooldowns, 0, "no penalty");
    let posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(posts, 0, "no post");
    // b may join again at once.
    let r = app.web(&TestWeb::player("sub-2")).request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap();
    assert_eq!(r.status(), 204);
}

#[tokio::test]
async fn our_client_players_never_wait() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (_a, b) = two_players(&app).await;
    let now = now_unix();
    // a joins from the game client: never a web entry.
    let r = reqwest::Client::new()
        .post(format!("{}/ladder/api/queue", app.url))
        .header("authorization", bearer(&app, "sub-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    let st: Value = reqwest::Client::new()
        .get(format!("{}/ladder/api/queue", app.url))
        .header("authorization", bearer(&app, "sub-1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["state"], "queued", "{st}");
    assert!(st.get("broadcast_wait").is_none(), "{st}");
    // b joined from the page, then their game client polls: it is an our-client entry now.
    queue_row(&app, b, now + 50, true).await;
    ladder::queue::touch(&app.state, b, now_unix(), true).await.unwrap();
    let (web, since): (bool, Option<i64>) = sqlx::query_as("SELECT web <> 0, wait_since FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(!web && since.is_none());
    // Nobody broadcasts, and they still pair (both kept alive past now + 58).
    sqlx::query("UPDATE ladder_queue SET joined_at = ?, client_until = ?")
        .bind(now + 50)
        .bind(now + 3600)
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(ladder::queue::pair(&app.state, now + 58).await.unwrap().len(), 1);
    // And the cap never drops an our-client entry.
    assert_eq!(ladder::queue::broadcast_waits(&app.state, now + 10_000).await.unwrap(), 0);
}

#[tokio::test]
async fn a_page_join_while_the_client_is_alive_does_not_wait() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, _b) = two_players(&app).await;
    queue_row(&app, a, now_unix(), false).await;
    let r = app.web(&TestWeb::player("sub-1")).request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap();
    assert_eq!(r.status(), 204);
    let web: bool = sqlx::query_scalar("SELECT web <> 0 FROM ladder_queue WHERE account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(!web);
    assert!(page_status(&app, "sub-1").await.get("broadcast_wait").is_none());
}

#[tokio::test]
async fn the_gate_off_pairs_without_a_broadcast() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { require_broadcast_to_pair: false, ..ladder_cfg() });
    })
    .await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, true).await;
    queue_row(&app, b, now + 50, true).await;
    assert!(page_status(&app, "sub-2").await.get("broadcast_wait").is_none());
    assert_eq!(ladder::queue::pair(&app.state, now + 58).await.unwrap().len(), 1);
    assert_eq!(ladder::queue::broadcast_waits(&app.state, now + 10_000).await.unwrap(), 0);
}

#[tokio::test]
async fn a_dropped_pairing_requeues_a_web_player_as_waiting() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, false).await;
    queue_row(&app, b, now + 50, true).await;
    app.state.ladder.set_broadcasts(vec![bc("b2", "TEST#002")]);
    let made = ladder::queue::pair(&app.state, now + 58).await.unwrap();
    assert_eq!(made.len(), 1);
    // a leaves during the ready check; b goes back in the queue, still a web entry.
    ladder::queue::leave(&app.state, a, now_unix()).await.unwrap();
    let web: bool = sqlx::query_scalar("SELECT web <> 0 FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(web);
    app.state.ladder.set_broadcasts(vec![]);
    assert!(page_status(&app, "sub-2").await["broadcast_wait"].is_object());
}
