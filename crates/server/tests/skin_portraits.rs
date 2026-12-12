//! The portrait job queue for the box, and serving skin art behind approval and config.

use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const CAPS: [&str; 2] = ["blender-3.5.1", "csproject"];

async fn app(public: bool) -> TestApp {
    TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(autobracket_server::ladder::LadderConfig { members_only: false, ..Default::default() });
        cfg.skins.portraits_public = public;
    })
    .await
}

async fn skin(app: &TestApp, n: i64, state: &str) -> (i64, String) {
    let key = format!("{n:064x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO skins (skin_key, sha256, nucleus_mod, nucleus_file, character, colour, title, author, page_url,
             state, created_at, updated_at)
         VALUES (?, ?, 1, ?, 12, 0, 'Jessie', 'au', 'https://ssbmnucleus.net/post/1', ?, 1, 1) RETURNING id",
    )
    .bind(&key)
    .bind(&key)
    .bind(n)
    .bind(state)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    (id, key)
}

async fn worker_key(app: &TestApp) -> String {
    let res = app.as_to().post_json("/v1/admin/clips/keys", &json!({ "label": "box" })).await;
    assert_eq!(res.status(), 200);
    res.json::<Value>().await.unwrap()["key"].as_str().unwrap().to_owned()
}

async fn post(app: &TestApp, path: &str, key: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{}{path}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .json(&body)
        .send()
        .await
        .unwrap()
}

/// A PNG's signature and IHDR for `w` x `h` (the server reads the size from it).
fn png(w: u32, h: u32, fill: u8) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend(13u32.to_be_bytes());
    b.extend(b"IHDR");
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 6, 0, 0, 0]);
    b.extend([0, 0, 0, 0]);
    b.extend(std::iter::repeat_n(fill, 32));
    b
}

async fn put(app: &TestApp, key: &str, job: i64, kind: &str, body: Vec<u8>, sha: Option<String>) -> reqwest::Response {
    let sha = sha.unwrap_or_else(|| hex::encode(Sha256::digest(&body)));
    reqwest::Client::new()
        .put(format!("{}/v1/skins/portraits/{job}/{kind}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .header("x-clip-sha256", sha)
        .body(body)
        .send()
        .await
        .unwrap()
}

async fn claim(app: &TestApp, key: &str, caps: &[&str]) -> Vec<Value> {
    let r = post(app, "/v1/skins/portraits/claim", key, json!({"caps": caps, "slots": 1})).await;
    assert_eq!(r.status(), 200, "{}", r.text().await.unwrap());
    r.json::<Value>().await.unwrap()["jobs"].as_array().unwrap().clone()
}

async fn approve(app: &TestApp, id: i64) {
    let r = app
        .web(&TestWeb::admin("admin-1"))
        .post_json(&format!("/admin/api/skins/{id}/state"), &json!({"state": "approved"}))
        .await;
    assert_eq!(r.status(), 204);
}

async fn art(app: &TestApp, key: &str, file: &str) -> reqwest::Response {
    reqwest::get(format!("{}/art/skin/{key}/{file}", app.url)).await.unwrap()
}

#[tokio::test]
async fn approve_bumps_version_and_queues_portrait() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_portrait_jobs").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0, "a pending skin has no job");
    approve(&app, id).await;
    let (st, v): (String, String) = sqlx::query_as(
        "SELECT j.state, (SELECT v FROM skin_meta WHERE k = 'list_version') FROM skin_portrait_jobs j WHERE j.skin_id = ?",
    )
    .bind(id)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!((st.as_str(), v.as_str()), ("queued", "1"));
    approve(&app, id).await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_portrait_jobs").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 1, "approving again does not queue a second job");
}

#[tokio::test]
async fn claim_needs_caps() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    assert!(claim(&app, &key, &[]).await.is_empty());
    assert!(claim(&app, &key, &["csproject"]).await.is_empty(), "no Blender");
    assert!(claim(&app, &key, &["blender-3.5.1"]).await.is_empty(), "no CSProject");
    let jobs = claim(&app, &key, &CAPS).await;
    assert_eq!(jobs.len(), 1);
    let j = &jobs[0];
    assert_eq!(j["job_kind"], "portrait");
    assert_eq!((j["lease_secs"].as_i64(), j["heartbeat_secs"].as_i64()), (Some(600), Some(60)));
    assert_eq!(j["skin"]["nucleus_mod"], 1);
    for k in ["sha256", "partner_sha256", "partner_file", "nucleus_file", "character", "colour"] {
        assert!(j["skin"].get(k).is_some(), "{k}");
    }
    assert!(claim(&app, &key, &CAPS).await.is_empty(), "the slot is taken");
    // No key, no jobs.
    let r = reqwest::Client::new().post(format!("{}/v1/skins/portraits/claim", app.url)).json(&json!({"caps": CAPS})).send().await.unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn rejected_skins_are_not_handed_out() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    sqlx::query("UPDATE skins SET state = 'rejected' WHERE id = ?").bind(id).execute(&app.state.db).await.unwrap();
    let key = worker_key(&app).await;
    assert!(claim(&app, &key, &CAPS).await.is_empty());
}

