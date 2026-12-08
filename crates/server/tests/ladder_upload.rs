//! The game's direct report (ladder/upload.rs): signing keys, every refusal of a signed upload,
//! corroboration (two uploads, lone uploads with the opponent's confirm or dispute, the timeout),
//! held uploads and uid proof by the opponent's upload, disconnects, and the verifier.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use autobracket_server::db::now_unix;
use autobracket_server::ladder::upload::message;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{FakeResim, TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use ed25519_dalek::{Signer, SigningKey};
use proto::ResimOutcome;
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const BF: u16 = 31;

/// A game between TEST#001 (port 1, uid-1) and TEST#002 (port 2, uid-2), won by `winner`.
fn game(n: u32, winner: u8) -> SlpBuilder {
    let (s1, s2) = if winner == 1 { (2, 0) } else { (0, 3) };
    SlpBuilder::new()
        .stage(BF)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-9", n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, s1, 40.0)
        .frame(4000, 2, s2, 90.0)
        .end(2, None)
}

/// Game `n` cut short at frame 900 (no Game End): a disconnect or a hard desync.
fn cut(n: u32) -> Vec<u8> {
    SlpBuilder::new()
        .stage(BF)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-9", n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(900, 1, 4, 10.0)
        .frame(900, 2, 3, 20.0)
        .build()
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

/// Players sub-1 (TEST#001, side a) and sub-2 (TEST#002, side b) linked and paired; codes not
/// proven yet. Returns the set id.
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
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("warn").try_init();
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
        let r = call(app, sub, Method::POST, "/ladder/api/queue", None).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    activate(app).await;
    sqlx::query_scalar("SELECT id FROM ladder_sets ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

async fn prove(app: &TestApp, code: &str, uid: &str) {
    sqlx::query("UPDATE ladder_links SET slippi_uid = ?, verified_at = 1 WHERE code = ?")
        .bind(uid)
        .bind(code)
        .execute(&app.state.db)
        .await
        .unwrap();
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

/// One upload, with every signed field; `edit` may spoil the request after signing.
struct Up<'a> {
    sub: &'a str,
    key: &'a SigningKey,
    key_id: i64,
    set: i64,
    game_no: i64,
    body: Vec<u8>,
    opp_uid: &'a str,
    opp_code: &'a str,
    end: &'a str,
    time: i64,
    nonce: String,
}

impl<'a> Up<'a> {
    fn new(sub: &'a str, key: &'a SigningKey, key_id: i64, set: i64, game_no: i64, body: Vec<u8>) -> Self {
        let (opp_uid, opp_code) = if sub == "sub-1" { ("uid-2", "TEST#002") } else { ("uid-1", "TEST#001") };
        Up {
            sub,
            key,
            key_id,
            set,
            game_no,
            body,
            opp_uid,
            opp_code,
            end: "game",
            time: now_unix(),
            nonce: format!("n{:016x}{:08x}", rand_u64(), game_no),
        }
    }

    fn signature(&self) -> String {
        let sha = hex::encode(Sha256::digest(&self.body));
        let m = message(&sha, self.set, self.game_no, self.time, &self.nonce, self.opp_uid, self.opp_code, self.end);
        hex::encode(self.key.sign(m.as_bytes()).to_bytes())
    }

    async fn send_with(&self, app: &TestApp, sig: Option<String>, body: Option<Vec<u8>>) -> (u16, Value) {
        let r = reqwest::Client::new()
            .post(format!("{}/ladder/api/games", app.url))
            .header("authorization", bearer(app, self.sub))
            .header("x-ladder-key", self.key_id.to_string())
            .header("x-ladder-set", self.set.to_string())
            .header("x-ladder-game", self.game_no.to_string())
            .header("x-ladder-time", self.time.to_string())
            .header("x-ladder-nonce", &self.nonce)
            .header("x-ladder-opponent-uid", self.opp_uid)
            .header("x-ladder-opponent-code", self.opp_code)
            .header("x-ladder-end", self.end)
            .header("x-ladder-signature", sig.unwrap_or_else(|| self.signature()))
            .body(body.unwrap_or_else(|| self.body.clone()))
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or(Value::Null))
    }

    async fn send(&self, app: &TestApp) -> (u16, Value) {
        self.send_with(app, None, None).await
    }
}

fn rand_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::SeqCst) ^ (now_unix() as u64) << 20
}

