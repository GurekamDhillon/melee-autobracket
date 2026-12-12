//! The admin's skin review API.

use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::Method;
use serde_json::{json, Value};

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| cfg.ladder = Some(autobracket_server::ladder::LadderConfig { members_only: false, ..Default::default() })).await
}

async fn skin(app: &TestApp, n: i64, state: &str, reports: i64, character: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO skins (skin_key, sha256, nucleus_mod, nucleus_file, character, colour, title, author, page_url,
             state, reports, created_at, updated_at)
         VALUES (?, ?, 1, ?, ?, 0, ?, 'au', 'https://ssbmnucleus.net/post/1', ?, ?, ?, ?) RETURNING id",
    )
    .bind(format!("{n:064x}"))
    .bind(format!("{n:064x}"))
    .bind(n)
    .bind(character)
    .bind(format!("Skin {n}"))
    .bind(state)
    .bind(reports)
    .bind(n)
    .bind(n)
    .fetch_one(&app.state.db)
    .await
    .unwrap()
}

async fn admin_call(app: &TestApp, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let w = app.web(&TestWeb::admin("admin-1"));
    let mut r = w.request(method, path, &[]);
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

async fn version(app: &TestApp) -> i64 {
    let v: String = sqlx::query_scalar("SELECT v FROM skin_meta WHERE k = 'list_version'").fetch_one(&app.state.db).await.unwrap();
    v.parse().unwrap()
}

#[tokio::test]
async fn non_admin_403() {
    let app = app().await;
    let id = skin(&app, 1, "pending", 1, 12).await;
    let w = app.web(&TestWeb::player("p-1"));
    assert_eq!(w.get("/admin/api/skins").await.status(), 403);
    assert_eq!(w.post_json(&format!("/admin/api/skins/{id}/state"), &json!({"state": "approved"})).await.status(), 403);
    let r = w.request(Method::PUT, "/admin/api/skin-defaults/12/0", &[]).json(&json!({"skin_id": id})).send().await.unwrap();
    assert_eq!(r.status(), 403);
    assert_eq!(version(&app).await, 0);
}

#[tokio::test]
async fn list_orders_pending_by_reports() {
    let app = app().await;
    skin(&app, 1, "pending", 2, 12).await;
    skin(&app, 2, "pending", 9, 12).await;
    skin(&app, 3, "pending", 2, 12).await;
    skin(&app, 4, "approved", 50, 12).await;
    let v: Value = admin_call(&app, Method::GET, "/admin/api/skins", None).await.json().await.unwrap();
    let titles: Vec<&str> = v["skins"].as_array().unwrap().iter().map(|s| s["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Skin 2", "Skin 3", "Skin 1"], "most reported first, then newest; pending is the default filter");
    assert_eq!(v["next"], Value::Null);
    let s = &v["skins"][0];
    assert_eq!(s["short"], format!("sk1-{}", &format!("{:064x}", 2)[..16]));
    for k in ["id", "sha256", "nucleus_mod", "nucleus_file", "partner_file", "partner_sha256", "character", "colour",
              "title", "author", "page_url", "csp_url", "state", "seed", "reports", "players", "last_used_at", "portrait", "is_default"] {
        assert!(s.get(k).is_some(), "{k}");
    }
    let v: Value = admin_call(&app, Method::GET, "/admin/api/skins?state=approved", None).await.json().await.unwrap();
    assert_eq!(v["skins"].as_array().unwrap().len(), 1);
    assert_eq!(admin_call(&app, Method::GET, "/admin/api/skins?state=nope", None).await.status(), 400);
}

#[tokio::test]
async fn list_pages_by_fifty() {
    let app = app().await;
    for n in 1..=55 {
        skin(&app, n, "pending", 1, 12).await;
    }
    let v: Value = admin_call(&app, Method::GET, "/admin/api/skins", None).await.json().await.unwrap();
    assert_eq!(v["skins"].as_array().unwrap().len(), 50);
    let next = v["next"].as_i64().expect("a next page");
    let v: Value = admin_call(&app, Method::GET, &format!("/admin/api/skins?before={next}"), None).await.json().await.unwrap();
    assert_eq!(v["skins"].as_array().unwrap().len(), 5);
    assert_eq!(v["next"], Value::Null);
}

#[tokio::test]
async fn approve_and_reject_bump_the_version_only_when_the_approved_set_changes() {
    let app = app().await;
    let id = skin(&app, 1, "pending", 1, 12).await;
    let post = |s: &'static str| {
        let app = &app;
        async move {
            admin_call(app, Method::POST, &format!("/admin/api/skins/{id}/state"), Some(json!({"state": s, "note": "n"}))).await.status()
        }
    };
    assert_eq!(post("rejected").await, 204);
    assert_eq!(version(&app).await, 0, "pending to rejected changes nothing public");
    assert_eq!(post("approved").await, 204);
    assert_eq!(version(&app).await, 1);
    assert_eq!(post("approved").await, 204);
    assert_eq!(version(&app).await, 1, "approving an approved skin again is no change");
    assert_eq!(post("rejected").await, 204);
    assert_eq!(version(&app).await, 2);
    let (st, note, by): (String, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT state, note, reviewed_by FROM skins WHERE id = ?").bind(id).fetch_one(&app.state.db).await.unwrap();
    assert_eq!((st.as_str(), note.as_deref()), ("rejected", Some("n")));
    assert!(by.is_some());
    assert_eq!(admin_call(&app, Method::POST, "/admin/api/skins/999/state", Some(json!({"state": "approved"}))).await.status(), 404);
    assert_eq!(admin_call(&app, Method::POST, &format!("/admin/api/skins/{id}/state"), Some(json!({"state": "x"}))).await.status(), 400);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'skins.state'").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 4);
}

#[tokio::test]
async fn reject_clears_default() {
    let app = app().await;
    let id = skin(&app, 1, "approved", 1, 12).await;
    let put = |skin_id: i64| admin_call(&app, Method::PUT, "/admin/api/skin-defaults/12/0", Some(json!({"skin_id": skin_id})));
    assert_eq!(put(id).await.status(), 204);
    let v: Value = admin_call(&app, Method::GET, "/admin/api/skins?state=approved", None).await.json().await.unwrap();
    assert_eq!(v["skins"][0]["is_default"], true);
    assert_eq!(
        admin_call(&app, Method::POST, &format!("/admin/api/skins/{id}/state"), Some(json!({"state": "rejected"}))).await.status(),
        204
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_defaults").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn default_requires_approved() {
    let app = app().await;
    let pending = skin(&app, 1, "pending", 1, 12).await;
    let approved = skin(&app, 2, "approved", 1, 12).await;
    let other_char = skin(&app, 3, "approved", 1, 5).await;
    let put = |skin_id: i64| admin_call(&app, Method::PUT, "/admin/api/skin-defaults/12/0", Some(json!({"skin_id": skin_id})));
    let r = put(pending).await;
    assert_eq!(r.status(), 409);
    assert_eq!(r.json::<Value>().await.unwrap()["code"], "not_approved");
    assert_eq!(put(other_char).await.status(), 409, "a Bowser skin is not Peach's default");
    assert_eq!(put(999).await.status(), 404);
    assert_eq!(put(approved).await.status(), 204);
    let second = skin(&app, 4, "approved", 1, 12).await;
    assert_eq!(put(second).await.status(), 204, "a new default replaces the old one");
    let id: i64 = sqlx::query_scalar("SELECT skin_id FROM skin_defaults WHERE character = 12 AND colour = 0")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(id, second);
    assert_eq!(admin_call(&app, Method::DELETE, "/admin/api/skin-defaults/12/0", None).await.status(), 204);
    assert_eq!(admin_call(&app, Method::DELETE, "/admin/api/skin-defaults/12/0", None).await.status(), 204);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_defaults").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn meta_enriches_a_pending_row() {
    let app = app().await;
    let id = skin(&app, 1, "pending", 1, 12).await;
    let body = json!({"title": "Jessie", "author": "SSBM Textures", "page_url": "https://ssbmnucleus.net/post/12816/jessie",
                      "csp_url": "https://media.ssbmnucleus.net/x_csp.png"});
    let path = format!("/admin/api/skins/{id}/meta");
    assert_eq!(admin_call(&app, Method::POST, &path, Some(body)).await.status(), 204);
    let (t, a, c): (String, String, Option<String>) =
        sqlx::query_as("SELECT title, author, csp_url FROM skins WHERE id = ?").bind(id).fetch_one(&app.state.db).await.unwrap();
    assert_eq!((t.as_str(), a.as_str(), c.as_deref()), ("Jessie", "SSBM Textures", Some("https://media.ssbmnucleus.net/x_csp.png")));
    assert_eq!(version(&app).await, 0, "a pending row is not on the approved list");
    let bad = json!({"title": "x", "author": "y", "page_url": "javascript:alert(1)"});
    assert_eq!(admin_call(&app, Method::POST, &path, Some(bad)).await.status(), 400);
    // An approved skin's rename reaches clients through the list version.
    let ok = skin(&app, 2, "approved", 1, 12).await;
    let body = json!({"title": "Renamed", "author": "y", "page_url": "https://ssbmnucleus.net/post/2"});
    assert_eq!(admin_call(&app, Method::POST, &format!("/admin/api/skins/{ok}/meta"), Some(body)).await.status(), 204);
    assert_eq!(version(&app).await, 1);
}
