//! The ready check (ladder/queue.rs): a pairing is `pending` until both players' clients are seen
//! again (`GET queue` / `GET me`), at most `ready_secs`; then it is dropped and both are re-queued.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use reqwest::Method;
use serde_json::{json, Value};

fn bearer(app: &TestApp, sub: &str) -> String {
    let now = now_unix();
    let jwt = app.sign_id_token(
        "t1",
        &json!({"iss": TEST_ISSUER, "aud": [TEST_NATIVE_CLIENT_ID], "sub": sub, "iat": now, "exp": now + 3600}),
    );
    format!("Bearer {jwt}")
}

async fn call(app: &TestApp, sub: &str, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let mut r = reqwest::Client::new()
        .request(method, format!("{}{path}", app.url))
        .header("authorization", bearer(app, sub));
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

async fn status(app: &TestApp, sub: &str) -> Value {
    call(app, sub, Method::GET, "/ladder/api/queue", None).await.json().await.unwrap()
}

async fn busy_status(app: &TestApp, sub: &str) -> Value {
    call(app, sub, Method::GET, "/ladder/api/queue?busy=1", None).await.json().await.unwrap()
}

/// Both linked and queued, paired directly (not by the background tick): returns the set id and
/// the two account ids. The set is pending, neither side seen.
async fn pending_pair(app: &TestApp) -> (i64, i64, i64) {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204);
        assert_eq!(call(app, sub, Method::POST, "/ladder/api/queue", None).await.status(), 204);
    }
    // Pin the queue times so a re-queue is checkable, then pair (the background tick may have).
    sqlx::query("UPDATE ladder_queue SET joined_at = account_id * 10 + 1000")
        .execute(&app.state.db)
        .await
        .unwrap();
    let _ = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let (id, a, b): (i64, i64, i64) =
        sqlx::query_as("SELECT id, a, b FROM ladder_sets ORDER BY id DESC LIMIT 1").fetch_one(&app.state.db).await.unwrap();
    (id, a, b)
}

fn app_cfg(cfg: &mut autobracket_server::config::Config) {
    cfg.ladder = Some(LadderConfig { members_only: false, ready_secs: 60, ..LadderConfig::default() });
}

async fn set_row(app: &TestApp, id: i64) -> Option<(String, i64, i64, Option<i64>, i64)> {
    sqlx::query_as("SELECT state, seen_a, seen_b, ready_by, created_at FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_pairing_is_pending_until_both_clients_are_seen() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, a, _b) = pending_pair(&app).await;
    let (state, sa, sb, ready_by, _) = set_row(&app, id).await.unwrap();
    assert_eq!((state.as_str(), sa, sb), ("pending", 0, 0));
    let ready_by = ready_by.unwrap();
    assert!((ready_by - now_unix() - 60).abs() <= 5, "ready_by = now + ready_secs");

    // The first player's poll: waiting, with the deadline and who has been seen.
    let (first, second) = if a == sub_account(&app, "sub-1").await { ("sub-1", "sub-2") } else { ("sub-2", "sub-1") };
    let st = status(&app, first).await;
    assert_eq!(st["state"], "waiting", "{st}");
    assert_eq!((st["until"].as_i64(), st["set_id"].as_i64()), (Some(ready_by), Some(id)));
    assert_eq!(st["seen"], json!([true, false]));
    assert!(st["opponent_code"].as_str().unwrap().starts_with("TEST#"));
    assert_eq!(set_row(&app, id).await.unwrap().0, "pending");

    // The opponent sees waiting too, at once matched when their own poll completes the pair.
    let st2 = status(&app, second).await;
    assert_eq!(st2["state"], "matched", "{st2}");
    let (state, _, _, ready_by, created) = set_row(&app, id).await.unwrap();
    assert_eq!((state.as_str(), ready_by), ("active", None));
    assert!(created >= now_unix() - 5, "the no-show clock starts at activation");
    assert_eq!(status(&app, first).await["state"], "matched");
}

#[tokio::test]
async fn a_busy_poll_is_not_presence() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, _, _) = pending_pair(&app).await;
    let st = busy_status(&app, "sub-1").await;
    assert_eq!(st["state"], "waiting", "{st}");
    assert_eq!(st["seen"], json!([false, false]));
    // The opponent polls normally: waiting for the busy client.
    let st = status(&app, "sub-2").await;
    assert_eq!(st["state"], "waiting", "{st}");
    assert_eq!(st["seen"], json!([true, false]));
    assert_eq!(set_row(&app, id).await.unwrap().0, "pending");
    // `GET me` is presence as well, and honours busy.
    let me: Value = call(&app, "sub-1", Method::GET, "/ladder/api/me?busy=1", None).await.json().await.unwrap();
    assert_eq!(me["queue"]["state"], "waiting", "{me}");
    assert_eq!(set_row(&app, id).await.unwrap().0, "pending");
    call(&app, "sub-1", Method::GET, "/ladder/api/me", None).await;
    assert_eq!(set_row(&app, id).await.unwrap().0, "active");
}

