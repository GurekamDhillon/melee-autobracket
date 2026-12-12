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
async fn an_opponents_false_claim_does_not_block_the_owner() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    // sub-2 claims port 1 (TEST#001's) first; sub-1's real report is accepted all the same.
    assert_eq!(report(&app, "sub-2", body(set, 1, 1, SHA2)).await.status(), 204);
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports").await, 2);
    // A player may correct their own report: still one row per (game, port, account).
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA3)).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports").await, 2);
}

#[tokio::test]
async fn the_owners_skin_wins_after_ingest() {
    let app = app().await;
    let set = active_set(&app).await;
    assert_eq!(report(&app, "sub-2", body(set.0, 1, 1, SHA2)).await.status(), 204, "the false claim");
    assert_eq!(report(&app, "sub-1", body(set.0, 1, 1, SHA)).await.status(), 204);
    let game = ingest_game(&app, 1).await;
    let rows: Vec<(i64, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT r.account_id, s.sha256, r.game_id, r.verified FROM skin_reports r JOIN skins s ON s.id = r.skin_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(rows, vec![(set.1, SHA.to_owned(), Some(game), 1)], "only the owner's report is kept");
}

#[tokio::test]
async fn report_then_ingest_links_verified() {
    let app = app().await;
    let set = active_set(&app).await;
    assert_eq!(report(&app, "sub-1", body(set.0, 1, 1, SHA)).await.status(), 204);
    assert_eq!(report(&app, "sub-2", body(set.0, 1, 2, SHA2)).await.status(), 204);
    let game = ingest_game(&app, 1).await;
    let rows: Vec<(i64, Option<i64>, i64)> = sqlx::query_as("SELECT port, game_id, verified FROM skin_reports ORDER BY port")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(rows, vec![(1, Some(game), 1), (2, Some(game), 1)]);
}

#[tokio::test]
async fn report_port_not_matching_code_is_dropped() {
    let app = app().await;
    let set = active_set(&app).await;
    // sub-1 is TEST#001 on port 1 in the game; this report says port 2 (the opponent's).
    assert_eq!(report(&app, "sub-1", body(set.0, 1, 2, SHA)).await.status(), 204);
    // sub-2 reports their own port, correctly.
    assert_eq!(report(&app, "sub-2", body(set.0, 2, 2, SHA2)).await.status(), 204);
    ingest_game(&app, 1).await;
    ingest_game(&app, 2).await;
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as("SELECT game_no, port, verified FROM skin_reports ORDER BY game_no")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(rows, vec![(2, 2, 1)], "the foreign-port report is gone, the honest one is linked");
}

#[tokio::test]
async fn late_report_links_to_ingested_game() {
    let app = app().await;
    let set = active_set(&app).await;
    let game = ingest_game(&app, 1).await;
    assert_eq!(report(&app, "sub-2", body(set.0, 1, 2, SHA2)).await.status(), 204);
    let (g, v): (Option<i64>, i64) =
        sqlx::query_as("SELECT game_id, verified FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((g, v), (Some(game), 1));
    // A late report for the wrong port is dropped at once.
    // sub-1 claims sub-2's port 2: accepted (204), but ingest's proof already ran, so it is dropped at once.
    assert_eq!(report(&app, "sub-1", body(set.0, 1, 2, SHA)).await.status(), 204);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 1, "the foreign claim is gone, the owner's stays");
}

#[tokio::test]
async fn late_report_for_a_foreign_port_is_dropped() {
    let app = app().await;
    let set = active_set(&app).await;
    ingest_game(&app, 1).await;
    assert_eq!(report(&app, "sub-1", body(set.0, 1, 2, SHA)).await.status(), 204);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn game_key_mismatch_never_links() {
    let app = app().await;
    let set = active_set(&app).await;
    let mut b = body(set.0, 1, 1, SHA);
    b["game_key"] = json!("m:mode.direct-7#9:00000009");
    assert_eq!(report(&app, "sub-1", b).await.status(), 204);
    ingest_game(&app, 1).await;
    let (g, v): (Option<i64>, i64) =
        sqlx::query_as("SELECT game_id, verified FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((g, v), (None, 0), "a report under another key stays live and unlinked");
}
