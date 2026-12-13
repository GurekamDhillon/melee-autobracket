//! The replay collection's routes (`corpus`): key checks, uploads, the filter, the key check,
//! opt-out, ownership, the body cap and the disk floor. A local server and a temp dir only;
//! synthetic replays.

use autobracket_server::corpus::store::from_slpz;
use autobracket_server::corpus::CorpusConfig;
use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::Method;
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use serde_json::{json, Value};

async fn app_with(free: u64) -> TestApp {
    TestApp::spawn_identity(move |cfg| {
        let dir = tempfile::tempdir().unwrap().keep();
        cfg.corpus = CorpusConfig {
            dir: Some(dir),
            free_override: Some(free),
            key_secret: Some(autobracket_server::corpus::Secret("test-corpus-secret-test-corpus-secret".into())),
            ..CorpusConfig::default()
        };
    })
    .await
}

async fn app() -> TestApp {
    app_with(u64::MAX).await
}

/// A netplay game (seed `seed`, ports 1 and 2, codes and names) of `last` frames, `cpu` making
/// port 2 a CPU.
fn game_of(seed: u32, last: i32, cpu: bool) -> Vec<u8> {
    let kind = if cpu { PlayerKind::Cpu } else { PlayerKind::Human };
    let mut b = SlpBuilder::new()
        .stage(31)
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, kind)
        .online(1, "Alice", "ALIC#123", "uidalice")
        .online(2, "Bob", "BOB#456", "uidbob")
        .seed(seed)
        .start_at("2026-12-12T10:00:00Z");
    for f in [-123, -122, 0, 1, last] {
        b = b.frame(f, 1, 4, 0.0).frame(f, 2, 4, 0.0);
    }
    b.build()
}

fn game(seed: u32) -> Vec<u8> {
    game_of(seed, 3_700, false)
}

fn key(file: &[u8]) -> String {
    let f = replay::parse(file).unwrap();
    stats_engine::corpus::identity_key(&f, replay::metadata_start_at(file).as_deref())
}

