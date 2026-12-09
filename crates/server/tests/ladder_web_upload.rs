//! The website's replay upload (ladder/upload.rs `web_upload`): a set's player not on our client
//! drops their `.slp` on the set page. Same checks and rules as a signed upload, minus what the
//! signature adds: a web copy never vouches for the opponent's uid.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use reqwest::Method;
use serde_json::{json, Value};

const BF: u16 = 31;

/// A game between TEST#001 (port 1, uid-1) and TEST#002 (port 2, uid-2), won by `winner`.
fn game(n: u32, winner: u8) -> Vec<u8> {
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
        .build()
}

fn app_cfg(cfg: &mut autobracket_server::config::Config) {
    cfg.ladder = Some(LadderConfig { members_only: false, verify_sample_pct: 0, upload_max_bytes: 64 << 10, ..LadderConfig::default() });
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

/// sub-1 (TEST#001) and sub-2 (TEST#002) linked, paired and the set active. Returns its id.
async fn paired(app: &TestApp) -> i64 {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        assert_eq!(call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await.status(), 204);
        assert_eq!(call(app, sub, Method::POST, "/ladder/api/queue", None).await.status(), 204);
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
    let (id, st): (i64, String) = sqlx::query_as("SELECT id, state FROM ladder_sets ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(st, "active");
    id
}

async fn prove(app: &TestApp, code: &str, uid: &str) {
    sqlx::query("UPDATE ladder_links SET slippi_uid = ?, verified_at = 1 WHERE code = ?")
        .bind(uid)
        .bind(code)
        .execute(&app.state.db)
        .await
        .unwrap();
}

/// A web session's upload of `body` to set `set`.
async fn web_up(app: &TestApp, sub: &str, set: i64, body: Vec<u8>) -> (u16, Value) {
    let r = app
        .web(&TestWeb::player(sub))
        .request(Method::POST, &format!("/ladder/api/sets/{set}/replays"), &[])
        .header("content-type", "application/octet-stream")
        .body(body)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    (status, r.json().await.unwrap_or(Value::Null))
}

async fn uploads(app: &TestApp, set: i64) -> Vec<(i64, i64, i64, i64)> {
    sqlx::query_as("SELECT game_id, side, key_id, web FROM ladder_uploads WHERE set_id = ? ORDER BY id")
        .bind(set)
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_non_member_of_the_set_is_refused() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    // Signed in, linked, but not a player of this set.
    assert_eq!(call(&app, "sub-3", Method::POST, "/ladder/api/link", Some(json!({"code": "TEST#003"}))).await.status(), 204);
    let (st, body) = web_up(&app, "sub-3", set, game(1, 1)).await;
    assert_eq!(st, 409, "{body}");
    assert_eq!(body["code"], "not_in_set");
    // Signed out: no session at all.
    let r = reqwest::Client::new()
        .post(format!("{}/ladder/api/sets/{set}/replays", app.url))
        .body(game(1, 1))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // A cross-site form post (no CSRF header) is refused too.
    let r = app
        .web(&TestWeb::player("sub-1"))
        .request(Method::POST, &format!("/ladder/api/sets/{set}/replays"), &["x-ab-csrf"])
        .body(game(1, 1))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    assert!(uploads(&app, set).await.is_empty());
    // The set page offers the upload to the set's players only.
    let s: Value = app.web(&TestWeb::player("sub-1")).get(&format!("/ladder/api/sets/{set}")).await.json().await.unwrap();
    assert_eq!(s["upload"], true, "{s}");
    let s: Value = app.web(&TestWeb::player("sub-3")).get(&format!("/ladder/api/sets/{set}")).await.json().await.unwrap();
    assert_eq!(s["upload"], false, "{s}");
}

#[tokio::test]
async fn a_members_valid_upload_is_recorded_under_the_same_rules() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    let (st, body) = web_up(&app, "sub-1", set, game(1, 1)).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["set_id"], set);
    // A lone copy: pending until the other side agrees (or confirms, or the wait runs out).
    assert_eq!(body["state"], "pending", "{body}");
    assert_eq!(body["held"], false);
    let game_id = body["game_id"].as_i64().unwrap();
    assert_eq!(uploads(&app, set).await, vec![(game_id, 0, 0, 1)], "a web copy: key 0, web 1");
    // The opponent's own copy of the same game agrees: it counts at once.
    let (st, body) = web_up(&app, "sub-2", set, game(1, 1)).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["game_id"], game_id);
    assert_eq!(body["state"], "counted", "{body}");
    assert_eq!(body["set"]["wins"], json!([0, 1]), "from sub-2's side: sub-1 won");
    // Not this set's game (other players' codes): refused as a signed upload would be.
    let other = SlpBuilder::new()
        .stage(BF)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Someone", "ELSE#001", "uid-9")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-9", 7)
        .seed(7)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, 2, 40.0)
        .frame(4000, 2, 0, 90.0)
        .end(2, None)
        .build();
    let (st, body) = web_up(&app, "sub-1", set, other).await;
    assert_eq!((st, body["code"].as_str()), (422, Some("wrong_game")), "{body}");
    // Over the configured cap (64 KiB here), as the signed route.
    let (st, body) = web_up(&app, "sub-1", set, vec![0u8; (64 << 10) + 1]).await;
    assert_eq!((st, body["code"].as_str()), (413, Some("too_large")), "{body}");
    let (st, body) = web_up(&app, "sub-1", set, b"not a replay".to_vec()).await;
    assert_eq!((st, body["code"].as_str()), (422, Some("bad_replay")), "{body}");
}

