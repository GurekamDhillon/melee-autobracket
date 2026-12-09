//! Queue liveness (ladder/queue.rs): a queue entry lives only while its player is seen (the game
//! client's poll, the web queue page's heartbeat). A stale entry is never paired, is not in the
//! "players queued" count, and is dropped.
//!
//! The background tick pairs with the real clock while these tests run, so every pairing here
//! is between two players 600 points apart who joined "in the future": the tick's window (100)
//! never covers them, while `pair` called a few seconds later with a wide `window_per_sec` does.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use serde_json::{json, Value};

fn app_cfg(cfg: &mut autobracket_server::config::Config) {
    cfg.ladder = Some(LadderConfig {
        members_only: false,
        window_base: 100.0,
        window_per_sec: 100.0,
        window_max: 700.0,
        ..LadderConfig::default()
    });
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

/// Queues `acc` directly: joined at `joined`, its client last seen so that it lives until
/// `client_until`.
async fn queue_row(app: &TestApp, acc: i64, joined: i64, client_until: i64) {
    sqlx::query("INSERT INTO ladder_queue (account_id, joined_at, client_until) VALUES (?, ?, ?)")
        .bind(acc)
        .bind(joined)
        .bind(client_until)
        .execute(&app.state.db)
        .await
        .unwrap();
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
async fn a_stale_entry_is_not_paired() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, now + 1000).await;
    // b's client was last seen long enough ago that at now + 70 it is stale.
    queue_row(&app, b, now + 50, now + 60).await;
    assert!(ladder::queue::pair(&app.state, now + 70).await.unwrap().is_empty(), "b is stale at now + 70");
    assert_eq!(sets(&app).await, 0);
}

#[tokio::test]
async fn a_fresh_entry_still_pairs() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, now + 1000).await;
    queue_row(&app, b, now + 50, now + 60).await;
    // At now + 58 both are alive and the window (100 + 100 * 8) covers the 600 gap.
    let made = ladder::queue::pair(&app.state, now + 58).await.unwrap();
    assert_eq!(made.len(), 1);
    let (sa, sb): (i64, i64) = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
        .bind(made[0])
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!([sa.min(sb), sa.max(sb)], [a.min(b), a.max(b)]);
    assert!(queued_rows(&app).await.is_empty(), "both left the queue");
}

#[tokio::test]
async fn a_stale_entry_is_removed_from_the_count_and_dropped() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now, now + 1000).await;
    queue_row(&app, b, now, now - 1).await;
    // The public count leaves b out at once, before the tick drops it.
    let board: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/leaderboard").await.json().await.unwrap();
    assert_eq!(board["queued"], 1, "{board}");
    ladder::queue::drop_stale(&app.state, now_unix()).await.unwrap();
    assert_eq!(queued_rows(&app).await, vec![a], "b dropped, a kept");
    // A dropped player's status is idle again (their client or page shows it).
    let st: Value = app.web(&TestWeb::player("sub-2")).post_json("/ladder/api/presence", &json!({})).await.json().await.unwrap();
    assert_eq!(st["state"], "idle", "{st}");
}

#[tokio::test]
async fn a_heartbeat_keeps_an_entry_alive() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, b) = two_players(&app).await;
    let now = now_unix();
    // Both last seen just now: without another sighting both are stale by now + 70.
    queue_row(&app, a, now + 50, now + 20).await;
    queue_row(&app, b, now + 50, now + 20).await;
    // b's web queue page sends its heartbeat (page_until = now + queue_page_alive_secs).
    let r = app.web(&TestWeb::player("sub-2")).post_json("/ladder/api/presence", &json!({})).await;
    assert_eq!(r.status(), 200);
    // a's game client polls while in another online game (busy: the longer grace).
    let r = reqwest::Client::new()
        .get(format!("{}/ladder/api/queue?busy=1", app.url))
        .header("authorization", bearer(&app, "sub-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let (cu, pu): (i64, i64) = sqlx::query_as("SELECT client_until, page_until FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(cu, now + 20, "the page's heartbeat sets the page's column only");
    assert!(pu >= now + 170, "page_until = now + 180: {pu}");
    let cu: i64 = sqlx::query_scalar("SELECT client_until FROM ladder_queue WHERE account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(cu >= now + 590, "a busy poll keeps the entry for one fight: {cu}");
    let made = ladder::queue::pair(&app.state, now + 70).await.unwrap();
    assert_eq!(made.len(), 1, "both kept alive by their heartbeats");
}

#[tokio::test]
async fn a_client_poll_keeps_an_entry_alive_for_about_three_polls() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (a, _b) = two_players(&app).await;
    let now = now_unix();
    queue_row(&app, a, now + 50, now + 1).await;
    let r = reqwest::Client::new()
        .post(format!("{}/ladder/api/presence", app.url))
        .header("authorization", bearer(&app, "sub-1"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cu: i64 = sqlx::query_scalar("SELECT client_until FROM ladder_queue WHERE account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!((now + 10..=now + 15).contains(&cu), "client_until = now + 10: {cu}");
}

#[tokio::test]
async fn joining_from_the_page_keeps_the_entry_for_the_page_grace() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (_a, b) = two_players(&app).await;
    let now = now_unix();
    let r = app.web(&TestWeb::player("sub-2")).request(reqwest::Method::POST, "/ladder/api/queue", &[]).send().await.unwrap();
    assert_eq!(r.status(), 204);
    let (cu, pu): (i64, i64) = sqlx::query_as("SELECT client_until, page_until FROM ladder_queue WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(cu, 0);
    assert!(pu >= now + 175, "{pu}");
}
