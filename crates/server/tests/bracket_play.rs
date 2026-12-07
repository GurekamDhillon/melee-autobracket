//! Bracket sets played from the game (ladder/bracket.rs): the queue status shows a ready bracket
//! set, the ladder queue refuses (and drops) its players, signed uploads count toward it and
//! advance the bracket, an illegal game and a dispute go to the bracket's review queue, and an
//! event Slippi Direct cannot play says so.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::upload::message;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use bracket::Format;
use ed25519_dalek::{Signer, SigningKey};
use proto::Resolve;
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const BF: u16 = 31;

/// Game `n` between TEST#001 (port 1, uid-1) and TEST#002 (port 2, uid-2) on `stage`, won by the
/// player on port `winner`.
fn game_on(n: u32, winner: u8, stage: u16) -> Vec<u8> {
    let (s1, s2) = if winner == 1 { (2, 0) } else { (0, 3) };
    SlpBuilder::new()
        .stage(stage)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-7", n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, s1, 40.0)
        .frame(4000, 2, s2, 90.0)
        .end(2, None)
        .build()
}

fn game(n: u32, winner: u8) -> Vec<u8> {
    game_on(n, winner, BF)
}

fn ladder_cfg() -> LadderConfig {
    LadderConfig {
        members_only: false,
        verify_sample_pct: 0,
        ..LadderConfig::default()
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

async fn link(app: &TestApp, sub: &str, code: &str) {
    let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
    assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
}

/// The account of `sub` owns the bracket player `tag`.
async fn own(app: &TestApp, sub: &str, tag: &str) -> i64 {
    // The first bearer call made the account.
    let _ = status(app, sub).await;
    let acc: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = ?")
        .bind(sub)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    sqlx::query("UPDATE players SET account_id = ? WHERE tag = ?")
        .bind(acc)
        .bind(tag)
        .execute(&app.state.db)
        .await
        .unwrap();
    acc
}

async fn sync(app: &TestApp) {
    let mut tx = app.state.db.begin().await.unwrap();
    ladder::bracket::sync(&mut tx, now_unix()).await.unwrap();
    tx.commit().await.unwrap();
}

async fn settle(app: &TestApp, set: i64, now: i64) {
    let cfg = app.state.cfg.ladder.clone().unwrap();
    let mut tx = app.state.db.begin().await.unwrap();
    ladder::ingest::settle(&mut tx, &cfg, set, now).await.unwrap();
    tx.commit().await.unwrap();
}

async fn prove(app: &TestApp, code: &str, uid: &str) {
    sqlx::query("UPDATE ladder_links SET slippi_uid = ?, verified_at = 1 WHERE code = ?")
        .bind(uid)
        .bind(code)
        .execute(&app.state.db)
        .await
        .unwrap();
}

/// A two-player event, One (sub-1, TEST#001, seed 0) against Two (sub-2, TEST#002), not started.
/// Returns the event id.
async fn entered(app: &TestApp) -> i64 {
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("warn").try_init();
    let one = app.player("One").await;
    let two = app.player("Two").await;
    let event = app.create_event(Format::SingleElim).await;
    one.sign_up(event).await;
    two.sign_up(event).await;
    own(app, "sub-1", "One").await;
    own(app, "sub-2", "Two").await;
    event
}

async fn start(app: &TestApp, event: i64) {
    let r = app.as_to().post_json(&format!("/v1/admin/events/{event}/start"), &json!({})).await;
    assert_eq!(r.status(), 200);
}

/// The ladder set row that stands for bracket set 0 of `event`.
async fn row(app: &TestApp, event: i64) -> (i64, String) {
    sqlx::query_as("SELECT id, state FROM ladder_sets WHERE event_id = ? AND bracket_set = 0")
        .bind(event)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

async fn bracket_set(app: &TestApp, event: i64) -> (String, i64, i64) {
    sqlx::query_as("SELECT state, wins0, wins1 FROM sets WHERE event_id = ? AND set_id = 0")
        .bind(event)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

async fn register(app: &TestApp, sub: &str, key: &SigningKey) -> i64 {
    let r = call(
        app,
        sub,
        Method::POST,
        "/ladder/api/keys",
        Some(json!({"public_key": hex::encode(key.verifying_key().to_bytes()), "label": "test"})),
    )
    .await;
    assert_eq!(r.status(), 200);
    r.json::<Value>().await.unwrap()["id"].as_i64().unwrap()
}

/// One signed upload, as the game's client sends it.
async fn upload(app: &TestApp, sub: &str, key: &SigningKey, key_id: i64, set: i64, game_no: i64, body: Vec<u8>, end: &str) -> (u16, Value) {
    let (opp_uid, opp_code) = if sub == "sub-1" { ("uid-2", "TEST#002") } else { ("uid-1", "TEST#001") };
    let time = now_unix();
    let nonce = format!("n{:016x}{:08x}{}", rand::random::<u64>(), game_no, sub.len());
    let sha = hex::encode(Sha256::digest(&body));
    let m = message(&sha, set, game_no, time, &nonce, opp_uid, opp_code, end);
    let sig = hex::encode(key.sign(m.as_bytes()).to_bytes());
    let r = reqwest::Client::new()
        .post(format!("{}/ladder/api/games", app.url))
        .header("authorization", bearer(app, sub))
        .header("x-ladder-key", key_id.to_string())
        .header("x-ladder-set", set.to_string())
        .header("x-ladder-game", game_no.to_string())
        .header("x-ladder-time", time.to_string())
        .header("x-ladder-nonce", nonce)
        .header("x-ladder-opponent-uid", opp_uid)
        .header("x-ladder-opponent-code", opp_code)
        .header("x-ladder-end", end)
        .header("x-ladder-signature", sig)
        .body(body)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

async fn queue_items(app: &TestApp, event: i64) -> Vec<(i64, String, String, Option<String>)> {
    sqlx::query_as("SELECT id, reason, state, detail FROM queue WHERE event_id = ? ORDER BY id")
        .bind(event)
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

/// The status shows a ready bracket set as `matched` with its event and the event's ruleset; the
/// ladder queue refuses its players (and drops one already queued), before and after the codes
/// are linked.
#[tokio::test]
async fn a_ready_bracket_set_is_in_the_status_and_the_queue_refuses() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    // Queued for the ladder before the bracket starts.
    assert_eq!(call(&app, "sub-1", Method::POST, "/ladder/api/queue", None).await.status(), 204);
    start(&app, event).await;

    // sub-2 has no code yet: no row, but the queue already refuses both.
    sync(&app).await;
    assert_eq!(status(&app, "sub-1").await["state"], "idle", "dropped from the ladder queue");
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/queue", None).await;
    assert_eq!(r.status(), 409);
    let j: Value = r.json().await.unwrap();
    assert_eq!((&j["code"], &j["event_id"], &j["bracket_set"]), (&json!("in_bracket"), &json!(event), &json!(0)), "{j}");

    link(&app, "sub-2", "TEST#002").await;
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    let (id, st) = row(&app, event).await;
    assert_eq!(st, "active");
    let s = status(&app, "sub-1").await;
    assert_eq!(s["state"], "matched", "{s}");
    assert_eq!((&s["set_id"], &s["opponent_code"], &s["wins"]), (&json!(id), &json!("TEST#002"), &json!([0, 0])));
    assert_eq!(s["event"], json!({"id": event, "name": "Weekly", "set": 0, "direct": true}));
    assert_eq!(s["ruleset"], json!({"best_of": 3, "stocks": 4, "timer_secs": 480, "legal_stages": [2, 3, 8, 28, 31, 32]}));
    let s2 = status(&app, "sub-2").await;
    assert_eq!((&s2["opponent_code"], &s2["event"]["id"]), (&json!("TEST#001"), &json!(event)));
    let r = call(&app, "sub-2", Method::POST, "/ladder/api/queue", None).await;
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "in_set");
    // Decided in the bracket, never by the ladder's resolve.
    let r = app.web(&TestWeb::admin("admin-1")).post_json(&format!("/ladder/api/admin/sets/{id}/resolve"), &json!({"outcome": "a"})).await;
    assert_eq!(r.status(), 409);
    // The set page names the event.
    let page: Value = app.web(&TestWeb::player("sub-1")).get(&format!("/ladder/api/sets/{id}")).await.json().await.unwrap();
    assert_eq!(page["event"]["id"], event);
}

/// Two agreeing signed uploads per game count toward the bracket set; its last game decides it and
/// advances the bracket (here: the final, so the event completes).
#[tokio::test]
async fn signed_uploads_count_and_the_set_advances_the_bracket() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    start(&app, event).await;
    sync(&app).await;
    let (set, _) = row(&app, event).await;
    let (k1, k2) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]));
    let (id1, id2) = (register(&app, "sub-1", &k1).await, register(&app, "sub-2", &k2).await);

    for (n, winner) in [(1u32, 1u8), (2, 2), (3, 1)] {
        for (sub, k, id) in [("sub-1", &k1, id1), ("sub-2", &k2, id2)] {
            let out = upload(&app, sub, k, id, set, i64::from(n), game(n, winner), "game").await;
            assert_eq!(out.0, 200, "{out:?}");
        }
        if n == 2 {
            assert_eq!(bracket_set(&app, event).await, ("ready".to_string(), 1, 1), "the score follows each game");
            assert_eq!(status(&app, "sub-1").await["wins"], json!([1, 1]));
        }
    }
    assert_eq!(bracket_set(&app, event).await, ("done".to_string(), 2, 1));
    let ev: String = sqlx::query_scalar("SELECT state FROM events WHERE id = ?").bind(event).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(ev, "complete");
    let (_, st) = row(&app, event).await;
    assert_eq!(st, "done");
    assert_eq!(status(&app, "sub-1").await["state"], "idle");
    // No rating, no ladder post.
    let rated: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_ratings").fetch_one(&app.state.db).await.unwrap();
    let posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((rated, posts), (0, 0));
    // The ladder queue is open again.
    assert_eq!(call(&app, "sub-1", Method::POST, "/ladder/api/queue", None).await.status(), 204);
}

