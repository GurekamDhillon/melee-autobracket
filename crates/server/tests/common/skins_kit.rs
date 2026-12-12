//! Shared by the skins tests: a ladder set between two linked players, game-token calls, a
//! two-player replay and the skin report body.
#![allow(dead_code)]

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use reqwest::Method;
use serde_json::{json, Value};

pub const SHA: &str = "08f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";
pub const SHA2: &str = "18f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";
pub const SHA3: &str = "28f1967e63c6ce97775ede11a8cf072ab6f55e3f7fec39d332b2f98912a96062";

pub fn ladder_cfg() -> LadderConfig {
    LadderConfig { members_only: false, verify_sample_pct: 0, ..LadderConfig::default() }
}

pub async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await
}

pub fn bearer(app: &TestApp, sub: &str) -> String {
    let now = now_unix();
    let jwt = app.sign_id_token(
        "t1",
        &json!({"iss": TEST_ISSUER, "aud": [TEST_NATIVE_CLIENT_ID], "sub": sub, "iat": now, "exp": now + 3600}),
    );
    format!("Bearer {jwt}")
}

pub async fn call(app: &TestApp, sub: &str, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let mut r = reqwest::Client::new().request(method, format!("{}{path}", app.url)).header("authorization", bearer(app, sub));
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

/// sub-1 (TEST#001, side a, port 1) and sub-2 (TEST#002, side b, port 2) in an active ladder set.
/// Returns (set id, account a, account b).
pub async fn active_set(app: &TestApp) -> (i64, i64, i64) {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
        let r = call(app, sub, Method::POST, "/ladder/api/queue", None).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    }
    sqlx::query("UPDATE ladder_queue SET web = 0").execute(&app.state.db).await.unwrap();
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let rows: Vec<(i64, i64)> =
        sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'").fetch_all(&app.state.db).await.unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
    sqlx::query_as("SELECT id, a, b FROM ladder_sets WHERE state = 'active' ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

/// Which sub is account `acc` (sub-1 is side a).
pub fn sub_of(set: (i64, i64, i64), acc: i64) -> &'static str {
    if acc == set.1 { "sub-1" } else { "sub-2" }
}

/// The game key of `game()`'s files.
pub fn key_of(n: u32) -> String {
    format!("m:mode.direct-7#{n}:{n:08x}")
}

/// Game `n` between TEST#001 (port 1, Falco) and TEST#002 (port 2, Fox), won by port 2.
pub fn game(n: u32) -> Vec<u8> {
    SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-7", n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, 0, 40.0)
        .frame(4000, 2, 3, 90.0)
        .end(2, None)
        .build()
}

pub fn bc(id: &str, code: &str, uid: &str) -> Broadcast {
    Broadcast { id: id.into(), name: code.into(), broadcaster: Broadcaster { name: code.into(), uid: uid.into() } }
}

/// Both players' streams deliver game `n` (the second makes it counted).
pub async fn ingest_game(app: &TestApp, n: u32) -> i64 {
    let g = game(n);
    let now = now_unix();
    let mut id = 0;
    for b in [bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2")] {
        if let ladder::IngestOutcome::Recorded { game_id, .. } = ladder::ingest(&app.state, Some(&b), &g, now).await.unwrap() {
            id = game_id;
        }
    }
    assert!(id > 0);
    id
}

pub fn body(set: i64, n: u32, port: i64, sha: &str) -> Value {
    json!({
        "v": 1, "set_id": set, "game_no": n, "game_key": key_of(n), "port": port,
        "character": if port == 1 { 20 } else { 2 }, "colour": 0,
        "skin": {"nucleus_mod": 12816, "nucleus_file": 7271, "sha256": sha, "partner_file": null, "partner_sha256": null}
    })
}

pub async fn report(app: &TestApp, sub: &str, b: Value) -> reqwest::Response {
    call(app, sub, Method::POST, "/ladder/api/skins/report", Some(b)).await
}

pub async fn approve(app: &TestApp, sha: &str) {
    sqlx::query("UPDATE skins SET state = 'approved', title = 'Jessie', author = 'SSBM Textures', page_url = 'https://ssbmnucleus.net/post/1' WHERE sha256 = ?")
        .bind(sha)
        .execute(&app.state.db)
        .await
        .unwrap();
}

pub async fn skin_public(app: &TestApp, acc: i64, on: bool) {
    sqlx::query("UPDATE accounts SET skin_public = ? WHERE id = ?")
        .bind(i64::from(on))
        .bind(acc)
        .execute(&app.state.db)
        .await
        .unwrap();
}
