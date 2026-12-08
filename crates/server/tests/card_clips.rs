//! Clip jobs of moment cards (`card_clips`): which moments get one, the frame window read from
//! the replay, a missing replay, a changed moment, and a pack's moment slot. Synthetic replays
//! (fixtures copied from `tests/moments.rs`), never real games.

use std::path::{Path, PathBuf};

use autobracket_server::art::ArtConfig;
use autobracket_server::cards::Rarity;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::packs::{self, Kind, Slot};
use autobracket_server::testkit::TestApp;
use autobracket_server::{clips, moments, moves};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use sqlx::SqlitePool;

const FALCON_EXT: i64 = 0;
const FOX_EXT: i64 = 2;
const FALCON: u8 = 2;
const FOX: u8 = 1;
const WAIT: u16 = 0x0E;
const KNEE: u16 = 66;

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

/// A counted game of `set` (last frame 3600): side a Falcon on port 1, side b Fox on port 2,
/// with replay `slp` stored where the ladder keeps it.
async fn game(app: &TestApp, set: i64, no: i64, slp: &[u8]) -> i64 {
    let sha = format!("{no:064x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, ?, ?, 0, 1, 0, 3600, 'test', ?, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{set}-{no}"))
    .bind(no)
    .bind(FALCON_EXT)
    .bind(FOX_EXT)
    .bind(&sha)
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

struct Fixture {
    s: i64,
    a: i64,
    moment: i64,
    /// The moment's replay on disk.
    slp: PathBuf,
}

/// a (Falcon) kills b (Fox) at 100 % then 120 %: one moment, on the second game.
async fn fixture(app: &TestApp) -> Fixture {
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    game(app, set, 1, &kill_replay(100.0)).await;
    game(app, set, 2, &kill_replay(120.0)).await;
    while moves::tick(&app.state, 10).await.unwrap() > 0 {}
    assert_eq!(moments::select(db, 20).await.unwrap(), 1);
    let moment: i64 = sqlx::query_scalar("SELECT id FROM card_moments").fetch_one(db).await.unwrap();
    let slp = app.state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{:064x}.slp", 2));
    Fixture { s, a, moment, slp }
}

async fn hold(db: &SqlitePool, f: &Fixture) {
    sqlx::query(
        "INSERT INTO card_collection (account_id, card_kind, card_account, season_id, card_ref, count, rarity,
             foil, first_at, last_at) VALUES (?, 'moment', ?, ?, ?, 1, 'secret', 0, 1, 1)",
    )
    .bind(f.a)
    .bind(f.a)
    .bind(f.s)
    .bind(f.moment.to_string())
    .execute(db)
    .await
    .unwrap();
}

/// `(card_account, season_id, state, reason, from_frame, to_frame, attempts)`.
type ClipRow = (i64, i64, String, Option<String>, Option<i64>, Option<i64>, i64);

async fn clip(db: &SqlitePool, moment: i64) -> Option<ClipRow> {
    sqlx::query_as(
        "SELECT card_account, season_id, state, reason, from_frame, to_frame, attempts FROM card_clips
         WHERE moment_id = ?",
    )
    .bind(moment)
    .fetch_optional(db)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_held_moment_is_queued_once_with_its_window() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    hold(db, &f).await;

    let r1 = clips::sweep(&app.state, 100).await.unwrap();
    let r2 = clips::sweep(&app.state, 101).await.unwrap();
    assert_eq!((r1.queued, r1.windowed, r1.no_replay), (1, 1, 0));
    assert_eq!((r2.queued, r2.windowed, r2.no_replay), (0, 0, 0));
    // The knee starts on frame 5 and hits on frame 8: 60 frames before, 90 after.
    assert_eq!(clip(db, f.moment).await, Some((f.a, f.s, "queued".to_owned(), None, Some(-55), Some(98), 0)));
    let (game_side_frame, created): ((i64, i64, i64), i64) = {
        let r: (i64, i64, i64, i64) =
            sqlx::query_as("SELECT game_id, side, event_frame, created_at FROM card_clips WHERE moment_id = ?")
                .bind(f.moment)
                .fetch_one(db)
                .await
                .unwrap();
        ((r.0, r.1, r.2), r.3)
    };
    let m: (i64, i64, i64) = sqlx::query_as("SELECT game_id, side, frame FROM card_moments WHERE id = ?")
        .bind(f.moment)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(game_side_frame, m);
    assert_eq!(created, 100);
}

#[tokio::test]
async fn a_granted_moment_is_queued_and_an_unheld_one_is_not() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;

    let r = clips::sweep(&app.state, 100).await.unwrap();
    assert_eq!(r.queued, 0);
    assert_eq!(clip(db, f.moment).await, None);

    sqlx::query("UPDATE card_moments SET granted = 1 WHERE id = ?").bind(f.moment).execute(db).await.unwrap();
    let r = clips::sweep(&app.state, 101).await.unwrap();
    assert_eq!(r.queued, 1);
    assert_eq!(clip(db, f.moment).await.unwrap().2, "queued");
}

