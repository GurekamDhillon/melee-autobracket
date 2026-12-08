//! Clip jobs of moment cards (`card_clips`): which moments get one, the frame window read from
//! the replay, a missing replay, a changed moment, and a pack's moment slot. Synthetic replays
//! (fixtures copied from `tests/moments.rs`), never real games.

use std::path::{Path, PathBuf};

use autobracket_server::art::ArtConfig;
use autobracket_server::cards::Rarity;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::packs::{self, Kind, Slot};
use autobracket_server::testkit::{TestApp, TestWeb};
use autobracket_server::{clips, moments, moves, replay_store};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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

/// Compresses every stored replay to `.slpz`, as `admin replays compress` does.
fn compress_all(app: &TestApp) {
    let b = replay_store::compress_batch(&app.state.cfg.replay_dir, None, 1000).unwrap();
    assert!(b.compressed > 0 && b.failed.is_empty() && b.next.is_none());
}

/// a (Falcon) kills b (Fox) at 100 % then 120 %: one moment, on the second game.
async fn fixture(app: &TestApp) -> Fixture {
    fixture_with(app, false).await
}

/// [`fixture`], its replays stored as `.slpz` when `compressed`.
async fn fixture_with(app: &TestApp, compressed: bool) -> Fixture {
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    game(app, set, 1, &kill_replay(100.0)).await;
    game(app, set, 2, &kill_replay(120.0)).await;
    if compressed {
        compress_all(app);
    }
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
    held_moment_window(false).await;
}

#[tokio::test]
async fn a_held_moment_is_queued_once_with_its_window_from_a_slpz() {
    held_moment_window(true).await;
}

async fn held_moment_window(compressed: bool) {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture_with(&app, compressed).await;
    assert_eq!(f.slp.exists(), !compressed);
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

#[tokio::test]
async fn the_sweep_leaves_not_exact_and_failed_jobs_alone() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    hold(db, &f).await;
    clips::sweep(&app.state, 100).await.unwrap();
    assert!(f.slp.exists(), "the replay is there");

    for (n, reason) in ["not_exact", "failed"].into_iter().enumerate() {
        sqlx::query(
            "UPDATE card_clips SET state = 'none', reason = ?, from_frame = NULL, to_frame = NULL, attempts = 3
             WHERE moment_id = ?",
        )
        .bind(reason)
        .bind(f.moment)
        .execute(db)
        .await
        .unwrap();
        let r = clips::sweep(&app.state, 200 + n as i64).await.unwrap();
        assert_eq!((r.queued, r.windowed, r.no_replay), (0, 0, 0), "{reason}");
        let none = Some((f.a, f.s, "none".to_owned(), Some(reason.to_owned()), None, None, 3));
        assert_eq!(clip(db, f.moment).await, none, "{reason}");
    }
}

// --- Worker keys and backfill (Task 3) ---

/// `POST path` with only `Authorization: Bearer <bearer>` (or no header), unsigned.
async fn bearer_post(app: &TestApp, path: &str, bearer: Option<&str>, body: Value) -> reqwest::Response {
    let mut req = reqwest::Client::new().post(format!("{}{path}", app.url)).json(&body);
    if let Some(b) = bearer {
        req = req.header("authorization", format!("Bearer {b}"));
    }
    req.send().await.unwrap()
}

/// An organiser-signed `DELETE` (the test client has no helper for it).
async fn to_delete(app: &TestApp, path: &str) -> reqwest::Response {
    let h = proto::sign_request(&app.to, "DELETE", path, autobracket_server::db::now_unix(), &[]);
    reqwest::Client::new()
        .delete(format!("{}{path}", app.url))
        .header("x-ab-key", h.key)
        .header("x-ab-time", h.time)
        .header("x-ab-nonce", h.nonce)
        .header("x-ab-sig", h.sig)
        .send()
        .await
        .unwrap()
}

/// A new worker key labelled `label`: `(id, key)`.
async fn worker_key(app: &TestApp, label: &str) -> (i64, String) {
    let res = app.as_to().post_json("/v1/admin/clips/keys", &json!({ "label": label })).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    (v["id"].as_i64().unwrap(), v["key"].as_str().unwrap().to_owned())
}