fn code(v: &(u16, Value)) -> &str {
    v.1["code"].as_str().unwrap_or("")
}

async fn set_json(app: &TestApp, sub: &str, id: i64) -> Value {
    app.web(&TestWeb::player(sub)).get(&format!("/ladder/api/sets/{id}")).await.json().await.unwrap()
}

async fn settle(app: &TestApp, set: i64, now: i64) {
    let cfg = app.state.cfg.ladder.clone().unwrap();
    let mut tx = app.state.db.begin().await.unwrap();
    ladder::ingest::settle(&mut tx, &cfg, set, now).await.unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn keys_register_list_and_revoke() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let k = SigningKey::from_bytes(&[7; 32]);
    let id = register(&app, "sub-1", &k).await;
    assert_eq!(register(&app, "sub-1", &k).await, id, "the same key again: the same id");
    // Another account cannot take it; a malformed key is refused.
    let pk = hex::encode(k.verifying_key().to_bytes());
    let r = call(&app, "sub-2", Method::POST, "/ladder/api/keys", Some(json!({"public_key": pk}))).await;
    assert_eq!(r.status(), 409);
    let r = call(&app, "sub-2", Method::POST, "/ladder/api/keys", Some(json!({"public_key": "abcd"}))).await;
    assert_eq!(r.status(), 400);
    let list: Value = call(&app, "sub-1", Method::GET, "/ladder/api/keys", None).await.json().await.unwrap();
    assert_eq!(list["keys"][0]["public_key"], pk);
    assert!(list["keys"][0]["revoked_at"].is_null());
    // sub-2 cannot revoke sub-1's key; sub-1 can (twice is fine).
    assert_eq!(call(&app, "sub-2", Method::DELETE, &format!("/ladder/api/keys/{id}"), None).await.status(), 404);
    for _ in 0..2 {
        assert_eq!(call(&app, "sub-1", Method::DELETE, &format!("/ladder/api/keys/{id}"), None).await.status(), 204);
    }
    let list: Value = call(&app, "sub-1", Method::GET, "/ladder/api/keys", None).await.json().await.unwrap();
    assert!(list["keys"][0]["revoked_at"].is_i64());
    // A revoked key is not registered again.
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/keys", Some(json!({"public_key": pk}))).await;
    assert_eq!(r.status(), 409);
    // The cap on live keys.
    for i in 0..10u8 {
        let r = call(
            &app,
            "sub-1",
            Method::POST,
            "/ladder/api/keys",
            Some(json!({"public_key": hex::encode(SigningKey::from_bytes(&[20 + i; 32]).verifying_key().to_bytes())})),
        )
        .await;
        assert_eq!(r.status(), if i < 10 { 200 } else { 409 });
    }
    let r = call(
        &app,
        "sub-1",
        Method::POST,
        "/ladder/api/keys",
        Some(json!({"public_key": hex::encode(SigningKey::from_bytes(&[99; 32]).verifying_key().to_bytes())})),
    )
    .await;
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "too_many_keys");
}

/// A pairing still waiting for the opponent's client (pending) has not started: no game is taken.
#[tokio::test]
async fn an_upload_for_a_pending_set_is_refused() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    sqlx::query("UPDATE ladder_sets SET state = 'pending', seen_a = 0, seen_b = 0, ready_by = ? WHERE id = ?")
        .bind(now_unix() + 100)
        .bind(set)
        .execute(&app.state.db)
        .await
        .unwrap();
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!((out.0, code(&out)), (409, "not_in_set"), "{:?}", out.1);
    let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(games, 0);
}

