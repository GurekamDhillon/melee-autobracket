//! Ladder highlights (`highlights`): the automatic picker after a set is counted, the render gate,
//! a fake worker rendering one end to end, serving, listing, hiding and the 30-day purge.
//! Synthetic rows, dummy replay bytes and bodies, never real games or footage.

use autobracket_server::audit::Actor;
use autobracket_server::clips::{clip_name, HIGHLIGHT_NEEDS};
use autobracket_server::highlights::{self, pick};
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use winprob::{Swing, SwingKind};

const ENGINE: &str = "aaaaaaaaaaaa";

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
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

/// A set of `state` between `a` and `b`, ended at `ended`.
async fn set_of(db: &SqlitePool, season: i64, a: i64, b: i64, state: &str, ended: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (?, ?, ?, 'AAAA#001', 'BBBB#002', 3, ?, 2, 0, ?, 'played', 1, 1, ?) RETURNING id",
    )
    .bind(season)
    .bind(a)
    .bind(b)
    .bind(state)
    .bind(a)
    .bind(ended)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game `no` of `set` (ports 1 and 2, last frame 9000) with a dummy replay on disk.
async fn counted_game(app: &TestApp, set: i64, no: i64) -> i64 {
    let sha = format!("{:064x}", set * 100 + no);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, 0, 2, 0, 1, 0, 9000, 'test', ?, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{set}-{no}"))
    .bind(no)
    .bind(&sha)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{sha}.slp")), b"not a real replay").unwrap();
    id
}

fn sw(from: i32, port: u8, kind: SwingKind, delta: f32) -> Swing {
    Swing { from_frame: from, to_frame: from + 30, by_port: port, kind, delta }
}

/// The game's stored win% analysis, `done`, with `swings`.
async fn winprob(db: &SqlitePool, game: i64, swings: &[Swing]) {
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, model_id, series_json, swings_json, at)
         VALUES (?, 'done', 'm', '[]', ?, 1)",
    )
    .bind(game)
    .bind(serde_json::to_string(swings).unwrap())
    .execute(db)
    .await
    .unwrap();
}

struct World {
    a: i64,
    b: i64,
    set: i64,
}

/// A done set between new accounts `a` and `b` with two counted, analysed games: five swings,
/// of which the picker keeps game 1's best two and game 2's best.
async fn world(app: &TestApp) -> World {
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s = season(db).await;
    let set = set_of(db, s, a, b, "done", 100).await;
    let g1 = counted_game(app, set, 1).await;
    let g2 = counted_game(app, set, 2).await;
    winprob(
        db,
        g1,
        &[sw(1000, 1, SwingKind::Stock, 0.5), sw(3000, 2, SwingKind::Hit, 0.4), sw(5000, 1, SwingKind::Hit, 0.3)],
    )
    .await;
    winprob(db, g2, &[sw(1000, 2, SwingKind::Hit, 0.2), sw(3000, 1, SwingKind::Hit, 0.1)]).await;
    World { a, b, set }
}

async fn count(db: &SqlitePool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned())).fetch_one(db).await.unwrap()
}

async fn worker_key(app: &TestApp) -> String {
    let res = app.as_to().post_json("/v1/admin/clips/keys", &json!({ "label": "gpubox" })).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["key"].as_str().unwrap().to_owned()
}

async fn claim(app: &TestApp, key: &str) -> Vec<Value> {
    let res = reqwest::Client::new()
        .post(format!("{}/v1/clips/claim", app.url))
        .header("authorization", format!("Bearer {key}"))
        .json(&json!({ "engine": ENGINE, "slots": 8, "caps": HIGHLIGHT_NEEDS }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["jobs"].as_array().unwrap().clone()
}

fn sha_hex(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

async fn put(app: &TestApp, path: &str, key: &str, body: Vec<u8>) -> reqwest::Response {
    let sha = sha_hex(&body);
    reqwest::Client::new()
        .put(format!("{}{path}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .header("x-clip-sha256", sha)
        .body(body)
        .send()
        .await
        .unwrap()
}

fn mp4(tail: &[u8]) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 16];
    b.extend_from_slice(b"ftypisom");
    b.extend_from_slice(&[0, 0, 2, 0]);
    b.extend_from_slice(tail);
    b
}

fn jpeg(tail: &[u8]) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0];
    b.extend_from_slice(tail);
    b
}

/// A fake worker renders every claimable job: replay, poster, mp4 → the job ids it finished.
async fn render_all(app: &TestApp, key: &str) -> Vec<i64> {
    let mut done = Vec::new();
    for j in claim(app, key).await {
        let job = j["job"].as_i64().unwrap();
        let res = reqwest::Client::new()
            .get(format!("{}{}", app.url, j["replay"].as_str().unwrap()))
            .header("authorization", format!("Bearer {key}"))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(put(app, &format!("/v1/clips/jobs/{job}/poster"), key, jpeg(&job.to_be_bytes())).await.status(), 200);
        let res = put(app, &format!("/v1/clips/jobs/{job}"), key, mp4(&job.to_be_bytes())).await;
        assert_eq!(res.status(), 200);
        done.push(job);
    }
    done
}

#[tokio::test]
async fn a_done_set_gets_its_top_three_once() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let rows: Vec<(String, i64, i64, i64, Option<f64>)> = sqlx::query_as(
        "SELECT h.kind, g.game_no, h.subject_side, h.from_frame, h.score FROM highlights h
         JOIN ladder_games g ON g.id = h.game_id ORDER BY h.score DESC",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!((rows[0].0.as_str(), rows[0].1, rows[0].2, rows[0].3), ("auto_kill", 1, 0, 910));
    assert_eq!((rows[1].0.as_str(), rows[1].1, rows[1].2), ("auto_swing", 1, 1));
    assert_eq!((rows[2].0.as_str(), rows[2].1, rows[2].2), ("auto_swing", 2, 1));
    let jobs: Vec<(String, i64, String, i64)> = sqlx::query_as(
        "SELECT job_kind, prio, state, side FROM clip_jobs WHERE job_kind = 'highlight' ORDER BY id",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|j| j.1 == 1 && j.2 == "queued"), "{jobs:?}");
    let picks: (i64, i64) =
        sqlx::query_as("SELECT set_id, made FROM highlight_picks").fetch_one(db).await.unwrap();
    assert_eq!(picks, (w.set, 3));

    assert_eq!(pick::pick_sets(&app.state, 300).await.unwrap(), 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 3);
    assert_eq!(count(db, "SELECT COUNT(*) FROM clip_jobs").await, 3);
}

