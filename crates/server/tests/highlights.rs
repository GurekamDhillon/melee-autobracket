//! Ladder highlights (`highlights`): the automatic picker after a set is counted, the render gate,
//! a fake worker rendering one end to end, serving, listing, hiding and the 30-day purge.
//! Synthetic rows, scripted replays and dummy bodies, never real games or footage.

use autobracket_server::audit::Actor;
use autobracket_server::clips::{clip_name, HIGHLIGHT_NEEDS};
use autobracket_server::highlights::{self, pick};
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::{TestApp, TestWeb};
use replay::testkit::{punish_game, ScriptedPunish};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use winprob::{Swing, SwingKind};

const ENGINE: &str = "aaaaaaaaaaaa";

/// The app with a moments table loaded (every kind's points at 0, so every moment ranks 1.0 and
/// the picker's caps and variety decide), served as a local development model.
async fn app() -> TestApp {
    let models = tempfile::tempdir().unwrap().keep();
    let flat: std::collections::BTreeMap<stats_engine::moments::Kind, Vec<f32>> = stats_engine::moments::Kind::ALL
        .iter()
        .map(|&k| (k, vec![0.0; stats_engine::moments::MIN_POINTS]))
        .collect();
    let table = stats_engine::moments::Cdf::build(&flat, 101);
    std::fs::write(models.join("moments_cdf.json"), table.to_json()).unwrap();
    TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.models.dir = Some(models);
        cfg.models.serve_unapproved_locally = true;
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

fn punish(attacker: u8, start: i32, hits: u32, damage: f32, kill: bool) -> ScriptedPunish {
    ScriptedPunish { attacker, start, hits, damage, kill, offstage: false }
}

/// The scripted replay of game `no`. Game 1: a 6-hit combo of port 1 finishing port 2 off the
/// stage (72%), a 6-hit one of port 2 finishing port 1 off the stage (90%), and a 4-hit one of
/// port 1 with no kill (no moment). Every other game: a lone 1-hit kill of port 1 on the stage
/// (no moment) and a 5-hit combo of port 2 finishing port 1 off the stage (100%). Each
/// off-stage finish is an edgeguard; an earlier kill ranks higher within the kind.
fn script_of(no: i64) -> Vec<ScriptedPunish> {
    let off = |p: ScriptedPunish| ScriptedPunish { offstage: true, ..p };
    if no == 1 {
        vec![off(punish(1, 1000, 6, 12.0, true)), off(punish(2, 2000, 6, 15.0, true)), punish(1, 3000, 4, 10.0, false)]
    } else {
        vec![punish(1, 700, 1, 22.0, true), off(punish(2, 1500, 5, 20.0, true))]
    }
}

/// A counted game `no` of `set` (ports 1 and 2, last frame 9000) with its scripted replay on disk.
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
    std::fs::write(dir.join(format!("{sha}.slp")), punish_game(&script_of(no), 3400)).unwrap();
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

/// A done set between new accounts `a` and `b` with two counted, analysed games (see
/// [`script_of`]): five punishes, three of them edgeguards.
async fn world(app: &TestApp) -> World {
    world_of(app, "a", "b").await
}

/// [`world`] between new accounts `sa` and `sb` (in the first season).
async fn world_of(app: &TestApp, sa: &str, sb: &str) -> World {
    let db = &app.state.db;
    let (a, b) = (account(db, sa).await, account(db, sb).await);
    let s = match sqlx::query_scalar("SELECT id FROM ladder_seasons ORDER BY id LIMIT 1").fetch_optional(db).await.unwrap() {
        Some(id) => id,
        None => season(db).await,
    };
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
         JOIN ladder_games g ON g.id = h.game_id ORDER BY h.score DESC, h.id",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    // Edgeguards: lead 60 before the first hit.
    assert_eq!((rows[0].0.as_str(), rows[0].1, rows[0].2, rows[0].3), ("auto_kill", 1, 0, 940));
    // Equal percentiles (no data yet): the earlier kill first.
    assert_eq!((rows[1].0.as_str(), rows[1].1, rows[1].2), ("auto_kill", 1, 1));
    assert_eq!((rows[2].0.as_str(), rows[2].1, rows[2].2), ("auto_kill", 2, 1));
    let kinds: Vec<Option<String>> =
        sqlx::query_scalar("SELECT moment_kind FROM highlights").fetch_all(db).await.unwrap();
    assert!(kinds.iter().all(|k| k.as_deref() == Some("edgeguard")), "{kinds:?}");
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
        "SELECT g.game_no FROM highlights h JOIN ladder_games g ON g.id = h.game_id ORDER BY h.score DESC, h.id",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(games, vec![2], "only game 2's combo");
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

// --- Serving, listing, hide/unhide and the purge (Task 6) ---

/// A world whose three highlights are rendered → `(world, the best one's id and share id)`.
async fn ready(app: &TestApp) -> (World, i64, String) {
    let w = world(app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let key = worker_key(app).await;
    assert_eq!(render_all(app, &key).await.len(), 3);
    let (id, share): (i64, String) = sqlx::query_as("SELECT id, share_id FROM highlights ORDER BY score DESC, id LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    (w, id, share)
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap()
}

async fn status(app: &TestApp, path: &str) -> u16 {
    get(app, path).await.status().as_u16()
}

/// A GET as signed-in `sub`.
async fn status_as(app: &TestApp, sub: &str, path: &str) -> u16 {
    let web = app.web(&TestWeb::player(sub));
    web.request(reqwest::Method::GET, path, &[]).send().await.unwrap().status().as_u16()
}

/// The share ids `/v1/highlights` lists (with `query`).
async fn listed(app: &TestApp, query: &str) -> Vec<String> {
    let res = get(app, &format!("/v1/highlights{query}")).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["clips"].as_array().unwrap().iter().map(|c| c["share_id"].as_str().unwrap().to_owned()).collect()
}

fn hdr(res: &reqwest::Response, name: &str) -> String {
    res.headers().get(name).map_or(String::new(), |v| v.to_str().unwrap().to_owned())
}

async fn hide(app: &TestApp, id: i64, now: i64) -> bool {
    let mut conn = app.state.db.acquire().await.unwrap();
    highlights::hide(&mut conn, id, 1, now).await.unwrap()
}

async fn unhide(app: &TestApp, id: i64, now: i64) -> bool {
    let mut conn = app.state.db.acquire().await.unwrap();
    highlights::unhide(&mut conn, id, now).await.unwrap()
}

/// Every address of clip `s` and whether each answers 200.
async fn reach(app: &TestApp, s: &str) -> [u16; 5] {
    [
        status(app, &format!("/clips/{s}.mp4")).await,
        status(app, &format!("/clips/{s}.jpg")).await,
        status(app, &format!("/highlights/media/{s}.mp4")).await,
        status(app, &format!("/highlights/media/{s}.jpg")).await,
        status(app, &format!("/v1/highlights/{s}")).await,
    ]
}

#[tokio::test]
async fn a_ready_clip_is_served_by_share_link_and_listed() {
    let app = app().await;
    let (w, _, s) = ready(&app).await;
    let res = get(&app, &format!("/clips/{s}.mp4")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "content-type"), "video/mp4");
    assert_eq!(hdr(&res, "vary"), "Cookie");
    assert!(!hdr(&res, "etag").is_empty());
    let res = reqwest::Client::new()
        .get(format!("{}/clips/{s}.mp4", app.url))
        .header("range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(res.bytes().await.unwrap().as_ref(), &[0, 0, 0, 16]);
    let res = get(&app, &format!("/clips/{s}.jpg")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "content-type"), "image/jpeg");
    let res = get(&app, &format!("/clips/{s}.mp4?download=1")).await;
    assert_eq!(hdr(&res, "content-disposition"), format!("attachment; filename=\"melee-rs-{s}.mp4\""));
    assert_eq!(reach(&app, &s).await, [200; 5]);

    let all = listed(&app, "").await;
    assert_eq!(all.len(), 3);
    assert!(all.contains(&s));
    let res = get(&app, &format!("/v1/highlights/{s}")).await;
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["share_id"], s.as_str());
    assert_eq!(v["kind"], "auto_kill");
    assert_eq!(v["media"], format!("/clips/{s}.mp4"));
    assert_eq!(v["poster"], format!("/clips/{s}.jpg"));
    assert_eq!(v["players"][0]["id"], w.a);
    assert_eq!(v["players"][1]["id"], w.b);
    assert_eq!(v["players"][0]["char"], 0);
    assert_eq!(v["subject"], 0);
    assert_eq!(v["game_no"], 1);
    assert!(v["duration_frames"].as_i64().unwrap() > 0);
    assert!(!v.to_string().contains("AAAA#001"), "never a connect code");
    // The list points at the list's own addresses.
    let res = get(&app, "/v1/highlights").await;
    let v: Value = res.json().await.unwrap();
    assert!(v["clips"][0]["media"].as_str().unwrap().starts_with("/highlights/media/"));
    assert_eq!(v["next"], Value::Null);
    // Filters.
    assert_eq!(listed(&app, &format!("?player={}", w.a)).await.len(), 3);
    assert_eq!(listed(&app, "?player=999").await.len(), 0);
    assert_eq!(listed(&app, "?char=2").await.len(), 3);
    assert_eq!(listed(&app, "?char=9").await.len(), 0);
    // Unknown or malformed addresses.
    for path in ["/clips/abc.mp4", "/clips/0123456789abcdef0123456789abcdef.mp4", &format!("/clips/{s}.png")] {
        assert_eq!(status(&app, path).await, 404, "{path}");
    }
}

#[tokio::test]
async fn the_list_pages_by_highlight_id() {
    let app = app().await;
    let (_, id, s) = ready(&app).await;
    let all = listed(&app, "").await;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM highlights ORDER BY id DESC").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(all.len(), ids.len());
    let older = listed(&app, &format!("?before={}", ids[0])).await;
    assert_eq!(older, all[1..].to_vec());
    let _ = (id, s);
}

#[tokio::test]
async fn a_hidden_clip_is_404_everywhere_even_with_a_cached_etag() {
    let app = app().await;
    let (_, id, s) = ready(&app).await;
    let res = get(&app, &format!("/clips/{s}.mp4")).await;
    let etag = hdr(&res, "etag");
    assert!(etag.starts_with('"'));
    assert!(hide(&app, id, 1000).await);
    assert!(!hide(&app, id, 1000).await, "already hidden");
    let res = reqwest::Client::new()
        .get(format!("{}/clips/{s}.mp4", app.url))
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404, "not 304");
    assert_eq!(hdr(&res, "cache-control"), "no-store");
    assert_eq!(reach(&app, &s).await, [404; 5]);
    assert!(!listed(&app, "").await.contains(&s));
    assert_eq!(status_as(&app, "a", &format!("/clips/{s}.mp4")).await, 404, "a set player too");
    assert!(unhide(&app, id, 1100).await);
    assert_eq!(reach(&app, &s).await, [200; 5]);
}

#[tokio::test]
async fn a_set_resolved_void_or_disputed_later_hides_its_clips() {
    let app = app().await;
    let (w, _, s) = ready(&app).await;
    for state in ["void", "disputed"] {
        sqlx::query("UPDATE ladder_sets SET state = ? WHERE id = ?").bind(state).bind(w.set).execute(&app.state.db).await.unwrap();
        assert_eq!(reach(&app, &s).await, [404; 5], "{state}");
        assert_eq!(listed(&app, "").await, Vec::<String>::new(), "{state}");
        assert_eq!(status_as(&app, "a", &format!("/clips/{s}.mp4")).await, 404);
    }
    sqlx::query("UPDATE ladder_sets SET state = 'done' WHERE id = ?").bind(w.set).execute(&app.state.db).await.unwrap();
    assert_eq!(reach(&app, &s).await, [200; 5]);
}

#[tokio::test]
async fn share_off_is_404_except_to_the_two_players() {
    let app = app().await;
    let (w, _, s) = ready(&app).await;
    sqlx::query("UPDATE accounts SET hl_share = 0 WHERE id = ?").bind(w.b).execute(&app.state.db).await.unwrap();
    assert_eq!(reach(&app, &s).await, [404, 404, 200, 200, 404], "the list's media still plays");
    for path in [format!("/clips/{s}.mp4"), format!("/clips/{s}.jpg"), format!("/v1/highlights/{s}")] {
        assert_eq!(status_as(&app, "a", &path).await, 200, "{path}");
        assert_eq!(status_as(&app, "b", &path).await, 200, "{path}");
        assert_eq!(status_as(&app, "stranger", &path).await, 404, "{path}");
    }
    assert!(listed(&app, "").await.contains(&s));
}

#[tokio::test]
async fn list_off_drops_the_clip_from_the_list_and_media() {
    let app = app().await;
    let (w, _, s) = ready(&app).await;
    sqlx::query("UPDATE accounts SET hl_list = 0 WHERE id = ?").bind(w.a).execute(&app.state.db).await.unwrap();
    assert_eq!(listed(&app, "").await, Vec::<String>::new());
    assert_eq!(reach(&app, &s).await, [200, 200, 404, 404, 200], "the share link still works");
    // A featured clip still plays from the media address (the strips), list or not.
    sqlx::query("UPDATE highlights SET featured_at = 1, feature_rank = 1 WHERE share_id = ?")
        .bind(&s)
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(status(&app, &format!("/highlights/media/{s}.mp4")).await, 200);
}

#[tokio::test]
async fn the_list_and_the_single_check_agree() {
    let app = app().await;
    let (w, id, s) = ready(&app).await;
    let db = &app.state.db;
    for n in 0..16u8 {
        let (a_list, b_list, hidden, void) = (n & 1 != 0, n & 2 != 0, n & 4 != 0, n & 8 != 0);
        sqlx::query("UPDATE accounts SET hl_list = ? WHERE id = ?").bind(a_list).bind(w.a).execute(db).await.unwrap();
        sqlx::query("UPDATE accounts SET hl_list = ? WHERE id = ?").bind(b_list).bind(w.b).execute(db).await.unwrap();
        sqlx::query("UPDATE highlights SET hidden_at = ? WHERE id = ?")
            .bind(hidden.then_some(5_i64))
            .bind(id)
            .execute(db)
            .await
            .unwrap();
        sqlx::query("UPDATE ladder_sets SET state = ? WHERE id = ?")
            .bind(if void { "void" } else { "done" })
            .bind(w.set)
            .execute(db)
            .await
            .unwrap();
        let mut conn = db.acquire().await.unwrap();
        let c = highlights::load(&mut conn, &s).await.unwrap().unwrap();
        let single = highlights::visible(&c.facts, highlights::Use::List, &c.prefs.0, &c.prefs.1);
        assert_eq!(single, a_list && b_list && !hidden && !void, "case {n}");
        assert_eq!(listed(&app, "").await.contains(&s), single, "case {n}");
    }
}

#[tokio::test]
async fn hidden_files_are_purged_after_thirty_days_and_unhide_re_queues() {
    let app = app().await;
    let db = &app.state.db;
    let (_, id, s) = ready(&app).await;
    let (job, file, poster): (i64, String, String) =
        sqlx::query_as("SELECT id, file, poster FROM clip_jobs WHERE job_kind = 'highlight' AND ref_id = ?")
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap();
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    let t = 1_000_000;
    assert!(hide(&app, id, t).await);
    assert_eq!(highlights::purge_hidden(&app.state, t + highlights::PURGE_AFTER_SECS - 1).await.unwrap(), 0);
    assert!(dir.join(&file).exists());
    assert_eq!(highlights::purge_hidden(&app.state, t + highlights::PURGE_AFTER_SECS).await.unwrap(), 1);
    assert!(!dir.join(&file).exists());
    assert!(!dir.join(&poster).exists());
    let row: (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("SELECT state, reason, file, poster FROM clip_jobs WHERE id = ?").bind(job).fetch_one(db).await.unwrap();
    assert_eq!(row, ("none".to_owned(), Some("purged".to_owned()), None, None));
    assert_eq!(highlights::purge_hidden(&app.state, t + 2 * highlights::PURGE_AFTER_SECS).await.unwrap(), 0, "once");
    // The other clips were not touched.
    assert_eq!(count(db, "SELECT COUNT(*) FROM clip_jobs WHERE state = 'ready'").await, 2);
    assert!(unhide(&app, id, t + highlights::PURGE_AFTER_SECS + 5).await);
    let row: (String, i64, Option<String>) =
        sqlx::query_as("SELECT state, attempts, reason FROM clip_jobs WHERE id = ?").bind(job).fetch_one(db).await.unwrap();
    assert_eq!(row, ("queued".to_owned(), 0, None));
    assert_eq!(reach(&app, &s).await, [404; 5], "not ready until it renders again");
}

#[tokio::test]
async fn media_is_never_publicly_cached() {
    let app = app().await;
    let (_, id, s) = ready(&app).await;
    for path in [format!("/clips/{s}.mp4"), format!("/clips/{s}.jpg"), format!("/highlights/media/{s}.mp4")] {
        let res = get(&app, &path).await;
        assert_eq!(res.status(), 200);
        assert_eq!(hdr(&res, "cache-control"), "private, no-cache", "{path}");
    }
    assert!(hide(&app, id, 5).await);
    for path in [format!("/clips/{s}.mp4"), format!("/highlights/media/{s}.mp4"), format!("/v1/highlights/{s}")] {
        let res = get(&app, &path).await;
        assert_eq!(res.status(), 404);
        assert_eq!(hdr(&res, "cache-control"), "no-store", "{path}");
    }
}

#[tokio::test]
async fn the_highlights_loop_runs_without_a_win_model() {
    // The test app has no win% model, so the recap worker does not run; the highlights loop
    // (off in the test kit, started here as the server starts it with `[ladder]`) does.
    let app = app().await;
    let db = &app.state.db;
    let (_, id, _) = ready(&app).await;
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE highlights SET hidden_at = ?, hidden_by = 1 WHERE id = ?")
        .bind(now - highlights::PURGE_AFTER_SECS - 60)
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    // A second done set, analysed, not yet picked.
    let w2 = world_of(&app, "c", "d").await;
    highlights::start(&app.state);
    let mut done = false;
    for _ in 0..100 {
        let purged = count(db, &format!(
            "SELECT COUNT(*) FROM clip_jobs WHERE job_kind = 'highlight' AND ref_id = {id} AND reason = 'purged'"
        ))
        .await;
        let picked = count(db, &format!("SELECT COUNT(*) FROM highlight_picks WHERE set_id = {}", w2.set)).await;
        if purged == 1 && picked == 1 {
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(done, "the loop purged the hidden clip and picked the new set");
}

#[tokio::test]
async fn a_set_with_nothing_above_the_floor_makes_no_highlight() {
    let app = app().await;
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s = season(db).await;
    let set = set_of(db, s, a, b, "done", 100).await;
    let g = counted_game(&app, set, 1).await;
    // Replace the replay by one of lone kills and a small combo.
    let sha = format!("{:064x}", set * 100 + 1);
    let path = app.state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{sha}.slp"));
    std::fs::write(
        path,
        punish_game(&[punish(1, 700, 1, 22.0, true), punish(2, 1500, 1, 30.0, true), punish(1, 2500, 4, 8.0, false)], 3400),
    )
    .unwrap();
    // Big stored swings do not make a lone kill a highlight.
    winprob(db, g, &[sw(700, 1, SwingKind::Stock, 0.2), sw(1500, 2, SwingKind::Stock, 0.2)]).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1, "the set is taken once");
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM clip_jobs").await, 0);
    assert_eq!(count(db, "SELECT made FROM highlight_picks").await, 0);
}

#[tokio::test]
async fn hl_auto_off_on_either_account_skips_the_set() {
    let app = app().await;
    let db = &app.state.db;
    let w = world(&app).await;
    assert_eq!(count(db, "SELECT COUNT(*) FROM accounts WHERE hl_auto_off = 1").await, 0, "off by default");
    sqlx::query("UPDATE accounts SET hl_auto_off = 1 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 0);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlight_picks").await, 0);
    // Cleared again, it is picked.
    sqlx::query("UPDATE accounts SET hl_auto_off = 0 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    sqlx::query("UPDATE accounts SET hl_auto_off = 1 WHERE id = ?").bind(w.a).execute(db).await.unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 0, "side a counts too");
    sqlx::query("UPDATE accounts SET hl_auto_off = 0 WHERE id = ?").bind(w.a).execute(db).await.unwrap();
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    assert_eq!(count(db, "SELECT COUNT(*) FROM highlights").await, 3);
}

// --- "Clip this" (Task 8) ---

/// A done set between `a` and `b` that ended now, with game 1 counted (last frame 9000) and
/// analysed (`series`) → `(set, game id)`.
async fn fresh_set(app: &TestApp, analysed: Option<&str>) -> (World, i64) {
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s = season(db).await;
    let now = autobracket_server::db::now_unix();
    let set = set_of(db, s, a, b, "done", now).await;
    let g = counted_game(app, set, 1).await;
    if let Some(series) = analysed {
        sqlx::query(
            "INSERT INTO game_winprob (game_id, state, model_id, series_json, swings_json, at) VALUES (?, 'done', 'm', ?, '[]', 1)",
        )
        .bind(g)
        .bind(series)
        .execute(db)
        .await
        .unwrap();
    }
    (World { a, b, set }, g)
}

const SERIES: &str = r#"{"lower_port":1,"points":[[0,0.5],[600,0.7],[1200,0.4]]}"#;

fn clips_path(set: i64) -> String {
    format!("/ladder/api/sets/{set}/games/1/clips")
}

async fn clip(app: &TestApp, sub: &str, set: i64, from: i32, to: i32) -> reqwest::Response {
    app.web(&TestWeb::player(sub)).post_json(&clips_path(set), &json!({ "from": from, "to": to })).await
}

async fn code(res: reqwest::Response) -> (u16, String) {
    let status = res.status().as_u16();
    let v: Value = res.json().await.unwrap_or(Value::Null);
    (status, v["code"].as_str().unwrap_or("").to_owned())
}

#[tokio::test]
async fn a_player_clips_their_own_game() {
    let app = app().await;
    let db = &app.state.db;
    let (w, g) = fresh_set(&app, Some(SERIES)).await;
    let res = clip(&app, "b", w.set, 1000, 1300).await;
    assert_eq!(res.status(), 201);
    let v: Value = res.json().await.unwrap();
    let share = v["share_id"].as_str().unwrap().to_owned();
    let row: (String, Option<i64>, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT kind, by_account, subject_side, from_frame, to_frame, game_id FROM highlights WHERE share_id = ?",
    )
    .bind(&share)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(row, ("player".to_owned(), Some(w.b), 1, 1000, 1300, g));
    let job: (i64, String) = sqlx::query_as(
        "SELECT j.prio, j.state FROM clip_jobs j JOIN highlights h ON h.id = j.ref_id AND j.job_kind = 'highlight'
         WHERE h.share_id = ?",
    )
    .bind(&share)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(job, (0, "queued".to_owned()));
    let res = app.web(&TestWeb::player("b")).get(&clips_path(w.set)).await;
    assert_eq!(res.status(), 200);
    let t: Value = res.json().await.unwrap();
    assert_eq!(t["mine"][0]["share_id"], share.as_str());
    assert_eq!(t["mine"][0]["state"], "queued");
    assert_eq!((t["used"].as_i64(), t["limit"].as_i64()), (Some(1), Some(5)));
    assert_eq!(t["series"], json!([[0, 0.5], [600, 0.7], [1200, 0.4]]));
    assert_eq!((t["lower_port"].as_i64(), t["side_a_port"].as_i64()), (Some(1), Some(1)));
    assert_eq!((t["first_frame"].as_i64(), t["last_frame"].as_i64()), (Some(-123), Some(9000)));
    // The other player's view has none of b's clips as theirs.
    let t: Value = app.web(&TestWeb::player("a")).get(&clips_path(w.set)).await.json().await.unwrap();
    assert_eq!(t["mine"], json!([]));
    // A window over 8 s is cut to 8 s.
    let res = clip(&app, "a", w.set, 2000, 3000).await;
    assert_eq!(res.status(), 201);
    let to: i64 = sqlx::query_scalar("SELECT to_frame FROM highlights WHERE by_account = ?").bind(w.a).fetch_one(db).await.unwrap();
    assert_eq!(to, 2480);
}

#[tokio::test]
async fn clip_refusals() {
    let app = app().await;
    let db = &app.state.db;
    let (w, g) = fresh_set(&app, Some(SERIES)).await;
    let n = |db: SqlitePool| async move { count(&db, "SELECT COUNT(*) FROM highlights").await };
    // A stranger, signed out, no CSRF header.
    assert_eq!(code(clip(&app, "stranger", w.set, 1000, 1300).await).await, (404, "no_game".into()));
    let anon = reqwest::Client::new()
        .post(format!("{}{}", app.url, clips_path(w.set)))
        .json(&json!({"from": 1000, "to": 1300}))
        .send()
        .await
        .unwrap();
    assert_eq!(anon.status(), 401);
    let res = app
        .web(&TestWeb::player("a"))
        .request(reqwest::Method::POST, &clips_path(w.set), &["x-ab-csrf"])
        .json(&json!({"from": 1000, "to": 1300}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    // Bad windows: backwards, past the end, before the start, too short a game.
    for (from, to) in [(1300, 1000), (9500, 9800), (-900, -200)] {
        assert_eq!(code(clip(&app, "a", w.set, from, to).await).await, (400, "bad_window".into()), "{from}..{to}");
    }
    let res = app.web(&TestWeb::player("a")).post_json(&clips_path(w.set), &json!({"from": 1})).await;
    assert_eq!(code(res).await, (400, "bad_window".into()));
    assert_eq!(n(db.clone()).await, 0);
    // The opponent says no.
    sqlx::query("UPDATE accounts SET hl_opp_clip = 0 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    assert_eq!(code(clip(&app, "a", w.set, 1000, 1300).await).await, (403, "opp_clip_off".into()));
    // b's own setting does not stop b.
    assert_eq!(clip(&app, "b", w.set, 1000, 1300).await.status(), 201);
    sqlx::query("UPDATE accounts SET hl_opp_clip = 1 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    // Five, then the limit.
    for i in 0..5 {
        assert_eq!(clip(&app, "a", w.set, 1000 + i * 300, 1300 + i * 300).await.status(), 201);
    }
    assert_eq!(n(db.clone()).await, 6);
    assert_eq!(code(clip(&app, "a", w.set, 1000, 1300).await).await, (409, "limit".into()));
    // b still has four left: the limit is per player.
    assert_eq!(clip(&app, "b", w.set, 1000, 1300).await.status(), 201);
    // Closed seven days and one second after the set ended.
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE ladder_sets SET ended_at = ? WHERE id = ?")
        .bind(now - autobracket_server::highlights::player::OPEN_SECS - 1)
        .bind(w.set)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(code(clip(&app, "b", w.set, 1000, 1300).await).await, (409, "closed".into()));
    sqlx::query("UPDATE ladder_sets SET ended_at = ? WHERE id = ?").bind(now).bind(w.set).execute(db).await.unwrap();
    // A void set, a pending game, a test set: no game.
    sqlx::query("UPDATE ladder_sets SET state = 'void' WHERE id = ?").bind(w.set).execute(db).await.unwrap();
    assert_eq!(code(clip(&app, "b", w.set, 1000, 1300).await).await, (404, "no_game".into()));
    sqlx::query("UPDATE ladder_sets SET state = 'done' WHERE id = ?").bind(w.set).execute(db).await.unwrap();
    sqlx::query("UPDATE ladder_games SET state = 'pending' WHERE id = ?").bind(g).execute(db).await.unwrap();
    assert_eq!(code(clip(&app, "b", w.set, 1000, 1300).await).await, (404, "no_game".into()));
    sqlx::query("UPDATE ladder_games SET state = 'counted' WHERE id = ?").bind(g).execute(db).await.unwrap();
    sqlx::query("INSERT INTO test_data (kind, id) VALUES ('ladder_set', ?)").bind(w.set).execute(db).await.unwrap();
    assert_eq!(code(clip(&app, "b", w.set, 1000, 1300).await).await, (404, "no_game".into()));
    assert_eq!(n(db.clone()).await, 7, "no refusal made a row");
}

#[tokio::test]
async fn the_timeline_waits_for_win_percent() {
    let app = app().await;
    let db = &app.state.db;
    let (w, g) = fresh_set(&app, None).await;
    let me = app.web(&TestWeb::player("a"));
    let res = me.get(&clips_path(w.set)).await;
    assert_eq!(res.status(), 202);
    assert_eq!(res.json::<Value>().await.unwrap(), json!({"waiting": true}));
    // The POST never waits.
    assert_eq!(clip(&app, "a", w.set, 1000, 1300).await.status(), 201);
    sqlx::query("INSERT INTO game_winprob (game_id, state, reason, at) VALUES (?, 'unusable', 'x', 1)")
        .bind(g)
        .execute(db)
        .await
        .unwrap();
    let res = me.get(&clips_path(w.set)).await;
    assert_eq!(res.status(), 200);
    let t: Value = res.json().await.unwrap();
    assert_eq!(t["series"], Value::Null);
    assert_eq!(t["last_frame"], 9000);
    assert_eq!(app.web(&TestWeb::player("stranger")).get(&clips_path(w.set)).await.status(), 404);
}

// --- The share page and its unfurl (Task 9) ---

fn site(app: &TestApp) -> String {
    app.state.cfg.ladder.as_ref().unwrap().site.trim_end_matches('/').to_owned()
}

fn meta(html: &str, key: &str) -> Option<String> {
    for attr in ["property", "name"] {
        let needle = format!("<meta {attr}=\"{key}\" content=\"");
        if let Some(i) = html.find(&needle) {
            let rest = &html[i + needle.len()..];
            return Some(rest[..rest.find('"').unwrap()].replace("&amp;", "&"));
        }
    }
    None
}

#[tokio::test]
async fn the_share_page_unfurls_as_a_video() {
    let app = app().await;
    let (_, _, s) = ready(&app).await;
    let res = get(&app, &format!("/highlights/{s}")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "x-robots-tag"), "noindex");
    assert_eq!(hdr(&res, "vary"), "Cookie");
    let html = res.text().await.unwrap();
    let site = site(&app);
    assert_eq!(meta(&html, "og:type").as_deref(), Some("video.other"));
    assert_eq!(meta(&html, "og:video"), Some(format!("{site}/clips/{s}.mp4")));
    assert_eq!(meta(&html, "og:video:secure_url"), Some(format!("{site}/clips/{s}.mp4")));
    assert_eq!(meta(&html, "og:video:width").as_deref(), Some("1920"));
    assert_eq!(meta(&html, "og:video:height").as_deref(), Some("1080"));
    assert_eq!(meta(&html, "og:url"), Some(format!("{site}/highlights/{s}")));
    assert_eq!(meta(&html, "og:title").as_deref(), Some("player 1 vs player 2"));
    assert_eq!(meta(&html, "twitter:card").as_deref(), Some("player"));
    assert_eq!(meta(&html, "twitter:player"), Some(format!("{site}/highlights/{s}/embed")));
    assert_eq!(meta(&html, "twitter:player:stream"), Some(format!("{site}/clips/{s}.mp4")));
    assert_eq!(meta(&html, "og:image"), Some(format!("{site}/clips/{s}.jpg")));
    assert!(!html.contains("AAAA#001"), "never a connect code");
    // Without a poster: no image tags.
    sqlx::query("UPDATE clip_jobs SET poster = NULL WHERE job_kind = 'highlight'").execute(&app.state.db).await.unwrap();
    let html = get(&app, &format!("/highlights/{s}")).await.text().await.unwrap();
    assert_eq!(meta(&html, "og:image"), None);
    assert_eq!(meta(&html, "twitter:image"), None);
    assert!(meta(&html, "og:video").is_some());
    // The share link's files may be loaded by other sites (unfurls); the list's may not.
    assert_eq!(hdr(&get(&app, &format!("/clips/{s}.mp4")).await, "cross-origin-resource-policy"), "cross-origin");
    assert_eq!(hdr(&get(&app, &format!("/highlights/media/{s}.mp4")).await, "cross-origin-resource-policy"), "same-origin");
    // The grid page.
    let res = get(&app, "/highlights").await;
    assert_eq!(res.status(), 200);
    assert!(res.text().await.unwrap().contains("/v1/highlights"));
}

#[tokio::test]
async fn share_pages_follow_the_share_rule() {
    let app = app().await;
    let (w, id, s) = ready(&app).await;
    let (page, embed) = (format!("/highlights/{s}"), format!("/highlights/{s}/embed"));
    assert_eq!((status(&app, &page).await, status(&app, &embed).await), (200, 200));
    sqlx::query("UPDATE accounts SET hl_share = 0 WHERE id = ?").bind(w.b).execute(&app.state.db).await.unwrap();
    assert_eq!((status(&app, &page).await, status(&app, &embed).await), (404, 404));
    assert_eq!(status_as(&app, "a", &page).await, 200);
    assert_eq!(status_as(&app, "b", &embed).await, 200);
    assert_eq!(status_as(&app, "stranger", &page).await, 404);
    sqlx::query("UPDATE accounts SET hl_share = 1 WHERE id = ?").bind(w.b).execute(&app.state.db).await.unwrap();
    assert!(hide(&app, id, 5).await);
    assert_eq!((status(&app, &page).await, status(&app, &embed).await), (404, 404));
    assert_eq!(status_as(&app, "a", &page).await, 404);
    for bad in ["/highlights/nope", "/highlights/0123456789abcdef0123456789abcdef", "/highlights/nope/embed"] {
        assert_eq!(status(&app, bad).await, 404, "{bad}");
    }
}

#[tokio::test]
async fn only_the_embed_may_be_framed_by_x() {
    let app = app().await;
    let (_, _, s) = ready(&app).await;
    let csp = |res: &reqwest::Response| hdr(res, "content-security-policy");
    let embed = csp(&get(&app, &format!("/highlights/{s}/embed")).await);
    assert!(embed.contains("img-src data: 'self' https://cdn.discordapp.com"), "the poster loads: {embed}");
    let page = csp(&get(&app, &format!("/highlights/{s}")).await);
    let grid = csp(&get(&app, "/highlights").await);
    assert!(embed.contains("frame-ancestors https://twitter.com https://*.twitter.com https://x.com https://*.x.com"), "{embed}");
    assert!(!embed.contains("frame-ancestors 'none'"), "{embed}");
    for p in [&page, &grid] {
        assert!(p.contains("frame-ancestors 'none'"), "{p}");
        assert!(!p.contains("twitter.com"), "{p}");
    }
    for p in [&embed, &page, &grid] {
        assert!(p.contains("media-src 'self'"), "{p}");
    }
    let players = csp(&get(&app, "/players").await);
    assert!(!players.contains("twitter.com") && !players.contains("media-src"), "{players}");
}

// --- Admin Highlights section (Task 10) ---

async fn admin_post(app: &TestApp, path: &str, body: Value) -> (u16, String) {
    let res = app.web(&TestWeb::admin("sub-admin")).post_json(path, &body).await;
    code(res).await
}

async fn ids_by_rank(db: &SqlitePool) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM highlights WHERE featured_at IS NOT NULL ORDER BY feature_rank")
        .fetch_all(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn admins_feature_rank_and_hide() {
    let app = app().await;
    let db = &app.state.db;
    ready(&app).await;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM highlights ORDER BY id").fetch_all(db).await.unwrap();
    for id in &ids {
        assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{id}/feature"), json!({})).await.0, 204);
    }
    // Featuring again changes nothing.
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/feature", ids[0]), json!({})).await.0, 204);
    let ranks: Vec<i64> = sqlx::query_scalar("SELECT feature_rank FROM highlights ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(ranks, [1, 2, 3]);
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/rank", ids[2]), json!({"rank": 1})).await.0, 204);
    assert_eq!(ids_by_rank(db).await, [ids[2], ids[0], ids[1]]);
    // Clamped past the end.
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/rank", ids[2]), json!({"rank": 99})).await.0, 204);
    assert_eq!(ids_by_rank(db).await, [ids[0], ids[1], ids[2]]);
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/unfeature", ids[0]), json!({})).await.0, 204);
    assert_eq!(ids_by_rank(db).await, [ids[1], ids[2]]);
    let ranks: Vec<i64> = sqlx::query_scalar("SELECT feature_rank FROM highlights WHERE featured_at IS NOT NULL ORDER BY feature_rank")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(ranks, [1, 2], "renumbered");
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/rank", ids[0]), json!({"rank": 1})).await, (409, "not_featured".into()));
    // Hide: off the public list, still in the admin list with hidden_at.
    let share: String = sqlx::query_scalar("SELECT share_id FROM highlights WHERE id = ?").bind(ids[1]).fetch_one(db).await.unwrap();
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/hide", ids[1]), json!({})).await.0, 204);
    assert!(!listed(&app, "").await.contains(&share));
    let res = app.web(&TestWeb::admin("sub-admin")).get("/admin/api/highlights").await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    let row = v["clips"].as_array().unwrap().iter().find(|c| c["id"] == ids[1]).unwrap().clone();
    assert!(row["hidden_at"].is_i64(), "{row}");
    assert_eq!(row["state"], "ready");
    assert_eq!(row["blocked"], json!([]));
    assert_eq!(v["clips"][0]["id"], ids[2], "newest first");
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/unhide", ids[1]), json!({})).await.0, 204);
    assert!(listed(&app, "").await.contains(&share));
    // Unhiding what is not hidden changes nothing and is not audited.
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{}/unhide", ids[1]), json!({})).await.0, 204);
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'highlight.%' ORDER BY rowid")
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(
        actions,
        ["highlight.feature", "highlight.feature", "highlight.feature", "highlight.feature", "highlight.rank", "highlight.rank",
         "highlight.unfeature", "highlight.hide", "highlight.unhide"]
    );
    assert_eq!(admin_post(&app, "/admin/api/highlights/999/hide", json!({})).await, (404, "no_clip".into()));
}

#[tokio::test]
async fn feature_is_refused_when_a_player_said_no() {
    let app = app().await;
    let db = &app.state.db;
    let (w, id, s) = ready(&app).await;
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{id}/feature"), json!({})).await.0, 204);
    let mut conn = db.acquire().await.unwrap();
    let c = highlights::load(&mut conn, &s).await.unwrap().unwrap();
    assert!(highlights::may(&c, highlights::Use::Feature, None));
    sqlx::query("UPDATE accounts SET hl_feature = 0 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    let c = highlights::load(&mut conn, &s).await.unwrap().unwrap();
    assert!(!highlights::may(&c, highlights::Use::Feature, None), "dropped without the row changing");
    let featured: Option<i64> = sqlx::query_scalar("SELECT featured_at FROM highlights WHERE id = ?").bind(id).fetch_one(db).await.unwrap();
    assert!(featured.is_some());
    let other: i64 = sqlx::query_scalar("SELECT id FROM highlights WHERE id <> ? LIMIT 1").bind(id).fetch_one(db).await.unwrap();
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{other}/feature"), json!({})).await, (409, "feature_off".into()));
    let v: Value = app.web(&TestWeb::admin("sub-admin")).get("/admin/api/highlights").await.json().await.unwrap();
    assert_eq!(v["clips"][0]["blocked"], json!(["feature"]));
    // A clip whose render is not ready.
    sqlx::query("UPDATE accounts SET hl_feature = 1 WHERE id = ?").bind(w.b).execute(db).await.unwrap();
    sqlx::query("UPDATE clip_jobs SET state = 'queued' WHERE job_kind = 'highlight' AND ref_id = ?").bind(other).execute(db).await.unwrap();
    assert_eq!(admin_post(&app, &format!("/admin/api/highlights/{other}/feature"), json!({})).await, (409, "not_ready".into()));
}

#[tokio::test]
async fn admin_highlight_routes_need_an_admin() {
    let app = app().await;
    let (_, id, _) = ready(&app).await;
    let player = app.web(&TestWeb::player("a"));
    assert_eq!(player.get("/admin/api/highlights").await.status(), 403);
    for what in ["feature", "unfeature", "hide", "unhide"] {
        assert_eq!(player.post_json(&format!("/admin/api/highlights/{id}/{what}"), &json!({})).await.status(), 403, "{what}");
    }
    assert_eq!(player.post_json(&format!("/admin/api/highlights/{id}/rank"), &json!({"rank": 1})).await.status(), 403);
    let anon = reqwest::Client::new().get(format!("{}/admin/api/highlights", app.url)).send().await.unwrap();
    assert_eq!(anon.status(), 401);
    let hidden: Option<i64> = sqlx::query_scalar("SELECT hidden_at FROM highlights WHERE id = ?").bind(id).fetch_one(&app.state.db).await.unwrap();
    assert!(hidden.is_none());
}

// --- Featured strips (Task 11) ---

async fn featured(app: &TestApp, query: &str) -> Vec<String> {
    let res = get(app, &format!("/v1/highlights/featured{query}")).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            assert!(c["media"].as_str().unwrap().starts_with("/highlights/media/"), "{c}");
            c["share_id"].as_str().unwrap().to_owned()
        })
        .collect()
}

#[tokio::test]
async fn featured_strip_order_and_rules() {
    let app = app().await;
    let db = &app.state.db;
    let w1 = ready(&app).await.0;
    // A second set between c and d, rendered too: one of its clips stays unfeatured.
    let w2 = world_of(&app, "c", "d").await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let key = worker_key(&app).await;
    assert_eq!(render_all(&app, &key).await.len(), 3);
    let one = |set: i64| async move {
        sqlx::query_as::<_, (i64, String)>("SELECT id, share_id FROM highlights WHERE set_id = ? ORDER BY id LIMIT 1")
            .bind(set)
            .fetch_one(db)
            .await
            .unwrap()
    };
    let (a1, s1) = one(w1.set).await;
    let (c1, s2) = one(w2.set).await;
    let (a2, s3): (i64, String) = sqlx::query_as("SELECT id, share_id FROM highlights WHERE set_id = ? ORDER BY id LIMIT 1 OFFSET 1")
        .bind(w1.set)
        .fetch_one(db)
        .await
        .unwrap();
    for (id, rank) in [(a1, 2), (c1, 1), (a2, 3)] {
        sqlx::query("UPDATE highlights SET featured_at = 1, feature_rank = ? WHERE id = ?").bind(rank).bind(id).execute(db).await.unwrap();
    }
    assert_eq!(featured(&app, "").await, [s2.clone(), s1.clone(), s3.clone()]);
    // d says no to featuring: c and d's clip drops.
    sqlx::query("UPDATE accounts SET hl_feature = 0 WHERE id = ?").bind(w2.b).execute(db).await.unwrap();
    assert_eq!(featured(&app, "").await, [s1.clone(), s3.clone()]);
    // One player's strip: only their clips, and their list setting applies too.
    assert_eq!(featured(&app, &format!("?player={}", w1.a)).await, [s1.clone(), s3.clone()]);
    assert_eq!(featured(&app, &format!("?player={}", w2.a)).await, Vec::<String>::new());
    sqlx::query("UPDATE accounts SET hl_list = 0 WHERE id = ?").bind(w1.a).execute(db).await.unwrap();
    assert_eq!(featured(&app, &format!("?player={}", w1.a)).await, Vec::<String>::new());
    assert_eq!(featured(&app, "").await, [s1.clone(), s3.clone()], "the site-wide strip does not need the list");
    // A hidden featured clip drops.
    assert!(hide(&app, a1, 5).await);
    assert_eq!(featured(&app, "").await, [s3]);
}

#[tokio::test]
async fn the_strip_pages_may_play_clips() {
    let app = app().await;
    for path in ["/", "/ladder", "/stream", "/highlights"] {
        let res = get(&app, path).await;
        assert_eq!(res.status(), 200, "{path}");
        let csp = hdr(&res, "content-security-policy");
        assert_eq!(csp.matches("media-src 'self'").count(), 1, "{path}: {csp}");
        let img = csp.split(';').find(|d| d.trim_start().starts_with("img-src")).unwrap();
        assert_eq!(img.matches("'self'").count(), 1, "{path}: posters load under img-src: {csp}");
        let html = res.text().await.unwrap();
        if path != "/highlights" {
            assert!(html.contains(r#"id="hl-strip""#), "{path}");
        }
    }
    let html = get(&app, "/players").await.text().await.unwrap();
    assert!(!html.contains(r#"id="hl-strip""#));
}

#[tokio::test]
async fn hidden_or_unsettled_highlights_are_not_rendered() {
    let app = app().await;
    let w = world(&app).await;
    assert_eq!(pick::pick_sets(&app.state, 200).await.unwrap(), 1);
    let db = &app.state.db;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM highlights ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(ids.len(), 3);
    let mut conn = db.acquire().await.unwrap();
    assert!(highlights::hide(&mut conn, ids[0], 1, 1).await.unwrap());
    drop(conn);
    let key = worker_key(&app).await;
    let got: Vec<i64> = claim(&app, &key).await.iter().map(|j| j["job"].as_i64().unwrap()).collect();
    let refs: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT ref_id FROM clip_jobs WHERE id IN ({}) ORDER BY ref_id",
        got.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(",")
    )))
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(refs, [ids[1], ids[2]], "the hidden clip is not claimed");
    // A set that is no longer done (disputed, voided): its clips wait.
    sqlx::query("UPDATE clip_jobs SET state = 'queued', claimed_by = NULL, claimed_at = NULL").execute(db).await.unwrap();
    sqlx::query("UPDATE ladder_sets SET state = 'disputed' WHERE id = ?").bind(w.set).execute(db).await.unwrap();
    assert_eq!(claim(&app, &key).await, Vec::<Value>::new());
}

#[tokio::test]
async fn the_list_says_which_clips_have_a_share_page() {
    let app = app().await;
    let (w, _, s) = ready(&app).await;
    let shareable = |v: &Value| v["clips"].as_array().unwrap().iter().find(|c| c["share_id"] == s).unwrap()["shareable"].clone();
    let v: Value = get(&app, "/v1/highlights").await.json().await.unwrap();
    assert_eq!(shareable(&v), true);
    // Share links Off for one player, Highlights page still On: listed, but no share page to link to.
    sqlx::query("UPDATE accounts SET hl_share = 0 WHERE id = ?").bind(w.a).execute(&app.state.db).await.unwrap();
    let v: Value = get(&app, "/v1/highlights").await.json().await.unwrap();
    assert_eq!(shareable(&v), false);
    assert_eq!(status(&app, &format!("/highlights/{s}")).await, 404);
    // The grid links a card only when it may.
    let js = include_str!("../assets/pages/highlights.js");
    assert!(js.contains("c.shareable"), "highlights.js links on shareable");
}