/// Every refusal, each with its code; nothing is recorded for any of them.
#[tokio::test]
async fn every_bad_upload_is_refused_with_its_code() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let k2 = SigningKey::from_bytes(&[2; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let id2 = register(&app, "sub-2", &k2).await;
    let g = game(1, 1).build();

    // Unsigned: no headers at all.
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/games", None).await;
    assert_eq!(r.status(), 401);
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "unsigned");
    // No bearer token: refused before anything.
    let r = reqwest::Client::new().post(format!("{}/ladder/api/games", app.url)).body(g.clone()).send().await.unwrap();
    assert_eq!(r.status(), 401);
    // Unknown key: another account's key, and a key id that does not exist.
    let out = Up::new("sub-1", &k2, id2, set, 1, g.clone()).send(&app).await;
    assert_eq!((out.0, code(&out)), (401, "unknown_key"));
    let out = Up::new("sub-1", &k1, 9999, set, 1, g.clone()).send(&app).await;
    assert_eq!((out.0, code(&out)), (401, "unknown_key"));
    // Bad signature: signed by another key, or the body changed after signing.
    let up = Up::new("sub-1", &k1, id1, set, 1, g.clone());
    let wrong = Up::new("sub-1", &k2, id1, set, 1, g.clone()).signature();
    let out = up.send_with(&app, Some(wrong), None).await;
    assert_eq!((out.0, code(&out)), (401, "bad_signature"));
    let out = up.send_with(&app, None, Some(game(1, 2).build())).await;
    assert_eq!((out.0, code(&out)), (401, "bad_signature"));
    // Stale time, either way.
    for skew in [-400, 400] {
        let mut up = Up::new("sub-1", &k1, id1, set, 1, g.clone());
        up.time += skew;
        let out = up.send(&app).await;
        assert_eq!((out.0, code(&out)), (401, "stale_time"));
    }
    // Not this account's set; a set that does not exist.
    let out = Up::new("sub-1", &k1, id1, set + 50, 1, g.clone()).send(&app).await;
    assert_eq!((out.0, code(&out)), (409, "not_in_set"));
    // A replay that is not readable, or not this set's game.
    let out = Up::new("sub-1", &k1, id1, set, 1, b"not a replay".to_vec()).send(&app).await;
    assert_eq!((out.0, code(&out)), (422, "bad_replay"));
    let other = SlpBuilder::new()
        .stage(BF)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "One", "TEST#001", "uid-1")
        .online(2, "Else", "ELSE#009", "uid-9")
        .match_id("mode.direct-9", 1)
        .frame(4000, 1, 2, 0.0)
        .frame(4000, 2, 0, 0.0)
        .end(2, None)
        .build();
    let out = Up::new("sub-1", &k1, id1, set, 1, other).send(&app).await;
    assert_eq!((out.0, code(&out)), (422, "wrong_game"));
    // The signed opponent is not the replay's: another uid, another code.
    let mut up = Up::new("sub-1", &k1, id1, set, 1, g.clone());
    up.opp_uid = "uid-7";
    let out = up.send(&app).await;
    assert_eq!((out.0, code(&out)), (422, "opponent_mismatch"));
    let mut up = Up::new("sub-1", &k1, id1, set, 1, g.clone());
    up.opp_code = "TEST#003";
    let out = up.send(&app).await;
    assert_eq!((out.0, code(&out)), (422, "opponent_mismatch"));
    // Connect-code binding: the uploader's proven uid is another one; the opponent's too.
    prove(&app, "TEST#001", "uid-other").await;
    let out = Up::new("sub-1", &k1, id1, set, 1, g.clone()).send(&app).await;
    assert_eq!((out.0, code(&out)), (403, "uid_mismatch"));
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-elsewhere").await;
    let out = Up::new("sub-1", &k1, id1, set, 1, g.clone()).send(&app).await;
    assert_eq!((out.0, code(&out)), (403, "uid_mismatch"));
    let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(games, 0, "no refused upload is recorded");
    prove(&app, "TEST#002", "uid-2").await;
    // A good one, then the same request again: the nonce is spent.
    let up = Up::new("sub-1", &k1, id1, set, 1, g.clone());
    let out = up.send(&app).await;
    assert_eq!(out.0, 200, "{out:?}");
    let again = up.send(&app).await;
    assert_eq!((again.0, code(&again)), (409, "nonce_reused"));
    // A revoked key signs nothing.
    assert_eq!(call(&app, "sub-1", Method::DELETE, &format!("/ladder/api/keys/{id1}"), None).await.status(), 204);
    let out = Up::new("sub-1", &k1, id1, set, 2, game(2, 1).build()).send(&app).await;
    assert_eq!((out.0, code(&out)), (401, "revoked_key"));
}