async fn keys(app: &TestApp, who: Option<&TestWeb>, ks: &[String]) -> (u16, Value) {
    let body = json!({ "keys": ks });
    let res = match who {
        Some(w) => app.web(w).post_json("/v1/corpus/keys", &body).await,
        None => reqwest::Client::new().post(format!("{}/v1/corpus/keys", app.url)).json(&body).send().await.unwrap(),
    };
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

async fn upload(app: &TestApp, who: Option<&TestWeb>, key: &str, body: Vec<u8>) -> (u16, Value) {
    let req = match who {
        Some(w) => app.web(w).request(Method::POST, "/v1/corpus/games", &[]),
        None => reqwest::Client::new().post(format!("{}/v1/corpus/games", app.url)),
    };
    let res = req.header("x-corpus-key", key).body(body).send().await.unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

async fn stored(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM corpus_games").fetch_one(&app.state.db).await.unwrap()
}

#[tokio::test]
async fn stores_once_and_dedups() {
    let app = app().await;
    let file = game(1);
    let k = key(&file);
    let (s, v) = keys(&app, None, std::slice::from_ref(&k)).await;
    assert_eq!(s, 200);
    assert_eq!(v, json!({ "have": [], "full": false, "upload": true }));
    assert_eq!(upload(&app, None, &k, file.clone()).await, (201, json!({ "status": "stored" })));
    assert_eq!(upload(&app, None, &k, file.clone()).await, (200, json!({ "status": "known" })));
    assert_eq!(keys(&app, None, std::slice::from_ref(&k)).await.1["have"], json!([k]));
    assert_eq!(stored(&app).await, 1);
    // What is kept: slpz of the anonymised game, frames intact, no name or code.
    let c = app.state.corpus.as_ref().unwrap();
    let back = from_slpz(&c.store.read(&k).await.unwrap()).unwrap();
    assert_eq!(replay::frames(&back).unwrap(), replay::frames(&file).unwrap());
    let text = String::from_utf8_lossy(&back);
    assert!(!text.contains("Alice") && !text.contains("ALIC") && !text.contains("uidbob"));
    assert!(replay::parse(&back).unwrap().online.iter().all(|o| o.code.is_empty() && o.display_name.is_empty()));
    // Signed out: no owner row.
    let owners: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM corpus_owners").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(owners, 0);
    // Bad keys are refused.
    assert_eq!(keys(&app, None, &["XYZ".into()]).await.0, 400);
    assert_eq!(keys(&app, None, &vec![k.clone(); 501]).await.0, 400);
}

#[tokio::test]
async fn wrong_key_refused() {
    let app = app().await;
    let (a, b) = (game(1), game(2));
    assert_eq!(upload(&app, None, &key(&b), a).await.1["code"], "key_mismatch");
    assert_eq!(upload(&app, None, "zz", b).await.1["code"], "bad_key");
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn filtered_game_refused() {
    let app = app().await;
    for file in [game_of(3, 1_000, false), game_of(4, 3_700, true), b"not a replay".to_vec()] {
        let k = if file.len() > 20 { key(&file) } else { "ab".repeat(32) };
        let (s, v) = upload(&app, None, &k, file).await;
        assert_eq!((s, v["code"].as_str()), (400, Some("filter")));
    }
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn opted_out_account_refused() {
    let app = app().await;
    let p = TestWeb::player("off");
    // The first call makes the account; then "Save my replays" goes off.
    assert_eq!(keys(&app, Some(&p), &[]).await.1["upload"], true);
    sqlx::query("UPDATE accounts SET save_replays = 0 WHERE sub = 'off'").execute(&app.state.db).await.unwrap();
    assert_eq!(keys(&app, Some(&p), &[]).await.1["upload"], false);
    let file = game(5);
    let (s, v) = upload(&app, Some(&p), &key(&file), file).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("opted_out")));
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn signed_in_upload_gets_owner_row() {
    let app = app().await;
    let (p, q) = (TestWeb::player("p"), TestWeb::player("q"));
    let file = game(6);
    let k = key(&file);
    assert_eq!(upload(&app, Some(&p), &k, file.clone()).await.0, 201);
    // The opponent sends the same game: known, and both may ask for its deletion.
    assert_eq!(upload(&app, Some(&q), &k, file).await.0, 200);
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT a.sub, o.key FROM corpus_owners o JOIN accounts a ON a.id = o.account_id ORDER BY a.sub",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    // Both own it (review M3), under its stored name, never the client's key (review M4).
    let sk = app.state.corpus.as_ref().unwrap().store.stored_key(&k);
    assert_ne!(sk, k);
    assert_eq!(rows, vec![("p".to_string(), sk.clone()), ("q".to_string(), sk)]);
}

#[tokio::test]
async fn oversize_body_refused() {
    let app = app().await;
    let (s, _) = upload(&app, None, &"ab".repeat(32), vec![0u8; 8 * 1024 * 1024 + 1]).await;
    assert_eq!(s, 413);
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn full_when_below_free_floor() {
    let app = app_with(1_000).await;
    let file = game(7);
    let k = key(&file);
    assert_eq!(keys(&app, None, std::slice::from_ref(&k)).await.1["full"], true);
    let (s, v) = upload(&app, None, &k, file).await;
    assert_eq!((s, v["code"].as_str()), (503, Some("full")));
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn off_without_a_dir() {
    let app = TestApp::spawn_identity(|_| {}).await;
    assert_eq!(keys(&app, None, &[]).await.0, 404);
    assert_eq!(upload(&app, None, &"ab".repeat(32), game(8)).await.0, 404);
}

/// An account with code `code` whose "Save my replays" is off (review H1).
async fn opted_out(app: &TestApp, sub: &str, code: &str) {
    sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at, save_replays, connect_code) VALUES (?, 1, 1, 0, ?)")
        .bind(sub)
        .bind(code)
        .execute(&app.state.db)
        .await
        .unwrap();
}

#[tokio::test]
async fn opponent_opted_out_refused() {
    let app = app().await;
    let p = TestWeb::player("alice");
    assert_eq!(keys(&app, Some(&p), &[]).await.1["upload"], true);
    // Bob (the opponent in every game here) has "Save my replays" off.
    opted_out(&app, "bob", "BOB#456").await;
    let file = game(6);
    let (s, v) = upload(&app, Some(&p), &key(&file), file).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("opted_out")));
    assert_eq!(stored(&app).await, 0);
}

#[tokio::test]
async fn signed_out_upload_of_opted_out_players_game_refused() {
    let app = app().await;
    // Alice is opted out through her ladder link; anyone signed out sends her game.
    opted_out(&app, "alice", "OTHR#1").await;
    let id: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = 'alice'").fetch_one(&app.state.db).await.unwrap();
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (?, 'ALIC#123', 1)")
        .bind(id)
        .execute(&app.state.db)
        .await
        .unwrap();
    let file = game(7);
    let (s, v) = upload(&app, None, &key(&file), file).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("opted_out")));
    assert_eq!(stored(&app).await, 0);
    // A game of two players who have not opted out still goes in.
    let other = SlpBuilder::new()
        .stage(31)
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human)
        .online(1, "Cy", "CYYY#1", "uidc")
        .online(2, "Di", "DIII#2", "uidd")
        .seed(8)
        .frame(0, 1, 4, 0.0)
        .frame(0, 2, 4, 0.0)
        .frame(3_700, 1, 4, 0.0)
        .frame(3_700, 2, 4, 0.0)
        .build();
    assert_eq!(upload(&app, None, &key(&other), other).await.0, 201);
}

