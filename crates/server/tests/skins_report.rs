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

fn reversed_key_vector() -> (String, String, [u8; 2]) {
    #[derive(serde::Deserialize)]
    struct Vector {
        name: String,
        side_key: String,
        ports: [Option<u8>; 2],
        port_key: Option<String>,
    }
    let vectors: Vec<Vector> = serde_json::from_str(include_str!(
        "../../../docs/test-vectors/skin-game-keys.json"
    )).unwrap();
    let v = vectors.into_iter().find(|v| v.name == "reversed").unwrap();
    (v.side_key, v.port_key.unwrap(), v.ports.map(Option::unwrap))
}

async fn ingest_s_game(
    app: &autobracket_server::testkit::TestApp,
    side_key: &str,
    ports: [u8; 2],
    winner_a: bool,
) -> i64 {
    use autobracket_server::{db::now_unix, ladder};
    use replay::{testkit::SlpBuilder, PlayerKind};

    let fields: Vec<_> = side_key.split(':').collect();
    let [a, b] = ports;
    // No match id: exercise ingest's actual s-form construction, with side a on the higher port.
    let bytes = SlpBuilder::new()
        .stage(fields[2].parse().unwrap())
        .seed(u32::from_str_radix(fields[1], 16).unwrap())
        .player(a, fields[3].parse().unwrap(), PlayerKind::Human)
        .player(b, fields[4].parse().unwrap(), PlayerKind::Human)
        .online(a, "Tester One", "TEST#001", "uid-1")
        .online(b, "Tester Two", "TEST#002", "uid-2")
        .frame(-123, a, 4, 0.0)
        .frame(-123, b, 4, 0.0)
        .frame(4000, a, if winner_a { 3 } else { 0 }, 40.0)
        .frame(4000, b, if winner_a { 0 } else { 3 }, 90.0)
        .end(2, None)
        .build();
    let mut id = None;
    for (i, broadcast) in [bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2")].iter().enumerate() {
        let outcome = ladder::ingest(&app.state, Some(broadcast), &bytes, now_unix()).await.unwrap();
        let ladder::IngestOutcome::Recorded { game_id, state, .. } = outcome else {
            panic!("s-form replay was not recorded: {outcome:?}");
        };
        assert_eq!(state, if i == 0 { "pending" } else { "counted" });
        if let Some(previous) = id {
            assert_eq!(game_id, previous, "the two broadcasts must identify the same game");
        }
        id = Some(game_id);
    }
    let id = id.unwrap();
    let stored: String = sqlx::query_scalar("SELECT game_key FROM ladder_games WHERE id = ?")
        .bind(id).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(stored, side_key, "ingest must keep its side-ordered identity");
    id
}