/// Two of our clients, neither code proven: each upload vouches for the other's uid, so the
/// games count at once, and when the set ends both uids are proven.
#[tokio::test]
async fn two_agreeing_uploads_count_and_prove_both_uids() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let (k1, k2) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]));
    let (id1, id2) = (register(&app, "sub-1", &k1).await, register(&app, "sub-2", &k2).await);
    // The first copy alone: held (sub-1's uid is not proven or vouched for yet).
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!((out.0, &out.1["state"], &out.1["held"]), (200, &json!("pending"), &json!(true)), "{out:?}");
    let out = Up::new("sub-2", &k2, id2, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!((out.0, &out.1["state"], &out.1["held"]), (200, &json!("counted"), &json!(false)), "{out:?}");
    // The same copy again is answered, not doubled.
    let out = Up::new("sub-2", &k2, id2, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!(out.1["state"], "counted");
    for who in [("sub-1", &k1, id1), ("sub-2", &k2, id2)] {
        Up::new(who.0, who.1, who.2, set, 2, game(2, 1).build()).send(&app).await;
    }
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["wins"], json!([2, 0]));
    let uids: Vec<(String, Option<String>)> = sqlx::query_as("SELECT code, slippi_uid FROM ladder_links ORDER BY code")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        uids,
        vec![("TEST#001".into(), Some("uid-1".into())), ("TEST#002".into(), Some("uid-2".into()))]
    );
}

/// The two copies disagree (the winner): disputed for an organiser, and checked.
#[tokio::test]
async fn disagreeing_uploads_dispute_the_set() {
    let resim = Arc::new(FakeResim(Mutex::new(VecDeque::new())));
    let app = TestApp::spawn_identity_with(|cfg| cfg.ladder = Some(ladder_cfg()), resim).await;
    let set = paired(&app).await;
    let (k1, k2) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]));
    let (id1, id2) = (register(&app, "sub-1", &k1).await, register(&app, "sub-2", &k2).await);
    Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    let out = Up::new("sub-2", &k2, id2, set, 1, game(1, 2).build()).send(&app).await;
    assert_eq!(out.1["state"], "disputed", "{out:?}");
    assert_eq!(set_json(&app, "sub-1", set).await["state"], "disputed");
    let verify = wait_verify(&app).await;
    assert!(verify.starts_with("match (fake)"), "{verify}");
}

async fn wait_verify(app: &TestApp) -> String {
    for _ in 0..100 {
        let v: Option<String> = sqlx::query_scalar("SELECT verify FROM ladder_games WHERE verify IS NOT NULL LIMIT 1")
            .fetch_optional(&app.state.db)
            .await
            .unwrap()
            .flatten();
        if let Some(v) = v {
            return v;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no verifier answer");
}

/// A lone upload (the stock opponent did not broadcast): the opponent confirms it, or disputes
/// it, on the set page; with no answer it counts after `lone_upload_secs`.
#[tokio::test]
async fn lone_uploads_wait_for_the_opponent_or_the_timeout() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!((&out.1["state"], &out.1["held"]), (&json!("pending"), &json!(false)), "{out:?}");
    let gid = out.1["game_id"].as_i64().unwrap();
    // The set page offers the answer to the opponent only.
    assert_eq!(set_json(&app, "sub-2", set).await["games"][0]["answer"], true);
    assert_eq!(set_json(&app, "sub-1", set).await["games"][0]["answer"], false);
    // The uploader cannot confirm their own game; the opponent can.
    let path = format!("/ladder/api/sets/{set}/games/{gid}/confirm");
    assert_eq!(call(&app, "sub-1", Method::POST, &path, None).await.status(), 403);
    let r: Value = call(&app, "sub-2", Method::POST, &path, None).await.json().await.unwrap();
    assert_eq!(r["state"], "counted");
    assert_eq!(set_json(&app, "sub-2", set).await["games"][0]["reason"], "confirmed by the opponent");
    // Not answerable twice.
    assert_eq!(call(&app, "sub-2", Method::POST, &path, None).await.status(), 409);

    // Game 2: no answer; it counts once the wait is over, not before.
    let out = Up::new("sub-1", &k1, id1, set, 2, game(2, 2).build()).send(&app).await;
    assert_eq!(out.1["state"], "pending");
    settle(&app, set, now_unix() + 3600).await;
    assert_eq!(set_json(&app, "sub-1", set).await["games"][1]["state"], "pending");
    settle(&app, set, now_unix() + 86_400 + 5).await;
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["games"][1]["state"], &s["games"][1]["reason"]), (&json!("counted"), &json!("not disputed in time")));

    // Game 3: disputed: the game and the set go to the organisers.
    let out = Up::new("sub-1", &k1, id1, set, 3, game(3, 1).build()).send(&app).await;
    let gid = out.1["game_id"].as_i64().unwrap();
    let r = call(&app, "sub-2", Method::POST, &format!("/ladder/api/sets/{set}/games/{gid}/dispute"), None).await;
    assert_eq!(r.status(), 200);
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["state"], &s["games"][2]["state"]), (&json!("disputed"), &json!("disputed")), "{s}");
    let posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(&app.state.db).await.unwrap();
    assert!(posts >= 1);
}