#[tokio::test]
async fn disputed_void_bracket_and_test_sets_get_none() {
    let app = app().await;
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s = season(db).await;
    for (state, bracket, test) in
        [("void", false, false), ("disputed", false, false), ("active", false, false), ("done", true, false), ("done", false, true)]
    {
        let set = set_of(db, s, a, b, state, 100).await;
        if bracket {
            sqlx::query("UPDATE ladder_sets SET event_id = 1, bracket_set = ? WHERE id = ?")
                .bind(set)
                .bind(set)
                .execute(db)
                .await
                .unwrap();
        }
        if test {
            sqlx::query("INSERT INTO test_data (kind, id) VALUES ('ladder_set', ?)").bind(set).execute(db).await.unwrap();
        }
        let g = counted_game(&app, set, 1).await;
        winprob(db, g, &[sw(1000, 1, SwingKind::Stock, 0.5)]).await;
    }
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlight_picks").await, 0);
}

#[tokio::test]
async fn a_set_waits_for_every_game_to_be_counted_and_analysed() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    let g3 = counted_game(&app, w.set, 3).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 0, "game 3 has no win% row yet");
    // A pending game holds the set back too.
    let g4 = counted_game(&app, w.set, 4).await;
    sqlx::query("UPDATE ladder_games SET state = 'pending' WHERE id = ?").bind(g4).execute(db).await.unwrap();
    sqlx::query("INSERT INTO game_winprob (game_id, state, reason, at) VALUES (?, 'unusable', 'x', 1)")
        .bind(g3)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 0, "game 4 is pending");
    sqlx::query("UPDATE ladder_games SET state = 'excluded' WHERE id = ?").bind(g4).execute(db).await.unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    // The unusable game gives no candidate; the others still do.
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 3);
}

#[tokio::test]
async fn a_missing_replay_gives_no_candidate_from_that_game() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    let sha = format!("{:064x}", w.set * 100 + 1);
    let path = app.state.cfg.replay_dir.join("ladder").join(w.set.to_string()).join(format!("{sha}.slp"));
    std::fs::remove_file(path).unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let games: Vec<i64> = sqlx::query_scalar(
        "SELECT g.game_no FROM highlights h JOIN ladder_games g ON g.id = h.game_id ORDER BY h.score DESC",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(games, vec![2, 2], "only game 2's two swings");
}

#[tokio::test]
async fn nothing_renders_when_every_use_is_off_for_either_player() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let key = worker_key(&app).await;
    sqlx::query("UPDATE accounts SET hl_list = 0, hl_share = 0, hl_feature = 0, hl_twitch = 0 WHERE id = ?")
        .bind(w.b)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(claim(&app, &key).await, Vec::<Value>::new());
    // opp_clip and live_onair are not uses: still nothing.
    sqlx::query("UPDATE accounts SET hl_opp_clip = 1, live_onair = 1 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    assert_eq!(claim(&app, &key).await, Vec::<Value>::new());
    sqlx::query("UPDATE accounts SET hl_twitch = 1 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    assert_eq!(claim(&app, &key).await.len(), 3);
    let _ = w.a;
}

#[tokio::test]
async fn a_fake_worker_renders_a_highlight_end_to_end() {
    let app = app().await;
    let db = &app.state.db;
    world(&app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let key = worker_key(&app).await;
    let done = render_all(&app, &key).await;
    assert_eq!(done.len(), 3);
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    for job in done {
        let (state, file): (String, String) =
            sqlx::query_as("SELECT state, file FROM clip_jobs WHERE id = ?").bind(job).fetch_one(db).await.unwrap();
        assert_eq!(state, "ready");
        let body = mp4(&job.to_be_bytes());
        assert_eq!(file, clip_name(job, &sha_hex(&body)));
        assert_eq!(std::fs::read(dir.join(&file)).unwrap(), body);
    }
    // The loaded clip is ready and visible on the list.
    let share: String = sqlx::query_scalar("SELECT share_id FROM highlights ORDER BY id LIMIT 1").fetch_one(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    let c = highlights::load(&mut conn, &share).await.unwrap().unwrap();
    assert!(c.facts.ready && c.file.is_some() && c.poster.is_some(), "{c:?}");
    assert!(highlights::may(&c, highlights::Use::List, None));
}

#[tokio::test]
async fn removing_test_data_removes_its_highlights_and_jobs() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    assert_eq!(count(db, "SELECT COUNT(*) FROM clip_jobs").await, 3);
    sqlx::query("INSERT INTO test_data (kind, id) VALUES ('ladder_set', ?)").bind(w.set).execute(db).await.unwrap();
    autobracket_server::testdata::remove(&app.state, &Actor::System).await.unwrap();
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlight_picks").await, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM clip_jobs").await, 0);
}
