//! Moment (dusk) cards: which kills become moments, the organiser's export of the moments
//! lacking a figure, the import of their SVGs, and the card route. Synthetic replays and a
//! plain polygon for the figure, never real art.

use std::path::Path;

use autobracket_server::art::ArtConfig;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use autobracket_server::{moments, moves, replay_store};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::SqlitePool;

const FALCON_EXT: i64 = 0;
const FOX_EXT: i64 = 2;
const FALCON: u8 = 2;
const FOX: u8 = 1;
const WAIT: u16 = 0x0E;
const KNEE: u16 = 66;

const SHAPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><path fill="#000" d="M300 960 L500 300 L780 420 L620 960 Z"/><circle id="impact" cx="760" cy="430" r="12"/></svg>"##;

async fn app(art: &Path) -> TestApp {
    std::fs::write(art.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    let dir = art.to_owned();
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir });
    })
    .await
}

async fn account(db: &SqlitePool, sub: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id")
        .bind(sub)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn season(db: &SqlitePool) -> i64 {
    sqlx::query_scalar("INSERT INTO ladder_seasons (name, started_at) VALUES ('Season 1', 1) RETURNING id")
        .fetch_one(db)
        .await
        .unwrap()
}

async fn done_set(db: &SqlitePool, season: i64, a: i64, b: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (?, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', 1, 0, ?, 'played', 1, 1, 1) RETURNING id",
    )
    .bind(season)
    .bind(a)
    .bind(b)
    .bind(a)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game of `set`: side a Falcon on port `port_a`, side b Fox on the other of 1 and 2,
/// with replay `slp` stored where the ladder keeps it.
async fn game(app: &TestApp, set: i64, no: i64, port_a: i64, slp: &[u8]) -> i64 {
    let sha = format!("{no:064x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, ?, ?, 0, 1, 0, 3600, 'test', ?, ?, ?) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{set}-{no}"))
    .bind(no)
    .bind(FALCON_EXT)
    .bind(FOX_EXT)
    .bind(&sha)
    .bind(port_a)
    .bind(3 - port_a)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{sha}.slp")), slp).unwrap();
    id
}

fn pf(ch: u8, action: u16, percent: f32, stocks: u8, facing: f32) -> PlayerFrame {
    PlayerFrame { char_id: ch, action, stocks, percent, facing, ..PlayerFrame::default() }
}

/// Falcon (port 1, facing left) knees Fox (port 2) once at `pct` %, which takes Fox's stock: the
/// knee starts on frame 5 and lands on frame 8.
fn kill_replay(pct: f32) -> Vec<u8> {
    let mut steps: Vec<(PlayerFrame, PlayerFrame)> = Vec::new();
    let mut push = |a: u16, o: (f32, u8), n: usize| {
        for _ in 0..n {
            steps.push((pf(FALCON, a, 0.0, 4, -1.0), pf(FOX, WAIT, o.0, o.1, 1.0)));
        }
    };
    push(WAIT, (pct, 4), 5);
    push(KNEE, (pct, 4), 3);
    push(KNEE, (pct + 10.0, 4), 3);
    push(WAIT, (pct + 10.0, 4), 10);
    push(WAIT, (0.0, 3), 20);
    let mut b = SlpBuilder::new().player(1, FALCON, PlayerKind::Human).player(2, FOX, PlayerKind::Human);
    for (t, (a, o)) in steps.iter().enumerate() {
        let f = t as i32;
        b = b.pre_frame(f, 1).frame_state(f, 1, *a).pre_frame(f, 2).frame_state(f, 2, *o);
    }
    b.end(7, None).build()
}

type MomentRow = (i64, i64, i64, String, f64, i64, i64);

async fn moment_rows(db: &SqlitePool) -> Vec<MomentRow> {
    sqlx::query_as("SELECT game_id, side, frame, move, value, kill, svg_ready FROM card_moments ORDER BY id")
        .fetch_all(db)
        .await
        .unwrap()
}

/// a (Falcon) kills b (Fox) with a knee in each of `pcts`' games, one game each, settled.
async fn fixture(app: &TestApp, pcts: &[f32]) -> (i64, i64, Vec<i64>) {
    fixture_with(app, pcts, false).await
}

/// [`fixture`], its replays stored as `.slpz` (as `admin replays compress` leaves them) when
/// `compressed`.
async fn fixture_with(app: &TestApp, pcts: &[f32], compressed: bool) -> (i64, i64, Vec<i64>) {
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let mut games = Vec::new();
    for (i, pct) in pcts.iter().enumerate() {
        games.push(game(app, set, i as i64 + 1, 1, &kill_replay(*pct)).await);
    }
    if compressed {
        let b = replay_store::compress_batch(&app.state.cfg.replay_dir, None, 1000).unwrap();
        assert_eq!((b.compressed, b.failed.len()), (pcts.len() as u64, 0));
    }
    while moves::tick(&app.state, 10).await.unwrap() > 0 {}
    (s, a, games)
}

#[tokio::test]
async fn a_kill_is_a_moment_only_at_a_new_season_best() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (_s, _a, g) = fixture(&app, &[110.0, 90.0, 110.0, 120.0, 105.0, 130.0]).await;

    assert_eq!(moments::select(db, 20).await.unwrap(), 2);
    let rows = moment_rows(db).await;
    // 120 over 110, then 130 over 120. The first kill has nothing to beat, 90 is under
    // MIN_PERCENT, the equal 110 and the 105 are not new bests.
    // The frame is the knee's first; Fox (side b) killed nothing.
    assert_eq!(rows, [(g[3], 0, 5, "knee".to_owned(), 120.0, 1, 0), (g[5], 0, 5, "knee".to_owned(), 130.0, 1, 0)]);
    // Each game is looked at once.
    assert_eq!(moments::select(db, 21).await.unwrap(), 0);
    assert_eq!(moment_rows(db).await.len(), 2);
}