/// An uploader whose uid nobody vouched for: held, not refused, and released once proven.
#[tokio::test]
async fn unproven_uploads_are_held_until_the_uid_is_proven() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!((out.0, &out.1["held"]), (200, &json!(true)), "{out:?}");
    // Held games are not offered for an answer, and never time out into a count.
    assert_eq!(set_json(&app, "sub-2", set).await["games"][0]["answer"], false);
    settle(&app, set, now_unix() + 200_000).await;
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["games"][0]["state"], &s["games"][0]["held"]), (&json!("pending"), &json!(true)));
    // Proven (here by a broadcast elsewhere): released into the lone-upload path.
    prove(&app, "TEST#001", "uid-1").await;
    settle(&app, set, now_unix()).await;
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["games"][0]["state"], &s["games"][0]["held"]), (&json!("pending"), &json!(false)));
    assert_eq!(set_json(&app, "sub-2", set).await["games"][0]["answer"], true);
}

/// Disconnects follow Slippi: the one who left loses the game; a hard desync is replayed (never
/// counted); each side saying the other left is a broken link (replayed); two disconnects by
/// one player in a set forfeit it.
#[tokio::test]
async fn disconnects_lose_the_game_and_two_forfeit_the_set() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { best_of: 5, ..ladder_cfg() });
    })
    .await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    let (k1, k2) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]));
    let (id1, id2) = (register(&app, "sub-1", &k1).await, register(&app, "sub-2", &k2).await);

    // Game 1: a hard desync, reported by both: excluded.
    for (sub, k, id) in [("sub-1", &k1, id1), ("sub-2", &k2, id2)] {
        let mut up = Up::new(sub, k, id, set, 1, cut(1));
        up.end = "desync";
        let out = up.send(&app).await;
        assert_eq!(out.1["state"], "excluded", "{out:?}");
    }
    // Game 2: each side says the other left: excluded, nobody's loss.
    for (sub, k, id) in [("sub-1", &k1, id1), ("sub-2", &k2, id2)] {
        let mut up = Up::new(sub, k, id, set, 2, cut(2));
        up.end = "left";
        up.send(&app).await;
    }
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!(s["games"][1]["state"], "excluded", "{s}");
    assert!(s["games"][0]["reason"].as_str().unwrap().contains("desync"));
    // Games 3 and 4: sub-2 left; sub-1's client says so. Lone, so they count once the wait is
    // over (or sub-2 confirms); the leaver loses each.
    for n in [3, 4] {
        let mut up = Up::new("sub-1", &k1, id1, set, i64::from(n), cut(n));
        up.end = "left";
        let out = up.send(&app).await;
        assert_eq!(out.1["state"], "pending", "{out:?}");
    }
    settle(&app, set, now_unix() + 86_400 + 5).await;
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["reason"], "forfeit: two disconnects");
    assert_eq!(s["winner"], s["a"]["account_id"]);
    assert_eq!((&s["games"][2]["winner"], &s["games"][3]["winner"]), (&json!(0), &json!(0)));
}