#[tokio::test]
async fn a_uid_mismatch_is_refused() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let set = paired(&app).await;
    // TEST#001's proven uid is not the one in the replay.
    prove(&app, "TEST#001", "uid-other").await;
    let (st, body) = web_up(&app, "sub-1", set, game(1, 1)).await;
    assert_eq!(st, 403, "{body}");
    assert_eq!(body["code"], "uid_mismatch");
    // The opponent's upload of it names the same wrong uid for sub-1: refused as well.
    let (st, body) = web_up(&app, "sub-2", set, game(1, 1)).await;
    assert_eq!((st, body["code"].as_str()), (403, Some("uid_mismatch")), "{body}");
    assert!(uploads(&app, set).await.is_empty());
}

#[tokio::test]
async fn a_duplicate_upload_is_idempotent() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let set = paired(&app).await;
    prove(&app, "TEST#001", "uid-1").await;
    prove(&app, "TEST#002", "uid-2").await;
    let (st, first) = web_up(&app, "sub-1", set, game(1, 1)).await;
    assert_eq!(st, 200, "{first}");
    let (st, again) = web_up(&app, "sub-1", set, game(1, 1)).await;
    assert_eq!(st, 200, "{again}");
    assert_eq!(again["game_id"], first["game_id"]);
    assert_eq!(again["state"], first["state"]);
    assert_eq!(uploads(&app, set).await.len(), 1, "one copy kept");
    let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(games, 1);
}

/// No new trust: with neither uid proven, web copies are held, and two of them (the file's word
/// for each other) never vouch: nothing counts and no uid becomes proven.
#[tokio::test]
async fn web_copies_of_unproven_players_are_held_and_never_vouch() {
    let app = TestApp::spawn_identity(app_cfg).await;
    let set = paired(&app).await;
    let (st, body) = web_up(&app, "sub-1", set, game(1, 1)).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["held"], true, "{body}");
    let (st, body) = web_up(&app, "sub-2", set, game(1, 1)).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(body["state"], "pending", "{body}");
    let (state, held): (String, i64) = sqlx::query_as("SELECT state, held FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!((state.as_str(), held), ("pending", 1));
    let proven: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_links WHERE slippi_uid IS NOT NULL")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(proven, 0);
}
