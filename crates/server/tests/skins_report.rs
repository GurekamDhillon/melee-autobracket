//! The client's skin report, and linking reports to ingested games only for the reporter's port.

#[path = "common/skins_kit.rs"]
mod kit;

use kit::*;
use serde_json::{json, Value};

async fn count(app: &autobracket_server::testkit::TestApp, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&app.state.db).await.unwrap()
}

#[tokio::test]
async fn report_creates_pending_and_row() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    let r = report(&app, "sub-1", body(set, 1, 1, SHA)).await;
    assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    let (state, reports, title, partner): (String, i64, String, Option<String>) =
        sqlx::query_as("SELECT state, reports, title, partner_sha256 FROM skins WHERE sha256 = ?")
            .bind(SHA)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!((state.as_str(), reports, title.as_str(), partner), ("pending", 1, "Nucleus 12816/7271", None));
    let (port, verified, game): (i64, i64, Option<i64>) =
        sqlx::query_as("SELECT port, verified, game_id FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((port, verified, game), (1, 0, None));
}

#[tokio::test]
async fn report_known_approved_no_new_skin() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 204);
    approve(&app, SHA).await;
    assert_eq!(report(&app, "sub-1", body(set, 2, 1, SHA)).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skins").await, 1);
    assert_eq!(count(&app, "SELECT reports FROM skins").await, 2);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports").await, 2);
    // The state is the admin's: a report never changes it.
    let st: String = sqlx::query_scalar("SELECT state FROM skins").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(st, "approved");
}

#[tokio::test]
async fn report_for_foreign_set_is_403() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    // A third account is in no set.
    let r = report(&app, "sub-3", body(set, 1, 1, SHA)).await;
    assert_eq!(r.status(), 403);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["code"], "not_your_set");
    assert_eq!(report(&app, "sub-1", body(set + 99, 1, 1, SHA)).await.status(), 403, "no such set");
    sqlx::query("UPDATE ladder_sets SET state = 'done' WHERE id = ?").bind(set).execute(&app.state.db).await.unwrap();
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 403, "set not active");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skins").await, 0, "nothing was created");
}

#[tokio::test]
async fn same_nucleus_file_new_hash_is_new_pending() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 204);
    approve(&app, SHA).await;
    // The author re-uploaded file 7271: same ids, new bytes.
    assert_eq!(report(&app, "sub-1", body(set, 2, 1, SHA2)).await.status(), 204);
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT sha256, state FROM skins ORDER BY id")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(rows, vec![(SHA.to_owned(), "approved".to_owned()), (SHA2.to_owned(), "pending".to_owned())]);
}

#[tokio::test]
async fn report_rate_limits() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    for n in 1..=10u32 {
        assert_eq!(report(&app, "sub-1", body(set, n, 1, SHA)).await.status(), 204, "report {n}");
    }
    let r = report(&app, "sub-1", body(set, 11, 1, SHA)).await;
    assert_eq!(r.status(), 429);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["code"], "rate");
    // The other player has their own allowance.
    assert_eq!(report(&app, "sub-2", body(set, 1, 2, SHA)).await.status(), 204);
}

#[tokio::test]
async fn at_most_twenty_new_skins_per_day() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    for i in 0..21u32 {
        // A new hash each time, a new minute each time (the per-minute limit is another test).
        sqlx::query("DELETE FROM skin_report_calls").execute(&app.state.db).await.unwrap();
        let sha = format!("{i:064x}");
        // Distinct (game, port) keys: each game 1 to 21 once.
        let r = report(&app, "sub-1", body(set, i + 1, 1, &sha)).await;
        assert_eq!(r.status(), 204, "report {i}");
    }
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skins").await, 20, "the 21st creates nothing");
}

#[tokio::test]
async fn port_out_of_range_400() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    for port in [0, 5, -1] {
        let r = report(&app, "sub-1", body(set, 1, port, SHA)).await;
        assert_eq!(r.status(), 400, "port {port}");
        let v: Value = r.json().await.unwrap();
        assert_eq!(v["code"], "bad_report");
    }
    let mut b = body(set, 1, 1, SHA);
    b["skin"]["sha256"] = json!("abc");
    assert_eq!(report(&app, "sub-1", b).await.status(), 400, "short hash");
    let mut b = body(set, 1, 1, SHA);
    b["v"] = json!(2);
    assert_eq!(report(&app, "sub-1", b).await.status(), 400, "unknown version");
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skins").await, 0);
}

#[tokio::test]
async fn partner_contract_on_the_report() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    let mut popo = body(set, 1, 1, SHA);
    popo["character"] = json!(14);
    assert_eq!(report(&app, "sub-1", popo.clone()).await.status(), 400, "Popo without a partner");
    popo["skin"]["partner_file"] = json!(7272);
    assert_eq!(report(&app, "sub-1", popo.clone()).await.status(), 400, "file without hash");
    popo["skin"]["partner_sha256"] = json!(SHA2);
    assert_eq!(report(&app, "sub-1", popo.clone()).await.status(), 204);
    let mut fox = body(set, 2, 1, SHA3);
    fox["skin"]["partner_file"] = json!(1);
    fox["skin"]["partner_sha256"] = json!(SHA);
    assert_eq!(report(&app, "sub-1", fox).await.status(), 400, "a partner on Fox");
    let mut zelda = body(set, 3, 1, SHA3);
    zelda["character"] = json!(18);
    assert_eq!(report(&app, "sub-1", zelda).await.status(), 400, "Zelda without a partner");
    // The same main file with a different partner is a separate skin.
    let mut other = popo.clone();
    other["game_no"] = json!(4);
    other["game_key"] = json!(key_of(4));
    other["skin"]["partner_sha256"] = json!(SHA3);
    other["skin"]["partner_file"] = json!(7273);
    assert_eq!(report(&app, "sub-1", other).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skins").await, 2);
}

#[tokio::test]
async fn a_port_cannot_be_reported_by_both_accounts() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 204);
    let r = report(&app, "sub-2", body(set, 1, 1, SHA2)).await;
    assert_eq!(r.status(), 403);
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["code"], "port_taken");
    // The reporter may correct their own report.
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA3)).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports").await, 1);
}