/// The verifier: the sample sends uploads to it; a divergence disputes the game.
#[tokio::test]
async fn sampled_uploads_go_to_the_verifier_and_a_divergence_disputes() {
    let resim = Arc::new(FakeResim(Mutex::new(VecDeque::from([ResimOutcome::Diverged {
        frame: 120,
        port: 1,
        field: "x".into(),
        engine_value: "1".into(),
        replay_value: "2".into(),
    }]))));
    let app = TestApp::spawn_identity_with(
        |cfg| cfg.ladder = Some(LadderConfig { verify_sample_pct: 100, ..ladder_cfg() }),
        resim,
    )
    .await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build()).send(&app).await;
    assert_eq!(out.0, 200);
    let v = wait_verify(&app).await;
    assert!(v.starts_with("diverged at frame 120"), "{v}");
    for _ in 0..100 {
        if set_json(&app, "sub-1", set).await["games"][0]["state"] == "disputed" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("not disputed after a divergence");
}

/// Dec 6, the owner's first two-machine set: both games of a Direct set carried match id
/// `mode.direct-9` game number 1 (a client bug). The second game must be a second game, not the
/// first one's duplicate, and the upload answer carries the set's score from the uploader's side.
#[tokio::test]
async fn two_games_with_one_match_id_and_number_stay_two_games() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let (k1, k2) = (SigningKey::from_bytes(&[1; 32]), SigningKey::from_bytes(&[2; 32]));
    let (id1, id2) = (register(&app, "sub-1", &k1).await, register(&app, "sub-2", &k2).await);
    // game 1 and game 2: the same match id and game number 1, different seeds
    let g1 = || game(1, 1).seed(11).build();
    let g2 = || game(1, 1).seed(22).build();
    let out = Up::new("sub-1", &k1, id1, set, 1, g1()).send(&app).await;
    assert_eq!(out.0, 200, "{out:?}");
    assert_eq!(out.1["set"]["state"], "active", "{out:?}");
    let out = Up::new("sub-2", &k2, id2, set, 1, g1()).send(&app).await;
    assert_eq!((out.0, &out.1["state"]), (200, &json!("counted")), "{out:?}");
    // the set score, from each uploader's side (side a won: [1,0] for a, [0,1] for b)
    assert_eq!(out.1["set"], json!({"state": "active", "wins": [0, 1]}), "{out:?}");
    let out = Up::new("sub-1", &k1, id1, set, 2, g2()).send(&app).await;
    assert_eq!(out.0, 200, "{out:?}");
    let out = Up::new("sub-2", &k2, id2, set, 2, g2()).send(&app).await;
    assert_eq!(out.1["state"], "counted", "{out:?}");
    assert_eq!(out.1["set"], json!({"state": "done", "wins": [0, 2]}), "{out:?}");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(n, 2);
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((s["state"].as_str(), &s["wins"]), (Some("done"), &json!([2, 0])), "{s}");
}

/// The same side sending a different replay under a stored game key is refused loudly, never
/// answered with the stored game's state; the same copy again is still just answered.
#[tokio::test]
async fn a_different_copy_under_a_stored_key_is_refused() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let a = game(1, 1).build();
    let b = game(1, 1).frame(4001, 1, 2, 41.0).build();
    assert_ne!(a, b);
    assert_eq!(Up::new("sub-1", &k1, id1, set, 1, a.clone()).send(&app).await.0, 200);
    // a re-send of the same bytes (the spool): answered
    assert_eq!(Up::new("sub-1", &k1, id1, set, 1, a).send(&app).await.0, 200);
    let out = Up::new("sub-1", &k1, id1, set, 2, b).send(&app).await;
    assert_eq!((out.0, code(&out)), (409, "game_key_conflict"), "{out:?}");
}

/// The queue answer of `sub`.
async fn queue_of(app: &TestApp, sub: &str) -> Value {
    call(app, sub, Method::GET, "/ladder/api/queue", None).await.json().await.unwrap()
}

