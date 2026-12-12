//! Skins registry: the tables, the `skin_public` setting's default and the seed list.

use autobracket_server::skins::seed::{self, SeedRow};
use autobracket_server::testkit::TestApp;
use serde_json::json;

const SHA: &str = "08f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";
const SHA2: &str = "18f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";

fn row(sha: &str, title: &str) -> serde_json::Value {
    json!({"nucleus_mod": 12816, "nucleus_file": 7271, "sha256": sha, "partner_sha256": null,
           "character": 12, "colour": 0, "title": title, "author": "SSBM Textures",
           "page_url": "https://ssbmnucleus.net/post/12816/jessie-princess-peach",
           "csp_url": "https://media.ssbmnucleus.net/posts/2020/08/post_12816/x_csp.png"})
}

fn rows(v: serde_json::Value) -> Vec<SeedRow> {
    serde_json::from_value(v).unwrap()
}

async fn version(app: &TestApp) -> String {
    sqlx::query_scalar("SELECT v FROM skin_meta WHERE k = 'list_version'").fetch_one(&app.state.db).await.unwrap()
}

#[tokio::test]
async fn migration_adds_tables_and_default_off() {
    let app = TestApp::spawn(|_| {}).await;
    sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES ('s1', 1, 1)")
        .execute(&app.state.db)
        .await
        .unwrap();
    let on: i64 = sqlx::query_scalar("SELECT skin_public FROM accounts WHERE sub = 's1'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(on, 0, "Public skin is Off until the player turns it on");
    for sql in [
        "SELECT COUNT(*) FROM skins",
        "SELECT COUNT(*) FROM skin_defaults",
        "SELECT COUNT(*) FROM skin_reports",
        "SELECT COUNT(*) FROM skin_meta",
    ] {
        let n: i64 = sqlx::query_scalar(sql).fetch_one(&app.state.db).await.unwrap();
        assert!(n >= 0);
    }
    assert_eq!(version(&app).await, "0");
}

#[tokio::test]
async fn seed_is_idempotent_and_bumps_version_once_per_change() {
    let app = TestApp::spawn(|_| {}).await;
    let db = &app.state.db;
    let list = rows(json!([row(SHA, "Jessie"), row(SHA2, "Jessie 2")]));
    let out = seed::apply(db, &list, 0).await.unwrap();
    assert_eq!((out.inserted, out.updated, out.unchanged), (2, 0, 0));
    assert_eq!(version(&app).await, "1", "one bump per run, not per row");
    let out = seed::apply(db, &list, 0).await.unwrap();
    assert_eq!((out.inserted, out.updated, out.unchanged), (0, 0, 2));
    assert_eq!(version(&app).await, "1", "an unchanged run does not bump");
    let list = rows(json!([row(SHA, "Jessie, renamed"), row(SHA2, "Jessie 2")]));
    let out = seed::apply(db, &list, 0).await.unwrap();
    assert_eq!((out.inserted, out.updated, out.unchanged), (0, 1, 1));
    assert_eq!(version(&app).await, "2");
    let (state, seed_flag, title): (String, i64, String) =
        sqlx::query_as("SELECT state, seed, title FROM skins WHERE sha256 = ?").bind(SHA).fetch_one(db).await.unwrap();
    assert_eq!((state.as_str(), seed_flag, title.as_str()), ("approved", 1, "Jessie, renamed"));
}

#[tokio::test]
async fn seed_reads_a_file() {
    let app = TestApp::spawn(|_| {}).await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("seed.json");
    std::fs::write(&file, json!([row(SHA, "Jessie")]).to_string()).unwrap();
    let out = seed::run(&app.state.db, &file, 0).await.unwrap();
    assert_eq!(out.inserted, 1);
}

#[tokio::test]
async fn seed_rejects_bad_hash_length() {
    let app = TestApp::spawn(|_| {}).await;
    let list = rows(json!([row(SHA, "ok"), row("08f1", "short")]));
    let err = seed::apply(&app.state.db, &list, 0).await.unwrap_err();
    assert!(err.contains("row 1") && err.contains("sha256"), "{err}");
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skins").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0, "nothing is written when one row is bad");
}

#[tokio::test]
async fn seed_enforces_the_partner_contract() {
    let app = TestApp::spawn(|_| {}).await;
    let db = &app.state.db;
    // Popo (14) needs a partner; Fox (2) takes none; both fields or neither.
    let mut popo = row(SHA, "Popo");
    popo["character"] = json!(14);
    assert!(seed::apply(db, &rows(json!([popo.clone()])), 0).await.is_err());
    popo["partner_file"] = json!(7272);
    assert!(seed::apply(db, &rows(json!([popo.clone()])), 0).await.is_err(), "file without hash");
    popo["partner_sha256"] = json!(SHA2);
    seed::apply(db, &rows(json!([popo.clone()])), 0).await.unwrap();
    let mut fox = row(SHA2, "Fox");
    fox["character"] = json!(2);
    fox["partner_file"] = json!(1);
    fox["partner_sha256"] = json!(SHA);
    assert!(seed::apply(db, &rows(json!([fox])), 0).await.is_err(), "a partner on Fox");
    // The same main file with another partner is its own skin.
    let mut other = popo.clone();
    other["partner_sha256"] = json!(SHA);
    other["partner_file"] = json!(7273);
    seed::apply(db, &rows(json!([other])), 0).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skins").fetch_one(db).await.unwrap();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn seed_corrects_client_partner_file_and_slot() {
    let app = TestApp::spawn(|_| {}).await;
    let db = &app.state.db;
    let mut authoritative = row(SHA, "Popo");
    authoritative["character"] = json!(14);
    authoritative["partner_file"] = json!(7272);
    authoritative["partner_sha256"] = json!(SHA2);
    let list = rows(json!([authoritative]));
    let key = autobracket_server::skins::skin_key(SHA, Some(SHA2));
    // A client registered this identity first, with wrong slot and partner metadata.
    sqlx::query("INSERT INTO skins (skin_key, sha256, partner_sha256, partner_file, nucleus_mod, nucleus_file, character, colour, title, author, page_url, state, created_at, updated_at) VALUES (?, ?, ?, 999, 12816, 7271, 18, 3, 'client', '', '', 'pending', 1, 1)")
        .bind(key).bind(SHA).bind(SHA2).execute(db).await.unwrap();
    assert_eq!(seed::apply(db, &list, 0).await.unwrap().updated, 1);
    let slot: (i64, i64, Option<i64>) = sqlx::query_as("SELECT character, colour, partner_file FROM skins")
        .fetch_one(db).await.unwrap();
    assert_eq!(slot, (14, 0, Some(7272)));
    // Each field alone must also defeat the unchanged fast path.
    for sql in ["UPDATE skins SET character = 18", "UPDATE skins SET colour = 3", "UPDATE skins SET partner_file = 999"] {
        sqlx::query(sql).execute(db).await.unwrap();
        assert_eq!(seed::apply(db, &list, 0).await.unwrap().updated, 1);
    }
    assert_eq!(seed::apply(db, &list, 0).await.unwrap().unchanged, 1);
}