async fn audit_actions(db: &SqlitePool) -> Vec<(String, Option<String>)> {
    sqlx::query_as("SELECT action, target FROM audit_log WHERE action LIKE 'clips.%' ORDER BY id")
        .fetch_all(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_worker_key_is_shown_once_and_kept_hashed() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (id, key) = worker_key(&app, "desktop").await;
    assert!(key.starts_with("cw_"), "{key}");
    assert_eq!(key.len(), 3 + 64);
    assert!(key[3..].bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));

    let row: (String, String, Option<i64>) =
        sqlx::query_as("SELECT label, key_sha256, revoked_at FROM clip_worker_keys WHERE id = ?")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(row, ("desktop".to_owned(), hex::encode(Sha256::digest(key.as_bytes())), None));
    // No column holds the key itself.
    let dump: String = sqlx::query_scalar(
        "SELECT label || key_sha256 || created_at || caps || slots || COALESCE(engine, '') FROM clip_worker_keys",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert!(!dump.contains(&key[3..]));
    // A second key is a different one.
    let (id2, key2) = worker_key(&app, "laptop").await;
    assert_ne!((id, &key), (id2, &key2));
    assert_eq!(audit_actions(db).await, [
        ("clips.key.add".to_owned(), Some(id.to_string())),
        ("clips.key.add".to_owned(), Some(id2.to_string())),
    ]);
    let detail: String = sqlx::query_scalar("SELECT detail_json FROM audit_log WHERE action = 'clips.key.add' LIMIT 1")
        .fetch_one(db)
        .await
        .unwrap();
    assert!(!detail.contains(&key[3..]), "the audit log never holds the key");
}

#[tokio::test]
async fn worker_key_labels_are_checked() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let to = app.as_to();
    for label in [json!(""), json!("   "), json!("a".repeat(41)), json!("desk\ntop"), json!("desk\u{202e}top"), json!(null)] {
        let res = to.post_json("/v1/admin/clips/keys", &json!({ "label": label })).await;
        assert_eq!(res.status(), 400, "{label}");
    }
    assert_eq!(to.post_json("/v1/admin/clips/keys", &json!({ "label": "a".repeat(40) })).await.status(), 200);
    // Not an organiser: no key.
    let res = bearer_post(&app, "/v1/admin/clips/keys", None, json!({ "label": "x" })).await;
    assert_eq!(res.status(), 401);
    let stranger = app.player("Stranger").await;
    assert_eq!(stranger.post_json("/v1/admin/clips/keys", &json!({ "label": "x" })).await.status(), 403);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM clip_worker_keys").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn worker_routes_take_only_a_live_worker_key() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let claim = json!({ "engine": "aaaaaaaaaaaa", "slots": 1, "caps": ["gpu", "nvenc"] });
    let (id, key) = worker_key(&app, "desktop").await;

    assert_eq!(bearer_post(&app, "/v1/clips/claim", None, claim.clone()).await.status(), 401);
    assert_eq!(app.as_to().post_json("/v1/clips/claim", &claim).await.status(), 401, "organiser-signed");
    let bad = format!("cw_{}", "0".repeat(64));
    assert_eq!(bearer_post(&app, "/v1/clips/claim", Some(&bad), claim.clone()).await.status(), 401);
    for malformed in [&key[3..], &key[..20], "cw_", &format!("{key}0"), &key.to_uppercase()] {
        let res = bearer_post(&app, "/v1/clips/claim", Some(malformed), claim.clone()).await;
        assert_eq!(res.status(), 401, "{}", malformed.len());
    }
    let used: Option<i64> =
        sqlx::query_scalar("SELECT last_used_at FROM clip_worker_keys WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert_eq!(used, None);

    let res = bearer_post(&app, "/v1/clips/claim", Some(&key), claim.clone()).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["jobs"], json!([]));
    let used: Option<i64> =
        sqlx::query_scalar("SELECT last_used_at FROM clip_worker_keys WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert!(used.is_some(), "last_used_at is set");
    // The organiser's signature headers beside a live key change nothing: they are ignored.
    let auth = format!("Bearer {key}");
    let body = serde_json::to_vec(&claim).unwrap();
    let res = app
        .as_to()
        .post_bytes("/v1/clips/claim", body, &[("authorization", &auth), ("content-type", "application/json")])
        .await;
    assert_eq!(res.status(), 200);

    let res = to_delete(&app, &format!("/v1/admin/clips/keys/{id}")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "id": id, "revoked": true }));
    assert_eq!(bearer_post(&app, "/v1/clips/claim", Some(&key), claim.clone()).await.status(), 401);
    // Revoking again keeps the first time; an unknown key is 404.
    let at: Option<i64> =
        sqlx::query_scalar("SELECT revoked_at FROM clip_worker_keys WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert_eq!(to_delete(&app, &format!("/v1/admin/clips/keys/{id}")).await.status(), 200);
    let again: Option<i64> =
        sqlx::query_scalar("SELECT revoked_at FROM clip_worker_keys WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert_eq!(at, again);
    assert_eq!(to_delete(&app, "/v1/admin/clips/keys/999").await.status(), 404);
    let actions: Vec<String> = audit_actions(db).await.into_iter().map(|(a, _)| a).collect();
    assert_eq!(actions, ["clips.key.add", "clips.key.revoke"]);
}

#[tokio::test]
async fn a_worker_key_is_not_an_organiser_key() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let (id, key) = worker_key(&app, "desktop").await;
    assert_eq!(bearer_post(&app, "/v1/admin/clips/backfill", Some(&key), json!({})).await.status(), 401);
    assert_eq!(bearer_post(&app, "/v1/admin/clips/keys", Some(&key), json!({ "label": "x" })).await.status(), 401);
    let res = reqwest::Client::new()
        .delete(format!("{}/v1/admin/clips/keys/{id}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let revoked: Option<i64> = sqlx::query_scalar("SELECT revoked_at FROM clip_worker_keys WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(revoked, None);
}

#[tokio::test]
async fn backfill_sweeps_and_is_audited() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    hold(db, &f).await;
    let res = app.as_to().post_bytes("/v1/admin/clips/backfill", Vec::new(), &[]).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "queued": 1, "windowed": 1, "no_replay": 0 }));
    assert_eq!(clip(db, f.moment).await.unwrap().4, Some(-55));
    let res = app.as_to().post_bytes("/v1/admin/clips/backfill", Vec::new(), &[]).await;
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "queued": 0, "windowed": 0, "no_replay": 0 }));
    let actions: Vec<String> = audit_actions(db).await.into_iter().map(|(a, _)| a).collect();
    assert_eq!(actions, ["clips.backfill", "clips.backfill"]);
}

#[tokio::test]
async fn clip_routes_are_off_without_the_ladder() {
    let app = TestApp::spawn(|_| {}).await;
    let to = app.as_to();
    assert_eq!(to.post_json("/v1/admin/clips/keys", &json!({ "label": "x" })).await.status(), 404);
    assert_eq!(to.post_bytes("/v1/admin/clips/backfill", Vec::new(), &[]).await.status(), 404);
    assert_eq!(to_delete(&app, "/v1/admin/clips/keys/1").await.status(), 404);
    let claim = json!({ "engine": "aaaaaaaaaaaa", "slots": 1, "caps": ["gpu", "nvenc"] });
    let key = format!("cw_{}", "0".repeat(64));
    assert_eq!(bearer_post(&app, "/v1/clips/claim", Some(&key), claim.clone()).await.status(), 404);
    assert_eq!(bearer_post(&app, "/v1/clips/claim", None, claim).await.status(), 404);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM clip_worker_keys").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0);
}

// --- The worker API (Task 4) ---

const CLAIM_PATH: &str = "/v1/clips/claim";
const ENGINE: &str = "aaaaaaaaaaaa";

/// The ladder app with `clip_max_bytes` set.
async fn app_max(art: &Path, max: usize) -> TestApp {
    std::fs::write(art.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    let dir = art.to_owned();
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, clip_max_bytes: max, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir });
    })
    .await
}

/// Two seasons, a done set in each (accounts `a` and `b`): `(season 1, set 1, season 2, set 2, a)`.
async fn two_seasons(app: &TestApp) -> (i64, i64, i64, i64, i64) {
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s1 = season(db).await;
    let s2 = season(db).await;
    let set1 = done_set(db, s1, a, b).await;
    let set2 = done_set(db, s2, a, b).await;
    (s1, set1, s2, set2, a)
}