/// A game against the event's ruleset (a stage it does not allow) is excluded and sends the set to
/// the bracket's review queue; Replay puts it back in play.
#[tokio::test]
async fn an_illegal_game_goes_to_review() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    start(&app, event).await;
    sync(&app).await;
    let (set, _) = row(&app, event).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    // Stage 4 (Kongo Jungle) is not legal in the event's ruleset.
    let out = upload(&app, "sub-1", &k1, id1, set, 1, game_on(1, 1, 4), "game").await;
    assert_eq!((out.0, &out.1["state"]), (200, &json!("excluded")), "{out:?}");
    assert_eq!(bracket_set(&app, event).await.0, "review");
    let items = queue_items(&app, event).await;
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].1.as_str(), items[0].2.as_str()), ("Illegal", "open"));
    assert!(items[0].3.as_deref().unwrap().contains(&format!("ladder set {set}")), "{items:?}");
    assert_eq!(row(&app, event).await.1, "disputed");
    // The status still shows the set (as the ladder does a disputed one).
    assert_eq!(status(&app, "sub-1").await["state"], "matched");

    autobracket_server::review::resolve_queue_item(&app.state, items[0].0, &Resolve::Replay, "to").await.unwrap();
    sync(&app).await;
    assert_eq!(row(&app, event).await.1, "active");
    assert_eq!(bracket_set(&app, event).await.0, "ready");
}