/// The between-games wait (owner Dec 6): a game lost to a disconnect leaves the set waiting for
/// the one who dropped; both queue answers say who must come back and until when; past the
/// deadline the set is forfeited by them.
#[tokio::test]
async fn a_drop_waits_for_the_leaver_then_forfeits() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { best_of: 5, ..ladder_cfg() });
    })
    .await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    // sub-2 left game 1 (sub-1's client says so); the report is lone, so not counted yet, but the
    // wait is on at once
    let mut up = Up::new("sub-1", &k1, id1, set, 1, cut(1));
    up.end = "left";
    let out = up.send(&app).await;
    assert_eq!(out.1["state"], "pending", "{out:?}");
    let q1 = queue_of(&app, "sub-1").await;
    let q2 = queue_of(&app, "sub-2").await;
    assert_eq!((&q1["state"], &q1["rejoin"]["side"], &q2["rejoin"]["side"]), (&json!("matched"), &json!("opponent"), &json!("me")), "{q1} {q2}");
    let until = q1["rejoin"]["until"].as_i64().unwrap();
    assert!(until > now_unix() && until <= now_unix() + ladder::ingest::REJOIN_SECS, "{until}");
    // still waiting before the deadline
    settle(&app, set, until - 1).await;
    assert_eq!(set_json(&app, "sub-1", set).await["state"], "active");
    // past it: sub-2 forfeits the set
    settle(&app, set, until).await;
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["state"], &s["reason"]), (&json!("done"), &json!("forfeit: did not come back")), "{s}");
    assert_eq!(s["winner"], s["a"]["account_id"]);
    assert_ne!(queue_of(&app, "sub-1").await["state"], "matched");
}

/// Back together (`POST .../back`): the wait ends and the set goes on past the old deadline; the
/// same drop never arms it again, a new drop does.
#[tokio::test]
async fn coming_back_ends_the_wait() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { best_of: 5, ..ladder_cfg() });
    })
    .await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let mut up = Up::new("sub-1", &k1, id1, set, 1, cut(1));
    up.end = "left";
    up.send(&app).await;
    let until = queue_of(&app, "sub-1").await["rejoin"]["until"].as_i64().unwrap();
    let r = call(&app, "sub-2", Method::POST, &format!("/ladder/api/sets/{set}/back"), None).await;
    assert_eq!(r.status(), 204);
    assert!(queue_of(&app, "sub-1").await.get("rejoin").is_none());
    settle(&app, set, until + 10).await;
    assert_eq!(set_json(&app, "sub-1", set).await["state"], "active");
    // a stranger cannot end anyone's wait
    let r = call(&app, "sub-3", Method::POST, &format!("/ladder/api/sets/{set}/back"), None).await;
    assert_ne!(r.status(), 204);
}

/// "Forfeit set?" in the game: the player who leaves loses the set at once; a set no longer in
/// play cannot be forfeited again.
#[tokio::test]
async fn a_player_forfeits_the_set() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(ladder_cfg());
    })
    .await;
    let set = paired(&app).await;
    let r = call(&app, "sub-1", Method::POST, &format!("/ladder/api/sets/{set}/forfeit"), Some(json!({}))).await;
    assert_eq!(r.status(), 200);
    let j: Value = r.json().await.unwrap();
    assert_eq!(j["set"]["state"], "done", "{j}");
    let s = set_json(&app, "sub-1", set).await;
    assert_eq!((&s["reason"], &s["winner"]), (&json!("forfeit: left the set"), &s["b"]["account_id"]), "{s}");
    let r = call(&app, "sub-2", Method::POST, &format!("/ladder/api/sets/{set}/forfeit"), Some(json!({}))).await;
    assert_eq!(r.status(), 409);
}

fn stored(app: &TestApp, set: i64) -> Vec<String> {
    let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    out.sort();
    out
}