/// A moment of `a` (side 0, port 1) on game `no` of `set`, its clip queued with the window 0..=100.
async fn job(app: &TestApp, season: i64, set: i64, a: i64, no: i64) -> i64 {
    let db = &app.state.db;
    let g = game(app, set, no, &kill_replay(100.0)).await;
    let m: i64 = sqlx::query_scalar(
        "INSERT INTO card_moments (game_id, side, account_id, season_id, frame, move, value, kill, created_at)
         VALUES (?, 0, ?, ?, 5, 'knee', 100, 1, 1) RETURNING id",
    )
    .bind(g)
    .bind(a)
    .bind(season)
    .fetch_one(db)
    .await
    .unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert!(clips::queue(&mut conn, m, 10).await.unwrap());
    sqlx::query("UPDATE card_clips SET from_frame = 0, to_frame = 100 WHERE moment_id = ?")
        .bind(m)
        .execute(&mut *conn)
        .await
        .unwrap();
    m
}

fn claim_body(engine: &str, slots: i64, caps: &[&str]) -> Value {
    json!({ "engine": engine, "slots": slots, "caps": caps })
}

/// The moments of a claim's answer (200 expected).
async fn claim(app: &TestApp, key: &str, engine: &str, slots: i64, caps: &[&str]) -> Vec<i64> {
    let res = bearer_post(app, CLAIM_PATH, Some(key), claim_body(engine, slots, caps)).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["jobs"].as_array().unwrap().iter().map(|j| j["moment"].as_i64().unwrap()).collect()
}

async fn gpu_claim(app: &TestApp, key: &str, slots: i64) -> Vec<i64> {
    claim(app, key, ENGINE, slots, &["gpu", "nvenc"]).await
}

/// `{"held", "lost"}` of a heartbeat holding `jobs`.
async fn heartbeat(app: &TestApp, key: &str, jobs: &[i64]) -> Value {
    let body = json!({ "jobs": jobs, "engine": ENGINE, "slots": 1, "caps": ["gpu", "nvenc"] });
    let res = bearer_post(app, "/v1/clips/heartbeat", Some(key), body).await;
    assert_eq!(res.status(), 200);
    res.json().await.unwrap()
}

/// A minimal ISO BMFF body: an `ftyp` box, then `tail`.
fn mp4(tail: &[u8]) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 16];
    b.extend_from_slice(b"ftypisom");
    b.extend_from_slice(&[0, 0, 2, 0]);
    b.extend_from_slice(tail);
    b
}

fn sha_hex(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

/// `PUT /v1/clips/{moment}` with `body` and `X-Clip-Sha256: sha`.
async fn put_clip(app: &TestApp, key: &str, moment: i64, body: Vec<u8>, sha: &str) -> reqwest::Response {
    reqwest::Client::new()
        .put(format!("{}/v1/clips/{moment}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .header("x-clip-sha256", sha)
        .body(body)
        .send()
        .await
        .unwrap()
}

async fn upload(app: &TestApp, key: &str, moment: i64, body: Vec<u8>) -> reqwest::Response {
    let sha = sha_hex(&body);
    put_clip(app, key, moment, body, &sha).await
}

async fn fail(app: &TestApp, key: &str, moment: i64, reason: &str) -> reqwest::Response {
    bearer_post(app, &format!("/v1/clips/{moment}/fail"), Some(key), json!({ "reason": reason })).await
}

async fn age_claim(db: &SqlitePool, moment: i64, secs: i64) {
    sqlx::query("UPDATE card_clips SET claimed_at = claimed_at - ? WHERE moment_id = ?")
        .bind(secs)
        .bind(moment)
        .execute(db)
        .await
        .unwrap();
}

/// `(state, reason, attempts, engine)` of `moment`'s job.
async fn job_state(db: &SqlitePool, moment: i64) -> (String, Option<String>, i64, Option<String>) {
    sqlx::query_as("SELECT state, reason, attempts, engine FROM card_clips WHERE moment_id = ?")
        .bind(moment)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn code(res: reqwest::Response) -> String {
    let v: Value = res.json().await.unwrap();
    v["code"].as_str().unwrap_or_default().to_owned()
}

#[tokio::test]
async fn claims_respect_slots_caps_and_order() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, s2, set2, a) = two_seasons(&app).await;
    let m1 = job(&app, s1, set1, a, 1).await;
    let m2 = job(&app, s2, set2, a, 1).await;
    let (id, key) = worker_key(&app, "desktop").await;

    // No NVENC, no moment job.
    assert_eq!(claim(&app, &key, ENGINE, 1, &["gpu"]).await, Vec::<i64>::new());
    let caps: String = sqlx::query_scalar("SELECT caps FROM clip_worker_keys WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert_eq!(caps, r#"["gpu"]"#);

    // The newest season first, with everything the worker needs.
    let res = bearer_post(&app, CLAIM_PATH, Some(&key), claim_body(ENGINE, 1, &["gpu", "nvenc", "x"])).await;
    let v: Value = res.json().await.unwrap();
    let g2: i64 = sqlx::query_scalar("SELECT game_id FROM card_moments WHERE id = ?").bind(m2).fetch_one(db).await.unwrap();
    assert_eq!(v["jobs"], json!([{
        "moment": m2, "game_id": g2, "port": 1, "from": 0, "to": 100, "kind": "moment",
        "replay": format!("/v1/clips/{m2}/replay"), "lease_secs": 120, "heartbeat_secs": 30,
    }]));
    let row: (String, Option<i64>, Option<String>) =
        sqlx::query_as("SELECT state, claimed_by, engine FROM card_clips WHERE moment_id = ?")
            .bind(m2)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(row, ("rendering".to_owned(), Some(id), Some(ENGINE.to_owned())));

    // One slot, one held: nothing more. Two slots: the next.
    assert_eq!(gpu_claim(&app, &key, 1).await, Vec::<i64>::new());
    assert_eq!(gpu_claim(&app, &key, 2).await, vec![m1]);
    assert_eq!(gpu_claim(&app, &key, 8).await, Vec::<i64>::new(), "nothing left");

    // Slots 0 (a streaming machine backing off): no job, but a heartbeat all the same.
    sqlx::query("UPDATE clip_worker_keys SET last_heartbeat_at = 5 WHERE id = ?").bind(id).execute(db).await.unwrap();
    assert_eq!(gpu_claim(&app, &key, 0).await, Vec::<i64>::new());
    let (slots, beat): (i64, Option<i64>) =
        sqlx::query_as("SELECT slots, last_heartbeat_at FROM clip_worker_keys WHERE id = ?")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(slots, 0);
    assert!(beat.unwrap() > 5);

    // Bad adverts.
    for body in [
        claim_body("xyz", 1, &["gpu", "nvenc"]),
        claim_body(&"g".repeat(12), 1, &["gpu", "nvenc"]),
        claim_body(&"a".repeat(65), 1, &["gpu", "nvenc"]),
        claim_body(ENGINE, 9, &["gpu", "nvenc"]),
        claim_body(ENGINE, -1, &["gpu", "nvenc"]),
        claim_body(ENGINE, 1, &["gpu\n"]),
        json!({ "engine": ENGINE }),
    ] {
        let res = bearer_post(&app, CLAIM_PATH, Some(&key), body.clone()).await;
        assert_eq!(res.status(), 400, "{body}");
    }

    // [RF 4] Ten machines claim at once over three jobs: three distinct jobs, seven empty.
    let c = account(db, "c").await;
    let set3 = done_set(db, s2, a, c).await;
    let mut fresh = vec![job(&app, s2, set3, a, 1).await, job(&app, s2, set3, a, 2).await, job(&app, s2, set3, a, 3).await];
    fresh.sort();
    let mut keys = Vec::new();
    for n in 0..10 {
        keys.push(worker_key(&app, &format!("w{n}")).await.1);
    }
    let mut set = tokio::task::JoinSet::new();
    for key in keys {
        let url = app.url.clone();
        set.spawn(async move {
            let res = reqwest::Client::new()
                .post(format!("{url}{CLAIM_PATH}"))
                .header("authorization", format!("Bearer {key}"))
                .json(&claim_body(ENGINE, 1, &["gpu", "nvenc"]))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), 200);
            let v: Value = res.json().await.unwrap();
            v["jobs"].as_array().unwrap().iter().map(|j| j["moment"].as_i64().unwrap()).collect::<Vec<i64>>()
        });
    }
    let mut got = Vec::new();
    let mut empty = 0;
    while let Some(r) = set.join_next().await {
        let jobs = r.unwrap();
        assert!(jobs.len() <= 1);
        match jobs.first() {
            Some(&m) => got.push(m),
            None => empty += 1,
        }
    }
    got.sort();
    assert_eq!(got, fresh);
    assert_eq!(empty, 7);
}

#[tokio::test]
async fn a_silent_worker_loses_its_lease_to_another() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, ka) = worker_key(&app, "a").await;
    let (kb_id, kb) = worker_key(&app, "b").await;

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    assert_eq!(gpu_claim(&app, &kb, 1).await, Vec::<i64>::new(), "a live lease is not taken");
    age_claim(db, m, 121).await;
    // A's lease is not held any more, so A may claim again, but B gets there first.
    assert_eq!(gpu_claim(&app, &kb, 1).await, vec![m]);
    assert_eq!(heartbeat(&app, &ka, &[m]).await, json!({ "held": [], "lost": [m] }));
    let claimed_by: Option<i64> =
        sqlx::query_scalar("SELECT claimed_by FROM card_clips WHERE moment_id = ?").bind(m).fetch_one(db).await.unwrap();
    assert_eq!(claimed_by, Some(kb_id), "A's heartbeat does not take the lease back");

    let res = upload(&app, &ka, m, mp4(b"from a")).await;
    assert_eq!(res.status(), 409);
    assert_eq!(code(res).await, "lease");
    // A's refused upload wrote nothing.
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    let files = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    assert_eq!(files, 0);
    assert_eq!(job_state(db, m).await.2, 1, "the lease that ran out was an attempt");
    let res = upload(&app, &kb, m, mp4(b"from b")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "moment": m, "state": "ready", "duplicate": false }));
}