#[tokio::test]
async fn port_ordered_report_links_after_ingest_and_mismatched_key_does_not() {
    let app = app().await;
    let (set, a, b) = active_set(&app).await;
    let (side_key, port_key, ports) = reversed_key_vector();
    let mut good = body(set, 1, i64::from(ports[0]), SHA);
    good["character"] = json!(20);
    good["game_key"] = json!(port_key);
    assert_eq!(report(&app, "sub-1", good).await.status(), 204);
    let mut wrong = body(set, 1, i64::from(ports[1]), SHA2);
    wrong["game_key"] = json!("s:1a2b3c4e:31:2:20");
    assert_eq!(report(&app, "sub-2", wrong).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports WHERE verified = 1").await, 0);
    let game = ingest_s_game(&app, &side_key, ports, true).await;
    let rows: Vec<(i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT account_id, game_id, verified FROM skin_reports ORDER BY account_id",
    ).fetch_all(&app.state.db).await.unwrap();
    assert_eq!(rows, vec![(a, Some(game), 1), (b, None, 0)]);

    // Rechecking a numbered game also exercises the direct ingest/upload linker, separately
    // from settle's stored-game check. Only the port-ordered report matches this game.
    {
        let mut conn = app.state.db.acquire().await.unwrap();
        let linked = autobracket_server::skins::report::link_game(
            &mut conn,
            set,
            game,
            &side_key,
            (ports[0], ports[1]),
            &[(ports[0], "TEST#001".to_owned()), (ports[1], "TEST#002".to_owned())],
        ).await.unwrap();
        assert_eq!(linked, 1);
    }

    // The public route selects this canonical game and exposes only its verified report.
    approve(&app, SHA).await;
    skin_public(&app, a, true).await;
    let map: Value = reqwest::get(format!("{}/ladder/api/skins/map?set={set}&game=1", app.url))
        .await.unwrap().json().await.unwrap();
    assert_eq!(map["ports"].as_array().unwrap().len(), 1);
    assert_eq!(map["ports"][0]["port"], ports[0]);
    assert_eq!(map["ports"][0]["sha256"], SHA);
}

#[tokio::test]
async fn late_s_form_reports_accept_both_orders_and_refuse_mismatches() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    let (side_key, port_key, ports) = reversed_key_vector();
    let game = ingest_s_game(&app, &side_key, ports, true).await;
    for (sub, port, key) in [("sub-1", ports[0], &port_key), ("sub-2", ports[1], &side_key)] {
        let mut good = body(set, 1, i64::from(port), if port == ports[0] { SHA } else { SHA2 });
        good["character"] = json!(if port == ports[0] { 20 } else { 2 });
        good["game_key"] = json!(key);
        assert_eq!(report(&app, sub, good).await.status(), 204);
    }
    let rows: Vec<(Option<i64>, i64)> = sqlx::query_as("SELECT game_id, verified FROM skin_reports")
        .fetch_all(&app.state.db).await.unwrap();
    assert_eq!(rows, vec![(Some(game), 1); 2]);

    let mut foreign = body(set, 1, i64::from(ports[1]), SHA2);
    foreign["game_key"] = json!(port_key);
    assert_eq!(report(&app, "sub-1", foreign).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports").await, 2, "foreign port is dropped");

    for key in ["s:1a2b3c4e:31:2:20", "s:1a2b3c4d:32:2:20", "s:1a2b3c4d:31:2:19"] {
        let mut wrong = body(set, 1, i64::from(ports[0]), SHA);
        wrong["game_key"] = json!(key);
        assert_eq!(report(&app, "sub-1", wrong).await.status(), 204);
        let row: (Option<i64>, i64) = sqlx::query_as("SELECT game_id, verified FROM skin_reports WHERE port = ?")
            .bind(i64::from(ports[0])).fetch_one(&app.state.db).await.unwrap();
        assert_eq!(row, (None, 0), "different seed, stage or character must not link: {key}");
    }
    let mut wrong_number = body(set, 2, i64::from(ports[0]), SHA);
    wrong_number["game_key"] = json!(port_key);
    assert_eq!(report(&app, "sub-1", wrong_number).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports WHERE game_no = 2").await, 0);
}

#[tokio::test]
async fn colliding_side_and_port_keys_link_only_the_canonical_game() {
    let app = app().await;
    let (set, _, _) = active_set(&app).await;
    let (side_key, port_key, ports) = reversed_key_vector();
    let first = ingest_s_game(&app, &side_key, ports, true).await;
    // Same seed and stage, but the players exchange characters: this game's side key is
    // the first game's port key, and vice versa. Both games must remain distinct.
    let second = ingest_s_game(&app, &port_key, ports, false).await;
    assert_ne!(first, second);
    for (n, key) in [(1, &port_key), (2, &side_key)] {
        let mut good = body(set, n, i64::from(ports[0]), if n == 1 { SHA } else { SHA2 });
        good["character"] = json!(if n == 1 { 20 } else { 2 });
        good["game_key"] = json!(key);
        assert_eq!(report(&app, "sub-1", good).await.status(), 204);
    }
    let rows: Vec<(i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT game_no, game_id, verified FROM skin_reports ORDER BY game_no",
    ).fetch_all(&app.state.db).await.unwrap();
    assert_eq!(rows, vec![(1, Some(first), 1), (2, Some(second), 1)]);
    let mut wrong = body(set, 3, i64::from(ports[0]), SHA);
    wrong["game_key"] = json!(port_key);
    assert_eq!(report(&app, "sub-1", wrong).await.status(), 204);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM skin_reports WHERE game_no = 3").await, 0);
}