#[tokio::test]
async fn upload_wrong_size_400() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    let job = claim(&app, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    assert_eq!(put(&app, &key, job, "css", png(24, 24, 1), None).await.status(), 400, "a stock-sized css");
    assert_eq!(put(&app, &key, job, "stock", png(136, 188, 1), None).await.status(), 400, "a css-sized stock");
    assert_eq!(put(&app, &key, job, "css", b"not a png at all, not at all".to_vec(), None).await.status(), 400);
    assert_eq!(put(&app, &key, job, "css", png(136, 188, 1), Some("00".repeat(32))).await.status(), 400, "wrong hash");
    assert_eq!(put(&app, &key, job, "banner", png(136, 188, 1), None).await.status(), 404);
    // A worker that does not hold the lease cannot store anything.
    let other = worker_key(&app).await;
    assert_eq!(put(&app, &other, job, "css", png(136, 188, 1), None).await.status(), 409);
}

#[tokio::test]
async fn ready_after_both_uploads() {
    let app = app(true).await;
    let (id, skin_key) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    let job = claim(&app, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    let hb = post(&app, "/v1/skins/portraits/heartbeat", &key, json!({"jobs": [job, 999]})).await;
    assert_eq!(hb.json::<Value>().await.unwrap(), json!({"held": [job], "lost": [999]}));
    let state = || async {
        sqlx::query_scalar::<_, String>("SELECT state FROM skin_portrait_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap()
    };
    assert_eq!(put(&app, &key, job, "css", png(136, 188, 7), None).await.status(), 204);
    assert_eq!(state().await, "rendering", "one picture is not enough");
    assert_eq!(art(&app, &skin_key, "css.png").await.status(), 404, "not ready: nothing is served");
    assert_eq!(put(&app, &key, job, "stock", png(24, 24, 9), None).await.status(), 204);
    assert_eq!(state().await, "ready");
    let r = art(&app, &skin_key, "css.png").await;
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "image/png");
    let etag = r.headers()["etag"].to_str().unwrap().to_owned();
    assert_eq!(r.bytes().await.unwrap().to_vec(), png(136, 188, 7));
    assert_eq!(art(&app, &skin_key, "stock.png").await.bytes().await.unwrap().to_vec(), png(24, 24, 9));
    let r = reqwest::Client::new().get(format!("{}/art/skin/{skin_key}/css.png", app.url)).header("if-none-match", etag).send().await.unwrap();
    assert_eq!(r.status(), 304);
    // The pages' skin object points at the portrait now.
    let ready: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_portrait_jobs WHERE state = 'ready'").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(ready, 1);
    // The admin list shows the render.
    let v: Value = app.web(&TestWeb::admin("admin-1")).get("/admin/api/skins?state=approved").await.json().await.unwrap();
    assert_eq!(v["skins"][0]["portrait"]["state"], "ready");
    let css = v["skins"][0]["portrait"]["css"].as_str().unwrap().to_owned();
    let r = app.web(&TestWeb::admin("admin-1")).get(&css).await;
    assert_eq!(r.status(), 200);
    assert_eq!(app.web(&TestWeb::player("p")).get(&css).await.status(), 403);
}

#[tokio::test]
async fn art_404_until_public_and_approved() {
    let private = app(false).await;
    let (id, skin_key) = skin(&private, 1, "pending").await;
    approve(&private, id).await;
    let key = worker_key(&private).await;
    let job = claim(&private, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    put(&private, &key, job, "css", png(136, 188, 7), None).await;
    put(&private, &key, job, "stock", png(24, 24, 9), None).await;
    assert_eq!(art(&private, &skin_key, "css.png").await.status(), 404, "portraits_public is off");
    // The admin still sees it.
    let r = private.web(&TestWeb::admin("admin-1")).get(&format!("/admin/api/skins/{id}/portrait/css.png")).await;
    assert_eq!(r.status(), 200);
    // Shape checks: nothing else under /art/skin is served.
    assert_eq!(art(&private, "../x", "css.png").await.status(), 404);
    assert_eq!(art(&private, &skin_key, "dat.png").await.status(), 404);
}

#[tokio::test]
async fn art_404_after_reject() {
    let app = app(true).await;
    let (id, skin_key) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    let job = claim(&app, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    put(&app, &key, job, "css", png(136, 188, 7), None).await;
    put(&app, &key, job, "stock", png(24, 24, 9), None).await;
    assert_eq!(art(&app, &skin_key, "css.png").await.status(), 200);
    let r = app.web(&TestWeb::admin("admin-1")).post_json(&format!("/admin/api/skins/{id}/state"), &json!({"state": "rejected"})).await;
    assert_eq!(r.status(), 204);
    assert_eq!(art(&app, &skin_key, "css.png").await.status(), 404);
    assert_eq!(art(&app, &skin_key, "stock.png").await.status(), 404);
    // Pending is no better than rejected.
    let r = app.web(&TestWeb::admin("admin-1")).post_json(&format!("/admin/api/skins/{id}/state"), &json!({"state": "pending"})).await;
    assert_eq!(r.status(), 204);
    assert_eq!(art(&app, &skin_key, "css.png").await.status(), 404);
    let _ = Method::GET;
}

#[tokio::test]
async fn mesh_tier_fail_is_terminal() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    let job = claim(&app, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    let r = post(&app, &format!("/v1/skins/portraits/{job}/fail"), &key, json!({"reason": "mesh_tier"})).await;
    assert_eq!(r.status(), 204);
    let (st, why): (String, Option<String>) =
        sqlx::query_as("SELECT state, reason FROM skin_portrait_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!((st.as_str(), why.as_deref()), ("none", Some("mesh_tier")));
    assert!(claim(&app, &key, &CAPS).await.is_empty(), "no retry");
    // Approving it again does not bring it back either.
    approve(&app, id).await;
    assert!(claim(&app, &key, &CAPS).await.is_empty());
}

#[tokio::test]
async fn other_failures_retry_then_give_up() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let key = worker_key(&app).await;
    for round in 1..=3 {
        let jobs = claim(&app, &key, &CAPS).await;
        assert_eq!(jobs.len(), 1, "round {round}");
        let job = jobs[0]["job"].as_i64().unwrap();
        let r = post(&app, &format!("/v1/skins/portraits/{job}/fail"), &key, json!({"reason": "blender_crash"})).await;
        assert_eq!(r.status(), 204);
    }
    assert!(claim(&app, &key, &CAPS).await.is_empty(), "three attempts, then none");
    let (st, why): (String, Option<String>) = sqlx::query_as("SELECT state, reason FROM skin_portrait_jobs").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((st.as_str(), why.as_deref()), ("none", Some("failed")));
    // Re-approving (an admin looked again) queues it afresh.
    sqlx::query("UPDATE skins SET state = 'pending'").execute(&app.state.db).await.unwrap();
    approve(&app, id).await;
    assert_eq!(claim(&app, &key, &CAPS).await.len(), 1);
}

#[tokio::test]
async fn an_expired_lease_is_taken_over() {
    let app = app(false).await;
    let (id, _) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let (k1, k2) = (worker_key(&app).await, worker_key(&app).await);
    let job = claim(&app, &k1, &CAPS).await[0]["job"].as_i64().unwrap();
    assert!(claim(&app, &k2, &CAPS).await.is_empty(), "leased");
    sqlx::query("UPDATE skin_portrait_jobs SET claimed_at = claimed_at - 601").execute(&app.state.db).await.unwrap();
    let again = claim(&app, &k2, &CAPS).await;
    assert_eq!(again[0]["job"].as_i64(), Some(job));
    assert_eq!(put(&app, &k1, job, "css", png(136, 188, 1), None).await.status(), 409, "the first worker lost it");
}

#[tokio::test]
async fn the_skin_object_points_at_the_portrait_only_when_public_and_ready() {
    use autobracket_server::skins::{self, routes::skin_json, rules::Shown, SkinRow};
    let app = app(true).await;
    let (id, skin_key) = skin(&app, 1, "pending").await;
    sqlx::query("UPDATE skins SET csp_url = 'https://media.ssbmnucleus.net/x_csp.png' WHERE id = ?").bind(id).execute(&app.state.db).await.unwrap();
    approve(&app, id).await;
    let load = || async {
        let mut conn = app.state.db.acquire().await.unwrap();
        let r: SkinRow = sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT {} FROM skins s WHERE s.id = ?", skins::cols("s"))))
            .bind(id)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        r
    };
    let before = skin_json(&Shown::Default(load().await), true);
    assert_eq!(before["art"]["css"], "https://media.ssbmnucleus.net/x_csp.png", "the Nucleus preview until a portrait exists");
    assert_eq!(before["art"]["stock"], Value::Null);
    let key = worker_key(&app).await;
    let job = claim(&app, &key, &CAPS).await[0]["job"].as_i64().unwrap();
    put(&app, &key, job, "css", png(136, 188, 7), None).await;
    put(&app, &key, job, "stock", png(24, 24, 9), None).await;
    let ready = load().await;
    assert!(ready.portrait_ready);
    let after = skin_json(&Shown::Default(ready.clone()), true);
    assert_eq!(after["art"]["css"], format!("/art/skin/{skin_key}/css.png"));
    assert_eq!(after["art"]["stock"], format!("/art/skin/{skin_key}/stock.png"));
    let hidden = skin_json(&Shown::Default(ready), false);
    assert_eq!(hidden["art"]["css"], "https://media.ssbmnucleus.net/x_csp.png", "portraits_public off");
}

#[tokio::test]
async fn stale_upload_after_reclaim_preserves_winners_file() {
    let app = app(true).await;
    let (id, skin_key) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let (old, winner) = (worker_key(&app).await, worker_key(&app).await);
    let job = claim(&app, &old, &CAPS).await[0]["job"].as_i64().unwrap();
    sqlx::query("UPDATE skin_portrait_jobs SET claimed_at = claimed_at - 601 WHERE id = ?")
        .bind(job).execute(&app.state.db).await.unwrap();
    assert_eq!(claim(&app, &winner, &CAPS).await[0]["job"], job);
    let css = png(136, 188, 7);
    assert_eq!(put(&app, &winner, job, "css", css.clone(), None).await.status(), 204);
    assert_eq!(put(&app, &winner, job, "stock", png(24, 24, 8), None).await.status(), 204);
    assert_eq!(put(&app, &old, job, "css", png(136, 188, 99), None).await.status(), 409);
    assert_eq!(art(&app, &skin_key, "css.png").await.bytes().await.unwrap().as_ref(), css.as_slice());
}

#[tokio::test]
async fn portrait_lease_is_rechecked_after_staging_before_rename() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use std::time::Duration;
    let app = app(true).await;
    let (id, skin_key) = skin(&app, 1, "pending").await;
    approve(&app, id).await;
    let old = worker_key(&app).await;
    let winner = worker_key(&app).await;
    let job = claim(&app, &old, &CAPS).await[0]["job"].as_i64().unwrap();
    let winner_id: i64 = sqlx::query_scalar("SELECT id FROM clip_worker_keys WHERE key_sha256 = ?")
        .bind(hex::encode(Sha256::digest(winner.as_bytes()))).fetch_one(&app.state.db).await.unwrap();
    sqlx::query("UPDATE clip_worker_keys SET last_used_at = 0").execute(&app.state.db).await.unwrap();
    let stale = png(136, 188, 99);
    // Authenticate first, but hold back the body so the test can take the write lock.
    let mut socket = tokio::net::TcpStream::connect(app.url.strip_prefix("http://").unwrap()).await.unwrap();
    let request = format!("PUT /v1/skins/portraits/{job}/css HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {old}\r\nX-Clip-Sha256: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        hex::encode(Sha256::digest(&stale)), stale.len());
    socket.write_all(request.as_bytes()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let used: i64 = sqlx::query_scalar("SELECT MAX(COALESCE(last_used_at, 0)) FROM clip_worker_keys")
                .fetch_one(&app.state.db).await.unwrap();
            if used > 0 { break; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    let mut tx = autobracket_server::db::begin_write(&app.state.db).await.unwrap();
    // Stage a reclaim and the winner's file while readers still see the old lease in WAL.
    let css = png(136, 188, 7);
    let dir = app.state.cfg.skin_portrait_dir().join(&skin_key);
    tokio::fs::create_dir_all(&dir).await.unwrap();
    tokio::fs::write(dir.join("css.png"), &css).await.unwrap();
    sqlx::query("UPDATE skin_portrait_jobs SET claimed_by = ?, css_sha256 = ? WHERE id = ?")
        .bind(winner_id).bind(hex::encode(Sha256::digest(&css))).bind(job).execute(&mut *tx).await.unwrap();
    socket.write_all(&stale).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let staged = std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().path().extension().is_some_and(|e| e == "tmp"));
            let overwritten = std::fs::read(dir.join("css.png")).unwrap() != css;
            if staged || overwritten { break; }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }).await.unwrap();
    tx.commit().await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut response)).await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 409"));
    assert_eq!(std::fs::read(dir.join("css.png")).unwrap(), css);
    assert!(!std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().path().extension().is_some_and(|e| e == "tmp")));
    let saved: String = sqlx::query_scalar("SELECT css_sha256 FROM skin_portrait_jobs WHERE id = ?")
        .bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(saved, hex::encode(Sha256::digest(&css)));
}