#[tokio::test]
async fn heartbeats_keep_a_lease_alive() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (ka_id, ka) = worker_key(&app, "a").await;
    let (_, kb) = worker_key(&app, "b").await;

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    age_claim(db, m, 100).await;
    sqlx::query("UPDATE clip_worker_keys SET last_heartbeat_at = 5, slots = 0 WHERE id = ?")
        .bind(ka_id)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(heartbeat(&app, &ka, &[m, 9999, m]).await, json!({ "held": [m], "lost": [9999] }));
    let (slots, beat): (i64, i64) =
        sqlx::query_as("SELECT slots, last_heartbeat_at FROM clip_worker_keys WHERE id = ?")
            .bind(ka_id)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(slots, 1);
    assert!(beat > 5);
    age_claim(db, m, 100).await; // 200 s since the claim, 100 since the beat
    assert_eq!(gpu_claim(&app, &kb, 1).await, Vec::<i64>::new());
    assert_eq!(job_state(db, m).await.0, "rendering");
    // Another key's heartbeat for A's job: lost, and A keeps it.
    assert_eq!(heartbeat(&app, &kb, &[m]).await, json!({ "held": [], "lost": [m] }));
    assert_eq!(heartbeat(&app, &ka, &[m]).await, json!({ "held": [m], "lost": [] }));
    // A lease that ran out is lost, even if no one took it yet.
    age_claim(db, m, 121).await;
    assert_eq!(heartbeat(&app, &ka, &[m]).await, json!({ "held": [], "lost": [m] }));
}

#[tokio::test]
async fn a_second_upload_for_a_finished_job_is_dropped() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (ka_id, ka) = worker_key(&app, "a").await;
    let (_, kb) = worker_key(&app, "b").await;
    let x = mp4(b"clip x");
    let y = mp4(b"clip y");

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    let res = upload(&app, &ka, m, x.clone()).await;
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "moment": m, "state": "ready", "duplicate": false }));
    let res = upload(&app, &ka, m, x.clone()).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "moment": m, "state": "ready", "duplicate": true }));
    let res = upload(&app, &kb, m, y.clone()).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "moment": m, "state": "ready", "duplicate": true }));

    let (file, sha): (String, String) =
        sqlx::query_as("SELECT file, sha256 FROM card_clips WHERE moment_id = ?").bind(m).fetch_one(db).await.unwrap();
    assert_eq!(sha, sha_hex(&x));
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    assert_eq!(std::fs::read(dir.join(&file)).unwrap(), x);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "Y was never written");
    let done: i64 = sqlx::query_scalar("SELECT done_total FROM clip_worker_keys WHERE id = ?")
        .bind(ka_id)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(done, 1);
}