#[tokio::test]
async fn a_game_waits_for_the_seasons_earlier_games() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let first = game(&app, set, 1, 1, &kill_replay(120.0)).await;
    let second = game(&app, set, 2, 1, &kill_replay(130.0)).await;
    moves::tick(&app.state, 10).await.unwrap();
    // As if the first game had not been settled yet: the second waits for it.
    sqlx::query("DELETE FROM game_moves WHERE game_id = ?").bind(first).execute(db).await.unwrap();
    sqlx::query("DELETE FROM game_moves_state WHERE game_id = ?").bind(first).execute(db).await.unwrap();
    assert_eq!(moments::select(db, 20).await.unwrap(), 0);
    assert!(moment_rows(db).await.is_empty());
    moves::tick(&app.state, 11).await.unwrap();
    assert_eq!(moments::select(db, 21).await.unwrap(), 1, "the 130% kill over the 120% one");
    assert_eq!(moment_rows(db).await[0].0, second);
}

async fn to_get(app: &TestApp, path: &str) -> reqwest::Response {
    app.as_to().get(path).await
}

async fn to_post_svg(app: &TestApp, id: i64, svg: &str) -> reqwest::Response {
    app.as_to()
        .post_bytes(
            &format!("/v1/admin/moments/{id}/svg"),
            svg.as_bytes().to_vec(),
            &[("content-type", "image/svg+xml")],
        )
        .await
}

#[tokio::test]
async fn export_import_and_the_card() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (_s, _a, g) = fixture(&app, &[110.0, 120.0]).await;
    moments::select(db, 20).await.unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM card_moments").fetch_one(db).await.unwrap();
    let set: i64 =
        sqlx::query_scalar("SELECT set_id FROM ladder_games WHERE id = ?").bind(g[1]).fetch_one(db).await.unwrap();

    // The organiser only.
    let anon = reqwest::get(format!("{}/v1/admin/moments/export", app.url)).await.unwrap();
    assert_eq!(anon.status(), StatusCode::UNAUTHORIZED);

    let res = to_get(&app, "/v1/admin/moments/export").await;
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = res.json().await.unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 1);
    let m = list[0].as_object().unwrap();
    let mut keys: Vec<&str> = m.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["character", "facing", "frame", "id", "move", "port", "replay"]);
    assert_eq!(m["id"], id);
    // The moment is the second game's 120% kill (over the first's 110%).
    assert_eq!(m["replay"], format!("{set}/{:064x}.slp", 2));
    // Falcon on port 1, facing left; the knee started on frame 5 and hit on frame 8.
    assert_eq!((m["port"].as_i64(), m["frame"].as_i64(), m["facing"].as_i64()), (Some(1), Some(8), Some(-1)));
    assert_eq!((m["character"].as_str(), m["move"].as_str()), (Some("falcon"), Some("knee")));

    // The card renders before the figure exists (the move's silhouette, else the placeholder).
    let card = format!("{}/cards/moment/{id}.png", app.url);
    assert_eq!(reqwest::get(&card).await.unwrap().status(), StatusCode::OK);
    assert_eq!(reqwest::get(format!("{}/cards/moment/{}.png", app.url, id + 1)).await.unwrap().status(), 404);

    // A bad SVG is refused and changes nothing; so is an unknown moment.
    for bad in
        ["not an svg", "<svg/>", r#"<svg viewBox="0 0 1024 1024"><circle id="impact" cx="1" cy="1" r="2"/></svg>"#]
    {
        assert_eq!(to_post_svg(&app, id, bad).await.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    assert!(!art.path().join(format!("moments/{id}.svg")).exists());
    assert_eq!(moment_rows(db).await[0].6, 0);
    assert_eq!(to_post_svg(&app, id + 1, SHAPE).await.status(), StatusCode::NOT_FOUND);

    // A good one lands in the pack and the moment is ready: no longer exported, served as art.
    let res = to_post_svg(&app, id, SHAPE).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(std::fs::read_to_string(art.path().join(format!("moments/{id}.svg"))).unwrap(), SHAPE);
    assert_eq!(moment_rows(db).await[0].6, 1);
    let v: Value = to_get(&app, "/v1/admin/moments/export").await.json().await.unwrap();
    assert_eq!(v, serde_json::json!([]));
    let res = reqwest::get(&card).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(reqwest::get(format!("{}/art/moments/{id}.svg", app.url)).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn export_reads_the_hit_from_a_slpz() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (_s, _a, g) = fixture_with(&app, &[110.0, 120.0], true).await;
    moments::select(db, 20).await.unwrap();
    let set: i64 =
        sqlx::query_scalar("SELECT set_id FROM ladder_games WHERE id = ?").bind(g[1]).fetch_one(db).await.unwrap();
    let v: Value = to_get(&app, "/v1/admin/moments/export").await.json().await.unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 1);
    // The replay keeps its `.slp` name; the hit is read from the `.slpz`.
    assert_eq!(list[0]["replay"], format!("{set}/{:064x}.slp", 2));
    assert_eq!((list[0]["port"].as_i64(), list[0]["frame"].as_i64(), list[0]["facing"].as_i64()), (Some(1), Some(8), Some(-1)));
}

#[tokio::test]
async fn import_without_an_art_pack_is_refused() {
    let app = TestApp::spawn(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
    })
    .await;
    let res = to_post_svg(&app, 1, SHAPE).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
}