/// Security audit M1: a copy is written only once its game is recorded, so a refused upload
/// leaves no file; and one side's uploads to a set are capped (409 `too_many_games`).
#[tokio::test]
async fn refused_uploads_leave_no_file_and_uploads_per_set_are_capped() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { best_of: 1, ..ladder_cfg() });
    })
    .await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let a = game(1, 1).build();
    assert_eq!(Up::new("sub-1", &k1, id1, set, 1, a.clone()).send(&app).await.0, 200);
    // kept as a verified `.slpz` under the copy's name
    let name = hex::encode(Sha256::digest(&a));
    assert_eq!(stored(&app, set), vec![format!("{name}.slpz")]);
    let slp = app.state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{name}.slp"));
    assert_eq!(autobracket_server::replay_store::read_blocking(&slp).unwrap(), a);
    // a different copy under the stored key: refused, and nothing written
    let b = game(1, 1).frame(4001, 1, 2, 41.0).build();
    let out = Up::new("sub-1", &k1, id1, set, 1, b).send(&app).await;
    assert_eq!(code(&out), "game_key_conflict", "{out:?}");
    assert_eq!(stored(&app, set).len(), 1);
    // a game other than this set's: nothing written
    let out = Up::new("sub-1", &k1, id1, set, 1, b"not a replay".to_vec()).send(&app).await;
    assert_eq!(code(&out), "bad_replay");
    assert_eq!(stored(&app, set).len(), 1);
    // the cap: 2 * best_of + 4 = 6 copies from one side (lone uploads stay pending)
    let cap = autobracket_server::ladder::upload::max_uploads(1);
    for n in 2..=cap {
        let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).seed(100 + n as u32).build()).send(&app).await;
        assert_eq!(out.0, 200, "copy {n}: {out:?}");
    }
    let out = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).seed(999).build()).send(&app).await;
    assert_eq!((out.0, code(&out)), (409, "too_many_games"), "{out:?}");
    assert_eq!(stored(&app, set).len() as i64, cap);
    // a re-send of a stored copy is still answered at the cap, and writes nothing new
    assert_eq!(Up::new("sub-1", &k1, id1, set, 1, a).send(&app).await.0, 200);
    let files = stored(&app, set);
    assert_eq!(files.len() as i64, cap);
    assert!(files.iter().all(|f| f.ends_with(".slpz")), "{files:?}");
}

/// The sweep removes copies no game or upload names (left by refused uploads before M1).
#[tokio::test]
async fn the_sweep_removes_orphaned_copies_only() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    let a = game(1, 1).build();
    assert_eq!(Up::new("sub-1", &k1, id1, set, 1, a.clone()).send(&app).await.0, 200);
    let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    std::fs::write(dir.join(format!("{}.slp", "ab".repeat(32))), b"stray").unwrap();
    std::fs::write(dir.join(format!("{}.slpz", "cd".repeat(32))), b"stray").unwrap();
    assert_eq!(stored(&app, set).len(), 3);
    // too young: kept
    let n = ladder::ingest::sweep_orphans(&app.state, std::time::Duration::from_secs(3600)).await.unwrap();
    assert_eq!(n, 0);
    let n = ladder::ingest::sweep_orphans(&app.state, std::time::Duration::ZERO).await.unwrap();
    assert_eq!(n, 2);
    assert_eq!(stored(&app, set), vec![format!("{}.slpz", hex::encode(Sha256::digest(&a)))]);
    // a named copy not migrated yet (`.slp`) is kept too
    let name = hex::encode(Sha256::digest(&a));
    let slp = dir.join(format!("{name}.slp"));
    std::fs::write(&slp, autobracket_server::replay_store::read_blocking(&slp).unwrap()).unwrap();
    std::fs::remove_file(dir.join(format!("{name}.slpz"))).unwrap();
    let n = ladder::ingest::sweep_orphans(&app.state, std::time::Duration::ZERO).await.unwrap();
    assert_eq!(n, 0);
    assert_eq!(stored(&app, set), vec![format!("{name}.slp")]);
}

/// Security audit L5/L6: a small-order (weak) key is refused at registration; a signed time far
/// out of range is a plain stale_time, never an overflow.
#[tokio::test]
async fn weak_keys_and_out_of_range_times_are_refused() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let mut identity = [0u8; 32];
    identity[0] = 1; // the identity point: small order
    let r = call(&app, "sub-1", Method::POST, "/ladder/api/keys", Some(json!({"public_key": hex::encode(identity)}))).await;
    assert_eq!(r.status(), 400);
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "bad_key");
    let set = paired(&app).await;
    let k1 = SigningKey::from_bytes(&[1; 32]);
    let id1 = register(&app, "sub-1", &k1).await;
    for t in [i64::MIN, i64::MAX] {
        let mut up = Up::new("sub-1", &k1, id1, set, 1, game(1, 1).build());
        up.time = t;
        let out = up.send(&app).await;
        assert_eq!((out.0, code(&out)), (401, "stale_time"), "{t}: {out:?}");
    }
}