#[tokio::test]
async fn a_requeued_clip_is_rendered_again_and_replaces_its_old_file() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, ka) = worker_key(&app, "a").await;
    let old = mp4(b"old clip");
    let new = mp4(b"new clip");

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    assert_eq!(upload(&app, &ka, m, old.clone()).await.status(), 200);
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    let old_file = dir.join(format!("{m}-{}.mp4", &sha_hex(&old)[..12]));
    assert!(old_file.exists());

    // The moment changes: the job is queued again (no file, no sha) and given a window.
    sqlx::query("UPDATE card_moments SET frame = frame + 1 WHERE id = ?").bind(m).execute(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert!(clips::queue(&mut conn, m, 20).await.unwrap());
    sqlx::query("UPDATE card_clips SET from_frame = 1, to_frame = 101 WHERE moment_id = ?")
        .bind(m)
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    let res = upload(&app, &ka, m, new.clone()).await;
    assert_eq!(res.json::<Value>().await.unwrap(), json!({ "moment": m, "state": "ready", "duplicate": false }));
    let new_name = format!("{m}-{}.mp4", &sha_hex(&new)[..12]);
    let file: String = sqlx::query_scalar("SELECT file FROM card_clips WHERE moment_id = ?").bind(m).fetch_one(db).await.unwrap();
    assert_eq!(file, new_name);
    assert_eq!(std::fs::read(dir.join(&new_name)).unwrap(), new);
    assert!(!old_file.exists(), "the old render is gone");
}

#[tokio::test]
async fn not_exact_is_retried_once_per_new_engine() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;
    let (e1, e2) = ("aaaaaaaaaaaa", "bbbbbbbbbbbb");
    let caps = ["gpu", "nvenc"];

    assert_eq!(claim(&app, &key, e1, 1, &caps).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(job_state(db, m).await, ("none".to_owned(), Some("not_exact".to_owned()), 0, Some(e1.to_owned())));
    assert_eq!(claim(&app, &key, e1, 1, &caps).await, Vec::<i64>::new());
    assert_eq!(claim(&app, &key, &e1.to_uppercase(), 1, &caps).await, Vec::<i64>::new(), "the same build");
    assert_eq!(claim(&app, &key, e2, 1, &caps).await, vec![m]);
    assert_eq!(job_state(db, m).await.0, "rendering");
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(job_state(db, m).await, ("none".to_owned(), Some("not_exact".to_owned()), 0, Some(e2.to_owned())));
    assert_eq!(claim(&app, &key, e2, 1, &caps).await, Vec::<i64>::new());
}

/// `card_clip_engines` of `moment`, by engine.
async fn not_exact_engines(db: &SqlitePool, moment: i64) -> Vec<String> {
    sqlx::query_scalar("SELECT engine FROM card_clip_engines WHERE moment_id = ? ORDER BY engine")
        .bind(moment)
        .fetch_all(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn not_exact_does_not_bounce_between_two_engines() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;
    let (e1, e2, e3) = ("aaaaaaaaaaaa", "bbbbbbbbbbbb", "cccccccccccc");
    let caps = ["gpu", "nvenc"];

    assert_eq!(claim(&app, &key, e1, 1, &caps).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(claim(&app, &key, e2, 1, &caps).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(job_state(db, m).await, ("none".to_owned(), Some("not_exact".to_owned()), 0, Some(e2.to_owned())));
    assert_eq!(not_exact_engines(db, m).await, [e1, e2]);
    assert_eq!(claim(&app, &key, e1, 1, &caps).await, Vec::<i64>::new(), "E1 found it not exact already");
    assert_eq!(claim(&app, &key, e2, 1, &caps).await, Vec::<i64>::new());
    assert_eq!(claim(&app, &key, e3, 1, &caps).await, vec![m], "a new build tries it once");
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(not_exact_engines(db, m).await, [e1, e2, e3]);
    for e in [e1, e2, e3] {
        assert_eq!(claim(&app, &key, e, 1, &caps).await, Vec::<i64>::new());
    }
}

#[tokio::test]
async fn a_changed_moment_forgets_its_not_exact_engines() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;
    let e1 = "aaaaaaaaaaaa";
    let caps = ["gpu", "nvenc"];

    assert_eq!(claim(&app, &key, e1, 1, &caps).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(claim(&app, &key, e1, 1, &caps).await, Vec::<i64>::new());

    // The moment changes: a new job, which E1 may render.
    sqlx::query("UPDATE card_moments SET frame = frame + 1 WHERE id = ?").bind(m).execute(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert!(clips::queue(&mut conn, m, 20).await.unwrap());
    drop(conn);
    assert_eq!(not_exact_engines(db, m).await, Vec::<String>::new());
    sqlx::query("UPDATE card_clips SET from_frame = 1, to_frame = 101 WHERE moment_id = ?")
        .bind(m)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(claim(&app, &key, e1, 1, &caps).await, vec![m]);
    // It can be found not exact again, and then waits for another build.
    assert_eq!(fail(&app, &key, m, "not_exact").await.status(), 200);
    assert_eq!(claim(&app, &key, e1, 1, &caps).await, Vec::<i64>::new());
}

#[tokio::test]
async fn leases_that_run_out_count_as_attempts() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let m2 = job(&app, s1, set1, a, 2).await;
    let (_, key) = worker_key(&app, "a").await;

    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
    assert_eq!(job_state(db, m).await.2, 0);
    // Two leases run out and are taken over: an attempt each.
    for n in 1..=2 {
        age_claim(db, m, 121).await;
        assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
        assert_eq!(job_state(db, m).await, ("rendering".to_owned(), None, n, Some(ENGINE.to_owned())));
    }
    // The third: the job fails instead of being handed out, and the claim takes the next job.
    age_claim(db, m, 121).await;
    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m2]);
    assert_eq!(job_state(db, m).await, ("none".to_owned(), Some("failed".to_owned()), 3, Some(ENGINE.to_owned())));
    let claimed: (Option<i64>, Option<i64>) =
        sqlx::query_as("SELECT claimed_by, claimed_at FROM card_clips WHERE moment_id = ?")
            .bind(m)
            .fetch_one(db)
            .await
            .unwrap();
    assert_eq!(claimed, (None, None));
    assert_eq!(heartbeat(&app, &key, &[m]).await, json!({ "held": [], "lost": [m] }));
    let res = upload(&app, &key, m, mp4(b"late")).await;
    assert_eq!(res.status(), 409);
    assert_eq!(gpu_claim(&app, &key, 8).await, Vec::<i64>::new(), "failed jobs are not claimed");
}

#[tokio::test]
async fn a_three_mib_clip_uploads_with_the_default_limit() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;

    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
    // Over axum's 2 MB default body limit, under the default clip_max_bytes.
    let body = mp4(&vec![7u8; 3 << 20]);
    let res = upload(&app, &key, m, body.clone()).await;
    assert_eq!(res.status(), 200);
    let name = format!("{m}-{}.mp4", &sha_hex(&body)[..12]);
    assert_eq!(std::fs::read(app.state.cfg.replay_dir.join("ladder-clips").join(name)).unwrap(), body);
}