async fn owners(app: &TestApp) -> Vec<(String, i64)> {
    sqlx::query_as("SELECT a.sub, COUNT(*) FROM corpus_owners o JOIN accounts a ON a.id = o.account_id GROUP BY a.sub ORDER BY a.sub")
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn second_uploader_owns_and_deletion_on_request() {
    let app = app().await;
    let (a, b) = (TestWeb::player("first"), TestWeb::player("second"));
    let (one, two) = (game(11), game(12));
    assert_eq!(upload(&app, Some(&a), &key(&one), one.clone()).await.0, 201);
    assert_eq!(upload(&app, Some(&a), &key(&two), two.clone()).await.0, 201);
    // The second player's copy of game one: known, and now theirs too.
    assert_eq!(upload(&app, Some(&b), &key(&one), one.clone()).await, (200, json!({ "status": "known" })));
    assert_eq!(owners(&app).await, [("first".to_string(), 2), ("second".to_string(), 1)]);
    // A known key with other bytes gives no ownership.
    let (s, v) = upload(&app, Some(&b), &key(&two), one.clone()).await;
    assert_eq!((s, v["code"].as_str()), (400, Some("key_mismatch")));
    // The first player asks for deletion: game two (theirs alone) goes, game one stays (the
    // second player owns it too).
    let res = app.web(&a).request(Method::DELETE, "/ladder/api/me/corpus", &[]).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "released": 2, "deleted": 1 }));
    assert_eq!(keys(&app, None, &[key(&one), key(&two)]).await.1["have"], json!([key(&one)]));
    let res = app.web(&b).request(Method::DELETE, "/ladder/api/me/corpus", &[]).send().await.unwrap();
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "released": 1, "deleted": 1 }));
    assert_eq!(stored(&app).await, 0);
    // Signed out: refused.
    let res = reqwest::Client::new().delete(format!("{}/ladder/api/me/corpus", app.url)).send().await.unwrap();
    assert_eq!(res.status().as_u16(), 401);
}

/// Review M5: an account's limits answer before its body is read (an oversize body gets 429, not
/// 413), and four uploads in flight per account.
#[tokio::test]
async fn account_limits_apply_before_the_body() {
    use autobracket_server::corpus::{Who, ACCOUNT_CONCURRENT};
    let app = app().await;
    let p = TestWeb::player("busy");
    keys(&app, Some(&p), &[]).await;
    let id: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = 'busy'").fetch_one(&app.state.db).await.unwrap();
    let c = app.state.corpus.as_ref().unwrap();
    let big = vec![0u8; 8 * 1024 * 1024 + 1];
    let held: Vec<_> = (0..ACCOUNT_CONCURRENT).map(|_| c.start(Who::Account(id)).unwrap()).collect();
    let (s, v) = upload(&app, Some(&p), &"ab".repeat(32), big.clone()).await;
    assert_eq!((s, v["code"].as_str()), (429, Some("rate")));
    drop(held);
    assert_eq!(upload(&app, Some(&p), &"ab".repeat(32), big.clone()).await.0, 413, "room again: the body is read");
    // The configured cap (`[corpus] daily_bytes_per_account`, 500 MB by default).
    assert!(c.take(Who::Account(id), c.cfg.daily_bytes_per_account, autobracket_server::db::now_unix()));
    let (s, v) = upload(&app, Some(&p), &"ab".repeat(32), big).await;
    assert_eq!((s, v["code"].as_str()), (429, Some("rate")));
    let file = game(21);
    assert_eq!(upload(&app, Some(&p), &key(&file), file).await.0, 429);
}

/// Review L1: the row keeps the bucket written into the file.
#[tokio::test]
async fn the_row_keeps_the_bucket() {
    let app = app().await;
    let file = game(31);
    assert_eq!(upload(&app, None, &key(&file), file).await.0, 201);
    let b: String = sqlx::query_scalar("SELECT bucket FROM corpus_games").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(b, "unknown");
}