#[tokio::test]
async fn a_missing_replay_is_none_until_it_is_back() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    hold(db, &f).await;
    let bytes = std::fs::read(&f.slp).unwrap();
    std::fs::remove_file(&f.slp).unwrap();

    let r = clips::sweep(&app.state, 100).await.unwrap();
    assert_eq!((r.queued, r.windowed, r.no_replay), (1, 0, 1));
    let none = Some((f.a, f.s, "none".to_owned(), Some("no_replay".to_owned()), None, None, 0));
    assert_eq!(clip(db, f.moment).await, none);
    // Still missing: nothing new to report.
    let r = clips::sweep(&app.state, 101).await.unwrap();
    assert_eq!((r.queued, r.windowed, r.no_replay), (0, 0, 0));
    assert_eq!(clip(db, f.moment).await.unwrap().2, "none");

    // An unreadable replay is the same as a missing one.
    std::fs::write(&f.slp, b"not a replay").unwrap();
    clips::sweep(&app.state, 102).await.unwrap();
    assert_eq!(clip(db, f.moment).await.unwrap().3.as_deref(), Some("no_replay"));

    std::fs::write(&f.slp, bytes).unwrap();
    let r = clips::sweep(&app.state, 103).await.unwrap();
    assert_eq!((r.queued, r.windowed, r.no_replay), (0, 1, 0));
    assert_eq!(clip(db, f.moment).await, Some((f.a, f.s, "queued".to_owned(), None, Some(-55), Some(98), 0)));
}

#[tokio::test]
async fn a_changed_moment_is_queued_again() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    hold(db, &f).await;
    clips::sweep(&app.state, 100).await.unwrap();
    sqlx::query(
        "UPDATE card_clips SET state = 'ready', attempts = 2, engine = 'e1', claimed_by = 1, claimed_at = 100,
             file = 'x.mp4', sha256 = 'ab', bytes = 10 WHERE moment_id = ?",
    )
    .bind(f.moment)
    .execute(db)
    .await
    .unwrap();

    // Unchanged: nothing happens.
    let mut conn = db.acquire().await.unwrap();
    assert!(!clips::queue(&mut conn, f.moment, 200).await.unwrap());
    assert_eq!(clip(db, f.moment).await.unwrap().2, "ready");

    sqlx::query("UPDATE card_moments SET frame = frame + 1 WHERE id = ?").bind(f.moment).execute(db).await.unwrap();
    assert!(clips::queue(&mut conn, f.moment, 201).await.unwrap());
    assert_eq!(clip(db, f.moment).await, Some((f.a, f.s, "queued".to_owned(), None, None, None, 0)));
    type Rest = (i64, Option<String>, Option<i64>, Option<i64>, Option<String>, Option<String>, Option<i64>, i64);
    let rest: Rest = sqlx::query_as(
        "SELECT event_frame, engine, claimed_by, claimed_at, file, sha256, bytes, updated_at FROM card_clips
         WHERE moment_id = ?",
    )
    .bind(f.moment)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(rest, (6, None, None, None, None, None, None, 201));
    assert!(!clips::queue(&mut conn, f.moment, 202).await.unwrap(), "queued once per change");
    drop(conn);

    // The next sweep reads the new window (the hit is still frame 8).
    let r = clips::sweep(&app.state, 300).await.unwrap();
    assert_eq!((r.queued, r.windowed), (0, 1));
    assert_eq!(clip(db, f.moment).await.unwrap().4, Some(6 - 60));
}

#[tokio::test]
async fn queueing_an_unknown_moment_does_nothing() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let mut conn = app.state.db.acquire().await.unwrap();
    assert!(!clips::queue(&mut conn, 999, 1).await.unwrap());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM card_clips").fetch_one(&mut *conn).await.unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn a_pack_with_a_moment_slot_queues_its_clip() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    sqlx::query("UPDATE card_moments SET svg_ready = 1 WHERE id = ?").bind(f.moment).execute(db).await.unwrap();

    let cards = [Slot::player(f.a, f.s, Rarity::Common, false)];
    assert!(packs::grant(&app.state, f.a, Kind::Collection, 1, &cards, 500).await.unwrap());
    // grant's moment slot ([`packs::moment_slot`]) is in the pack, and its clip is queued with it.
    let row: (String, Option<i64>, i64) =
        sqlx::query_as("SELECT state, from_frame, created_at FROM card_clips WHERE moment_id = ?")
            .bind(f.moment)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(row, ("queued".to_owned(), None, 500));
    // The sweep then gives it its window, and does not queue it twice.
    let r = clips::sweep(&app.state, 501).await.unwrap();
    assert_eq!((r.queued, r.windowed), (0, 1));
}