#[tokio::test]
async fn failures_count_and_pauses_do_not() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;
    let (_, other) = worker_key(&app, "b").await;

    // No lease, no fail.
    let res = fail(&app, &key, m, "error").await;
    assert_eq!(res.status(), 409);
    assert_eq!(code(res).await, "lease");

    for _ in 0..5 {
        assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
        let res = fail(&app, &key, m, "paused").await;
        assert_eq!(res.status(), 200);
    }
    assert_eq!(job_state(db, m).await.0, "queued");
    assert_eq!(job_state(db, m).await.2, 0);

    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "crashed").await.status(), 400, "unknown reason");
    assert_eq!(fail(&app, &other, m, "error").await.status(), 409, "not the lease holder");
    assert_eq!(fail(&app, &key, m, "encoder").await.status(), 200);
    assert_eq!(job_state(db, m).await, ("queued".to_owned(), None, 1, Some(ENGINE.to_owned())));
    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
    assert_eq!(fail(&app, &key, m, "error").await.status(), 200);
    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);
    let res = fail(&app, &key, m, "encoder").await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["state"], "none");
    assert_eq!(job_state(db, m).await, ("none".to_owned(), Some("failed".to_owned()), 3, Some(ENGINE.to_owned())));
    assert_eq!(gpu_claim(&app, &key, 1).await, Vec::<i64>::new(), "failed jobs are not claimed");
}

#[tokio::test]
async fn uploads_are_checked() {
    let art = tempfile::tempdir().unwrap();
    let app = app_max(art.path(), 1 << 20).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (_, key) = worker_key(&app, "a").await;

    // No lease yet.
    let res = upload(&app, &key, m, mp4(b"")).await;
    assert_eq!(res.status(), 409);
    assert_eq!(gpu_claim(&app, &key, 1).await, vec![m]);

    let big = mp4(&vec![0u8; (1 << 20) + 1 - 16]);
    assert_eq!(big.len(), (1 << 20) + 1);
    assert_eq!(upload(&app, &key, m, big).await.status(), 413);
    let res = upload(&app, &key, m, b"hello".to_vec()).await;
    assert_eq!(res.status(), 400);
    assert_eq!(code(res).await, "not_mp4");
    let mut bad_box = mp4(b"");
    bad_box[3] = 200; // the box is longer than the body
    let res = upload(&app, &key, m, bad_box).await;
    assert_eq!(code(res).await, "not_mp4");
    let res = put_clip(&app, &key, m, mp4(b""), &"0".repeat(64)).await;
    assert_eq!(res.status(), 400);
    assert_eq!(code(res).await, "sha");
    let res = reqwest::Client::new()
        .put(format!("{}/v1/clips/{m}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .body(mp4(b""))
        .send()
        .await
        .unwrap();
    assert_eq!(code(res).await, "sha", "no sha header");
    assert_eq!(job_state(db, m).await.0, "rendering");

    let body = mp4(b"a clip");
    let sha = sha_hex(&body);
    let res = put_clip(&app, &key, m, body.clone(), &sha.to_uppercase()).await;
    assert_eq!(res.status(), 200);
    let row: (String, Option<String>, Option<String>, Option<i64>, Option<String>) =
        sqlx::query_as("SELECT state, file, sha256, bytes, reason FROM card_clips WHERE moment_id = ?")
            .bind(m)
            .fetch_one(db)
            .await
            .unwrap();
    let name = format!("{m}-{}.mp4", &sha[..12]);
    assert_eq!(row, ("ready".to_owned(), Some(name.clone()), Some(sha), Some(body.len() as i64), None));
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    assert_eq!(std::fs::read(dir.join(&name)).unwrap(), body);
    let names: Vec<String> =
        std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(names, [name], "no temporary file left");
}

#[tokio::test]
async fn the_replay_goes_only_to_the_lease_holder() {
    replay_to_the_lease_holder(false).await;
}

#[tokio::test]
async fn the_replay_goes_only_to_the_lease_holder_from_a_slpz() {
    replay_to_the_lease_holder(true).await;
}

async fn replay_to_the_lease_holder(compressed: bool) {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    if compressed {
        compress_all(&app);
    }
    let (_, ka) = worker_key(&app, "a").await;
    let (_, kb) = worker_key(&app, "b").await;
    let get = |key: String| {
        let url = format!("{}/v1/clips/{m}/replay", app.url);
        async move { reqwest::Client::new().get(url).header("authorization", format!("Bearer {key}")).send().await.unwrap() }
    };

    assert_eq!(get(ka.clone()).await.status(), 404, "not claimed yet");
    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    let res = get(ka.clone()).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()["content-type"], "application/octet-stream");
    assert_eq!(res.bytes().await.unwrap().to_vec(), kill_replay(100.0));
    assert_eq!(get(kb.clone()).await.status(), 404);
    let res = reqwest::Client::new().get(format!("{}/v1/clips/{m}/replay", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 401);
    age_claim(db, m, 121).await;
    assert_eq!(get(ka).await.status(), 404, "the lease ran out");
}

#[tokio::test]
async fn organisers_see_connected_workers() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let (ida, ka) = worker_key(&app, "desktop").await;
    let (idb, kb) = worker_key(&app, "laptop").await;

    assert_eq!(gpu_claim(&app, &ka, 1).await, vec![m]);
    assert_eq!(heartbeat(&app, &ka, &[m]).await["held"], json!([m]));
    assert_eq!(gpu_claim(&app, &kb, 2).await, Vec::<i64>::new());
    sqlx::query("UPDATE clip_worker_keys SET last_heartbeat_at = last_heartbeat_at - 300 WHERE id = ?")
        .bind(idb)
        .execute(db)
        .await
        .unwrap();

    let res = app.as_to().get("/v1/admin/clips/workers").await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    let w = v["workers"].as_array().unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!(w[0]["id"], ida);
    assert_eq!(w[0]["name"], "desktop");
    assert_eq!(w[0]["online"], true);
    assert_eq!(w[0]["jobs"], json!([m]));
    assert_eq!(w[0]["caps"], json!(["gpu", "nvenc"]));
    assert_eq!(w[0]["slots"], 1);
    assert_eq!(w[0]["engine"], ENGINE);
    assert_eq!(w[0]["revoked"], false);
    assert_eq!(w[0]["done_total"], 0);
    assert_eq!(w[0]["jobs_per_min"], 0.0);
    assert!(w[0]["last_heartbeat_at"].is_i64());
    assert_eq!(w[1]["id"], idb);
    assert_eq!(w[1]["name"], "laptop");
    assert_eq!(w[1]["online"], false);
    assert_eq!(w[1]["jobs"], json!([]));
    assert_eq!(w[1]["slots"], 2);

    // A finished upload counts toward jobs per minute.
    assert_eq!(upload(&app, &ka, m, mp4(b"x")).await.status(), 200);
    let v: Value = app.as_to().get("/v1/admin/clips/workers").await.json().await.unwrap();
    assert_eq!(v["workers"][0]["jobs"], json!([]));
    assert_eq!(v["workers"][0]["done_total"], 1);
    assert_eq!(v["workers"][0]["jobs_per_min"], 0.1);

    // Not for a worker key.
    let res = reqwest::Client::new()
        .get(format!("{}/v1/admin/clips/workers", app.url))
        .header("authorization", format!("Bearer {ka}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
}

#[tokio::test]
async fn worker_routes_are_off_without_the_ladder() {
    let app = TestApp::spawn(|_| {}).await;
    let key = format!("cw_{}", "0".repeat(64));
    assert_eq!(app.as_to().get("/v1/admin/clips/workers").await.status(), 404);
    let hb = json!({ "jobs": [], "engine": ENGINE, "slots": 1, "caps": [] });
    assert_eq!(bearer_post(&app, "/v1/clips/heartbeat", Some(&key), hb).await.status(), 404);
    assert_eq!(fail(&app, &key, 1, "error").await.status(), 404);
    assert_eq!(upload(&app, &key, 1, mp4(b"")).await.status(), 404);
    let res = reqwest::Client::new().get(format!("{}/v1/clips/1/replay", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 404);
}

// --- Serving clips (Task 5) ---

/// As [`app`], with `[identity]` (a fake identity provider), so a request can be signed in.
async fn app_web(art: &Path) -> TestApp {
    std::fs::write(art.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    let dir = art.to_owned();
    TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir });
    })
    .await
}

/// Marks `moment`'s job `ready` with `body` on disk, the way an upload leaves it.
async fn ready_clip(app: &TestApp, moment: i64, body: &[u8]) {
    let sha = sha_hex(body);
    let name = format!("{moment}-{}.mp4", &sha[..12]);
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(&name), body).unwrap();
    sqlx::query("UPDATE card_clips SET state = 'ready', file = ?, sha256 = ?, bytes = ? WHERE moment_id = ?")
        .bind(&name)
        .bind(&sha)
        .bind(body.len() as i64)
        .bind(moment)
        .execute(&app.state.db)
        .await
        .unwrap();
}