/// A lone upload the opponent disputes goes to the bracket's review queue (not the ladder's
/// Disputes list); an organiser's Award ends the row with the bracket.
#[tokio::test]
async fn a_dispute_goes_to_the_bracket_review_queue() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    prove(&app, "TEST#001", "uid-1").await;
    start(&app, event).await;
    sync(&app).await;
    let (set, _) = row(&app, event).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let out = upload(&app, "sub-1", &k1, id1, set, 1, game(1, 1), "game").await;
    assert_eq!(out.1["state"], "pending", "{out:?}");
    let gid = out.1["game_id"].as_i64().unwrap();
    let r = call(&app, "sub-2", Method::POST, &format!("/ladder/api/sets/{set}/games/{gid}/dispute"), None).await;
    assert_eq!(r.status(), 200);
    assert_eq!(bracket_set(&app, event).await.0, "review");
    let items = queue_items(&app, event).await;
    assert_eq!(items.iter().map(|i| i.1.as_str()).collect::<Vec<_>>(), ["Disputed"]);
    let disputes: Value = app.web(&TestWeb::admin("admin-1")).get("/admin/api/ladder/disputes").await.json().await.unwrap();
    assert_eq!(disputes["sets"], json!([]));

    autobracket_server::review::resolve_queue_item(&app.state, items[0].0, &Resolve::Award { slot: 1 }, "to").await.unwrap();
    sync(&app).await;
    assert_eq!(row(&app, event).await.1, "void");
    assert_eq!(bracket_set(&app, event).await.0, "done");
}