/// The game client's presence as a POST (security audit L9): a bearer needs no CSRF header,
/// honours busy, and answers the queue status.
#[tokio::test]
async fn presence_is_a_post_for_the_game_client() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, _, _) = pending_pair(&app).await;
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/presence?busy=1", None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.json::<Value>().await.unwrap()["seen"], json!([false, false]));
    for sub in ["sub-1", "sub-2"] {
        let st: Value = call(&app, sub, Method::POST, "/ladder/api/presence", None).await.json().await.unwrap();
        assert!(st["state"] == "waiting" || st["state"] == "matched", "{st}");
    }
    assert_eq!(set_row(&app, id).await.unwrap().0, "active");
}

#[tokio::test]
async fn an_expired_pairing_requeues_both_and_the_unseen_one_is_away() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, a, b) = pending_pair(&app).await;
    let _ = (a, b);
    let (seen, unseen) = ("sub-1", "sub-2");
    let seen_acc = sub_account(&app, seen).await;
    let unseen_acc = sub_account(&app, unseen).await;
    let before: Vec<i64> = vec![1000 + seen_acc * 10, 1000 + unseen_acc * 10];
    assert_eq!(status(&app, seen).await["state"], "waiting");

    let ready_by = set_row(&app, id).await.unwrap().3.unwrap();
    // Not yet due.
    ladder::queue::tick(&app.state, ready_by - 1).await.unwrap();
    assert_eq!(set_row(&app, id).await.unwrap().0, "pending");
    ladder::queue::tick(&app.state, ready_by).await.unwrap();
    assert!(set_row(&app, id).await.is_none(), "the pairing is deleted");

    let rows: Vec<(i64, i64, i64)> = sqlx::query_as("SELECT account_id, joined_at, away FROM ladder_queue ORDER BY account_id")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    let row = |acc| rows.iter().find(|r| r.0 == acc).copied().unwrap();
    assert_eq!((row(seen_acc).1, row(seen_acc).2), (before[0], 0), "original time, not away");
    assert_eq!((row(unseen_acc).1, row(unseen_acc).2), (before[1], 1), "original time, away");
    // No cooldown, no strike, no post, no set left.
    let cd: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_cooldowns").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(cd, 0);
    let sets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(sets, 0);

    // The away player is not paired again until they poll; then they are.
    assert!(ladder::queue::pair(&app.state, ready_by + 1).await.unwrap().is_empty());
    assert_eq!(status(&app, unseen).await["state"], "queued");
    // (The background tick may pair them first: either way exactly one new pairing exists.)
    // At the real clock: the poll just now keeps the entry alive `queue_client_alive_secs` from
    // now, not from the ticks' made-up `ready_by` above.
    let _ = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let sets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(sets, 1);
}

#[tokio::test]
async fn leaving_a_pending_pairing_requeues_the_other_player() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, _, _) = pending_pair(&app).await;
    assert_eq!(status(&app, "sub-2").await["state"], "waiting");
    assert_eq!(call(&app, "sub-1", Method::DELETE, "/ladder/api/queue", None).await.status(), 204);
    assert!(set_row(&app, id).await.is_none());
    assert_eq!(status(&app, "sub-1").await["state"], "idle");
    let acc2 = sub_account(&app, "sub-2").await;
    let (joined, away): (i64, i64) = sqlx::query_as("SELECT joined_at, away FROM ladder_queue WHERE account_id = ?")
        .bind(acc2)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!((joined, away), (1000 + acc2 * 10, 0), "the seen player is queued again, not away");
}

#[tokio::test]
async fn joining_is_refused_while_a_pairing_is_pending() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let (id, _, _) = pending_pair(&app).await;
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/queue", None).await;
    assert_eq!(r.status(), 409);
    let j: Value = r.json().await.unwrap();
    assert_eq!((&j["code"], &j["set_id"]), (&json!("in_set"), &json!(id)), "{j}");
    // A pending set is no played set: not on the set page.
    assert_eq!(reqwest::get(format!("{}/ladder/api/sets/{id}", app.url)).await.unwrap().status(), 404);
}

#[test]
fn the_waiting_status_has_this_json_shape() {
    let v = serde_json::to_value(ladder::queue::Status::Waiting {
        set_id: 7,
        opponent: "Fox".into(),
        opponent_code: "FOX#1".into(),
        until: 1234,
        seen: [true, false],
    })
    .unwrap();
    assert_eq!(
        v,
        json!({"state": "waiting", "set_id": 7, "opponent": "Fox", "opponent_code": "FOX#1", "until": 1234, "seen": [true, false]})
    );
}

async fn sub_account(app: &TestApp, sub: &str) -> i64 {
    // The account behind a test subject: the link table is keyed by account; find by code.
    let code = if sub == "sub-1" { "TEST#001" } else { "TEST#002" };
    sqlx::query_scalar("SELECT account_id FROM ladder_links WHERE code = ?")
        .bind(code)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}