/// `GET path`, signed out, with `Range: range` when given.
async fn get_clip(app: &TestApp, path: &str, range: Option<&str>) -> reqwest::Response {
    let mut req = reqwest::Client::new().get(format!("{}{path}", app.url));
    if let Some(r) = range {
        req = req.header("range", r);
    }
    req.send().await.unwrap()
}

fn hdr<'a>(res: &'a reqwest::Response, name: &str) -> &'a str {
    res.headers().get(name).map_or("", |v| v.to_str().unwrap())
}

#[tokio::test]
async fn a_ready_clip_streams_with_ranges() {
    let art = tempfile::tempdir().unwrap();
    let app = app_web(art.path()).await;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let body = mp4(b"0123456789abcdefghijklmnopqrstuvwxyz");
    let len = body.len();
    ready_clip(&app, m, &body).await;
    let path = format!("/cards/clip/{m}.mp4");

    // [RF 3] Safari/iOS needs byte ranges.
    let res = get_clip(&app, &path, None).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "accept-ranges"), "bytes");
    assert_eq!(hdr(&res, "content-type"), "video/mp4");
    assert_eq!(hdr(&res, "content-length"), len.to_string());
    assert_eq!(hdr(&res, "cross-origin-resource-policy"), "same-origin");
    assert_eq!(hdr(&res, "x-content-type-options"), "nosniff");
    assert_eq!(hdr(&res, "vary"), "Cookie");
    assert_eq!(hdr(&res, "cache-control"), "public, max-age=300");
    assert_eq!(res.bytes().await.unwrap().as_ref(), body.as_slice());

    let res = get_clip(&app, &path, Some("bytes=0-9")).await;
    assert_eq!(res.status(), 206);
    assert_eq!(hdr(&res, "content-range"), format!("bytes 0-9/{len}"));
    assert_eq!(hdr(&res, "accept-ranges"), "bytes");
    assert_eq!(hdr(&res, "content-type"), "video/mp4");
    assert_eq!(hdr(&res, "content-length"), "10");
    assert_eq!(res.bytes().await.unwrap().as_ref(), &body[..10]);

    let res = get_clip(&app, &path, Some("bytes=20-")).await;
    assert_eq!(res.status(), 206);
    assert_eq!(hdr(&res, "content-range"), format!("bytes 20-{}/{len}", len - 1));
    assert_eq!(res.bytes().await.unwrap().as_ref(), &body[20..]);

    let res = get_clip(&app, &path, Some("bytes=-5")).await;
    assert_eq!(res.status(), 206);
    assert_eq!(hdr(&res, "content-range"), format!("bytes {}-{}/{len}", len - 5, len - 1));
    assert_eq!(res.bytes().await.unwrap().as_ref(), &body[len - 5..]);

    // An end past the file is cut to it.
    let res = get_clip(&app, &path, Some("bytes=30-9999")).await;
    assert_eq!(res.status(), 206);
    assert_eq!(hdr(&res, "content-range"), format!("bytes 30-{}/{len}", len - 1));
    assert_eq!(res.bytes().await.unwrap().as_ref(), &body[30..]);

    for unsatisfiable in [format!("bytes={len}-"), format!("bytes={}-{}", len + 5, len + 9), "bytes=-0".to_owned()] {
        let res = get_clip(&app, &path, Some(&unsatisfiable)).await;
        assert_eq!(res.status(), 416, "{unsatisfiable}");
        assert_eq!(hdr(&res, "content-range"), format!("bytes */{len}"), "{unsatisfiable}");
        // A 416 is never cached, and carries no tag of the file.
        assert_eq!(hdr(&res, "cache-control"), "no-store", "{unsatisfiable}");
        assert_eq!(hdr(&res, "etag"), "", "{unsatisfiable}");
    }

    // `If-Range` with this file's tag keeps the range; any other tag gets the whole file.
    let tag = format!("\"{}\"", sha_hex(&body));
    assert_eq!(hdr(&get_clip(&app, &path, None).await, "etag"), tag);
    let if_range = |t: String| {
        reqwest::Client::new().get(format!("{}{path}", app.url)).header("range", "bytes=0-9").header("if-range", t).send()
    };
    let res = if_range(tag.clone()).await.unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap().as_ref(), &body[..10]);
    let res = if_range("\"x\"".to_owned()).await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), body.as_slice());

    // A range it does not serve (several, another unit, nonsense) gets the whole file.
    for whole in ["bytes=0-1,4-5", "items=0-1", "bytes=x-y", "bytes=5-2"] {
        let res = get_clip(&app, &path, Some(whole)).await;
        assert_eq!(res.status(), 200, "{whole}");
        assert_eq!(res.bytes().await.unwrap().as_ref(), body.as_slice(), "{whole}");
    }

    // HEAD: the headers, no body.
    let res = reqwest::Client::new().head(format!("{}{path}", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "content-length"), len.to_string());
    assert_eq!(hdr(&res, "accept-ranges"), "bytes");

    // RFC 9110 §14.2: a Range on anything but GET is ignored.
    let res = reqwest::Client::new().head(format!("{}{path}", app.url)).header("range", "bytes=0-9").send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "content-length"), len.to_string());
    assert_eq!(hdr(&res, "content-range"), "");
}