/// Two disconnects by one player forfeit the bracket set to the other, as on the ladder.
#[tokio::test]
async fn two_disconnects_forfeit_the_bracket_set() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    start(&app, event).await;
    sync(&app).await;
    let (set, _) = row(&app, event).await;
    let k2 = SigningKey::from_bytes(&[2; 32]);
    let id2 = register(&app, "sub-2", &k2).await;
    // sub-1 left twice; sub-2's client says so (lone copies: they count after the wait).
    for n in [1u32, 2] {
        let cut = SlpBuilder::new()
            .stage(BF)
            .player(1, 20, PlayerKind::Human)
            .player(2, 2, PlayerKind::Human)
            .online(1, "Tester One", "TEST#001", "uid-1")
            .online(2, "Tester Two", "TEST#002", "uid-2")
            .match_id("mode.direct-7", n)
            .seed(n)
            .frame(-123, 1, 4, 0.0)
            .frame(-123, 2, 4, 0.0)
            .frame(900, 1, 4, 10.0)
            .frame(900, 2, 3, 20.0)
            .build();
        let out = upload(&app, "sub-2", &k2, id2, set, i64::from(n), cut, "left").await;
        assert_eq!(out.1["state"], "pending", "{out:?}");
    }
    settle(&app, set, now_unix() + 86_400 + 5).await;
    assert_eq!(bracket_set(&app, event).await, ("done".to_string(), 0, 2));
    let reason: String = sqlx::query_scalar("SELECT reason FROM ladder_sets WHERE id = ?").bind(set).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(reason, "forfeit: two disconnects");
}

/// An event Slippi Direct cannot play (3 stocks): the set is shown with the event's ruleset and
/// `direct: false`; the game does not auto-connect (it shows `Ruleset`).
#[tokio::test]
async fn an_event_direct_cannot_play_says_so() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let event = entered(&app).await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    let mut r: proto::Ruleset = proto::Ruleset { stocks: 3, ..proto::Ruleset::default() };
    r.best_of = 5;
    sqlx::query("UPDATE events SET ruleset_json = ? WHERE id = ?")
        .bind(serde_json::to_string(&r).unwrap())
        .bind(event)
        .execute(&app.state.db)
        .await
        .unwrap();
    start(&app, event).await;
    sync(&app).await;
    let s = status(&app, "sub-1").await;
    assert_eq!((&s["event"]["direct"], &s["ruleset"]["stocks"], &s["best_of"]), (&json!(false), &json!(3), &json!(5)), "{s}");
}