#[tokio::test]
async fn an_opt_out_hides_the_clip_from_outsiders_even_after_it_is_ready() {
    let art = tempfile::tempdir().unwrap();
    let app = app_web(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let m = job(&app, s1, set1, a, 1).await;
    let body = mp4(b"a clip");
    ready_clip(&app, m, &body).await;
    let path = format!("/cards/clip/{m}.mp4");
    let outsider = app.web(&TestWeb::player("c"));
    let (pa, pb) = (app.web(&TestWeb::player("a")), app.web(&TestWeb::player("b")));

    let mut conn = db.acquire().await.unwrap();
    assert_eq!(clips::visible(&mut conn, m, None).await.unwrap(), Some(true));
    assert_eq!(clips::visible(&mut conn, m + 1000, None).await.unwrap(), None);
    drop(conn);

    let res = get_clip(&app, &path, None).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "cache-control"), "public, max-age=300");
    let res = outsider.get(&path).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "cache-control"), "public, max-age=300");

    // [RF 2] b turns public recaps off after the clip is ready.
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE sub = 'b'").execute(db).await.unwrap();
    let b: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = 'b'").fetch_one(db).await.unwrap();
    let c: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = 'c'").fetch_one(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert_eq!(clips::visible(&mut conn, m, None).await.unwrap(), Some(false));
    assert_eq!(clips::visible(&mut conn, m, Some(c)).await.unwrap(), Some(false));
    assert_eq!(clips::visible(&mut conn, m, Some(a)).await.unwrap(), Some(true));
    assert_eq!(clips::visible(&mut conn, m, Some(b)).await.unwrap(), Some(true));
    drop(conn);

    for res in [get_clip(&app, &path, None).await, get_clip(&app, &path, Some("bytes=0-3")).await, outsider.get(&path).await] {
        assert_eq!(res.status(), 404);
        let cache = hdr(&res, "cache-control");
        assert!(!cache.contains("public"), "{cache}");
        assert!(cache.contains("no-store"), "{cache}");
        assert_eq!(hdr(&res, "vary"), "Cookie");
    }
    for p in [&pa, &pb] {
        let res = p.get(&path).await;
        assert_eq!(res.status(), 200);
        assert_eq!(hdr(&res, "cache-control"), "private, no-store");
        assert_eq!(hdr(&res, "vary"), "Cookie");
        assert_eq!(res.bytes().await.unwrap().as_ref(), body.as_slice());
        let res = p.request(reqwest::Method::GET, &path, &[]).header("range", "bytes=0-3").send().await.unwrap();
        assert_eq!(res.status(), 206);
        assert_eq!(hdr(&res, "cache-control"), "private, no-store");
    }
}

#[tokio::test]
async fn queued_or_unknown_clips_are_404() {
    let art = tempfile::tempdir().unwrap();
    let app = app_web(art.path()).await;
    let db = &app.state.db;
    let (s1, set1, _, _, a) = two_seasons(&app).await;
    let queued = job(&app, s1, set1, a, 1).await;
    let none = job(&app, s1, set1, a, 2).await;
    sqlx::query("UPDATE card_clips SET state = 'none', reason = 'not_exact' WHERE moment_id = ?")
        .bind(none)
        .execute(db)
        .await
        .unwrap();
    let ready = job(&app, s1, set1, a, 3).await;
    ready_clip(&app, ready, &mp4(b"ready")).await;
    // A file on disk for a job that is not ready is never served.
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    std::fs::write(dir.join(format!("{queued}-000000000000.mp4")), mp4(b"stale")).unwrap();
    // A ready row whose file is gone.
    let gone = job(&app, s1, set1, a, 4).await;
    ready_clip(&app, gone, &mp4(b"gone")).await;
    let name: String = sqlx::query_scalar("SELECT file FROM card_clips WHERE moment_id = ?").bind(gone).fetch_one(db).await.unwrap();
    std::fs::remove_file(dir.join(name)).unwrap();

    assert_eq!(get_clip(&app, &format!("/cards/clip/{ready}.mp4"), None).await.status(), 200);
    let paths = [
        format!("/cards/clip/{queued}.mp4"),
        format!("/cards/clip/{none}.mp4"),
        format!("/cards/clip/{gone}.mp4"),
        "/cards/clip/9999.mp4".to_owned(),
        format!("/cards/clip/{ready}.mp4x"),
        format!("/cards/clip/{ready}"),
        format!("/cards/clip/+{ready}.mp4"),
        format!("/cards/clip/0{ready}.mp4"),
        format!("/cards/clip/{ready}-{}.mp4", &sha_hex(&mp4(b"ready"))[..12]),
        "/cards/clip/x.mp4".to_owned(),
        "/cards/clip/.mp4".to_owned(),
        "/cards/clip/-1.mp4".to_owned(),
        "/cards/clip/99999999999999999999.mp4".to_owned(),
    ];
    for p in &paths {
        let res = get_clip(&app, p, None).await;
        assert_eq!(res.status(), 404, "{p}");
        assert!(!hdr(&res, "cache-control").contains("public"), "{p}");
    }
}

#[tokio::test]
async fn clips_are_off_without_the_ladder() {
    let app = TestApp::spawn(|_| {}).await;
    assert_eq!(get_clip(&app, "/cards/clip/1.mp4", None).await.status(), 404);
}
