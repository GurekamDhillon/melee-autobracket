//! The clip worker API by job id (`/v1/clips/jobs/{job}/...`): highlight jobs only for workers
//! with the `highlight` cap, the claim order, a legacy heartbeat by moment, posters, and a full
//! size 1080p upload. Synthetic rows and bodies, never real games or footage.

use autobracket_server::clips::{self, clip_name, poster_name, HIGHLIGHT_NEEDS, POSTER_MAX_BYTES};
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

const ENGINE: &str = "aaaaaaaaaaaa";
const OLD_CAPS: [&str; 2] = ["gpu", "nvenc"];

async fn app() -> TestApp {
    TestApp::spawn(|cfg| {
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

/// A counted game `no` of `set` (ports 1 and 2) with a dummy replay on disk.
async fn game(app: &TestApp, set: i64, no: i64) -> i64 {
    let sha = format!("{no:064x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, 0, 2, 0, 1, 0, 3600, 'test', ?, 1, 2) RETURNING id",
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

struct World {
    season: i64,
    a: i64,
    game: i64,
}

async fn world(app: &TestApp) -> World {
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let s = season(db).await;
    let set = done_set(db, s, a, b).await;
    let g = game(app, set, 1).await;
    World { season: s, a, game: g }
}

/// A queued card job of a new moment of `w.a` (window 0..=100) → `(moment, job id)`.
async fn card(app: &TestApp, w: &World, frame: i64) -> (i64, i64) {
    card_on(app, w, w.game, frame).await
}

/// `card` on another game of the same world (card_moments is unique per game and side).
async fn card_on(app: &TestApp, w: &World, game_id: i64, frame: i64) -> (i64, i64) {
    let db = &app.state.db;
    let m: i64 = sqlx::query_scalar(
        "INSERT INTO card_moments (game_id, side, account_id, season_id, frame, move, value, kill, created_at)
         VALUES (?, ?, ?, ?, ?, 'knee', 100, 1, 1) RETURNING id",
    )
    .bind(game_id)
    .bind(frame % 2)
    .bind(w.a)
    .bind(w.season)
    .bind(frame)
    .fetch_one(db)
    .await
    .unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert!(clips::queue(&mut conn, m, 10).await.unwrap());
    let job: i64 = sqlx::query_scalar(
        "UPDATE clip_jobs SET from_frame = 0, to_frame = 100 WHERE job_kind = 'card' AND ref_id = ? RETURNING id",
    )
    .bind(m)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    (m, job)
}

/// A queued highlight job (`ref_id` `r`, priority `prio`, created at `at`, window 0..=100).
async fn highlight(app: &TestApp, w: &World, r: i64, prio: i64, at: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO clip_jobs (job_kind, ref_id, prio, season_id, game_id, side, from_frame, to_frame, state,
             created_at, updated_at) VALUES ('highlight', ?, ?, ?, ?, 1, 0, 100, 'queued', ?, ?) RETURNING id",
    )
    .bind(r)
    .bind(prio)
    .bind(w.season)
    .bind(w.game)
    .bind(at)
    .bind(at)
    .fetch_one(&app.state.db)
    .await
    .unwrap()
}

async fn worker_key(app: &TestApp, label: &str) -> String {
    let res = app.as_to().post_json("/v1/admin/clips/keys", &json!({ "label": label })).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["key"].as_str().unwrap().to_owned()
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

/// The jobs of a claim's answer (200 expected).
async fn claim(app: &TestApp, key: &str, slots: i64, caps: &[&str]) -> Vec<Value> {
    let res = post(app, "/v1/clips/claim", key, json!({ "engine": ENGINE, "slots": slots, "caps": caps })).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    v["jobs"].as_array().unwrap().clone()
}

fn sha_hex(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

/// A minimal ISO BMFF body: an `ftyp` box, then `tail`.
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

#[tokio::test]
async fn an_old_worker_never_gets_a_highlight_job() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "old").await;
    highlight(&app, &w, 900, 0, 10).await;
    let (m, job) = card(&app, &w, 5).await;
    let jobs = claim(&app, &key, 4, &OLD_CAPS).await;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    // An old worker gets the card job in the shape it knows: by moment, no job id.
    assert_eq!(jobs[0]["moment"], m);
    assert_eq!(jobs[0]["kind"], "moment");
    assert_eq!(jobs[0]["replay"], format!("/v1/clips/{m}/replay"));
    assert_eq!(jobs[0].get("job"), None);
    let state: String =
        sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(state, "rendering");
    // A worker with the highlight cap gets the highlight, by job id.
    let new = worker_key(&app, "new").await;
    let jobs = claim(&app, &new, 4, &HIGHLIGHT_NEEDS).await;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0]["job_kind"], "highlight");
}

#[tokio::test]
async fn claims_take_player_then_auto_then_cards_newest_first() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let (_, card_job) = card(&app, &w, 5).await;
    let auto10 = highlight(&app, &w, 901, 1, 10).await;
    let auto20 = highlight(&app, &w, 902, 1, 20).await;
    let player = highlight(&app, &w, 903, 0, 5).await;
    let jobs = claim(&app, &key, 4, &HIGHLIGHT_NEEDS).await;
    let ids: Vec<i64> = jobs.iter().map(|j| j["job"].as_i64().unwrap()).collect();
    assert_eq!(ids, vec![player, auto20, auto10, card_job]);
    let c = &jobs[3];
    assert_eq!(c["job_kind"], "card");
    assert_eq!(c["replay"], format!("/v1/clips/jobs/{card_job}/replay"));
    assert!(c["moment"].is_i64());
    let hl = &jobs[0];
    assert_eq!(hl["job_kind"], "highlight");
    assert_eq!(hl["moment"], Value::Null);
    assert_eq!(hl["port"], 2, "side 1 is port_b");
    assert_eq!((hl["from"].as_i64(), hl["to"].as_i64()), (Some(0), Some(100)));
}

#[tokio::test]
async fn a_legacy_heartbeat_renews_the_card_job_by_moment() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "old").await;
    // A highlight job first, so the card job's id is not its moment; it is done, so nobody claims it.
    let hl = highlight(&app, &w, 900, 0, 10).await;
    sqlx::query("UPDATE clip_jobs SET state = 'ready' WHERE id = ?").bind(hl).execute(&app.state.db).await.unwrap();
    let (m, job) = card(&app, &w, 5).await;
    assert_ne!(m, job);
    assert_eq!(claim(&app, &key, 1, &OLD_CAPS).await.len(), 1);
    sqlx::query("UPDATE clip_jobs SET claimed_at = claimed_at - 50 WHERE id = ?")
        .bind(job)
        .execute(&app.state.db)
        .await
        .unwrap();
    let before: i64 =
        sqlx::query_scalar("SELECT claimed_at FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    let body = json!({ "jobs": [m, 9999], "engine": ENGINE, "slots": 1, "caps": OLD_CAPS });
    let res = post(&app, "/v1/clips/heartbeat", &key, body).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["held"], json!([m]));
    assert_eq!(v["lost"], json!([9999]));
    let after: i64 =
        sqlx::query_scalar("SELECT claimed_at FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert!(after >= before + 50, "{before} -> {after}");
}

#[tokio::test]
async fn a_heartbeat_by_job_id_renews_any_job() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let hl = highlight(&app, &w, 900, 0, 10).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);
    let body = json!({ "job_ids": [hl, 4242], "engine": ENGINE, "slots": 1, "caps": HIGHLIGHT_NEEDS });
    let res = post(&app, "/v1/clips/heartbeat", &key, body).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["held_jobs"], json!([hl]));
    assert_eq!(v["lost_jobs"], json!([4242]));
    // The two lists together are capped at 32.
    let many: Vec<i64> = (1..=20).collect();
    let body = json!({ "jobs": many, "job_ids": many, "engine": ENGINE, "slots": 1, "caps": HIGHLIGHT_NEEDS });
    assert_eq!(post(&app, "/v1/clips/heartbeat", &key, body).await.status(), 400);
}

#[tokio::test]
async fn job_routes_upload_and_fail_by_job_id() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let other = worker_key(&app, "other").await;
    let job = highlight(&app, &w, 900, 0, 10).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);

    let res = reqwest::Client::new()
        .get(format!("{}/v1/clips/jobs/{job}/replay", app.url))
        .header("authorization", format!("Bearer {key}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"not a real replay");

    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    let poster = jpeg(b"poster");
    let res = put(&app, &format!("/v1/clips/jobs/{job}/poster"), &key, poster.clone()).await;
    assert_eq!(res.status(), 200);
    let name: String =
        sqlx::query_scalar("SELECT poster FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(name, poster_name(job, &sha_hex(&poster)));
    assert_eq!(std::fs::read(dir.join(&name)).unwrap(), poster);

    let body = mp4(b"a highlight");
    let res = put(&app, &format!("/v1/clips/jobs/{job}"), &key, body.clone()).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v, json!({ "job": job, "state": "ready", "duplicate": false }));
    let (state, file): (String, String) =
        sqlx::query_as("SELECT state, file FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!((state.as_str(), file.clone()), ("ready", clip_name(job, &sha_hex(&body))));
    assert_eq!(std::fs::read(dir.join(&file)).unwrap(), body);

    // A poster may still come once the job is ready (and replaces the older one).
    let poster2 = jpeg(b"poster two");
    assert_eq!(put(&app, &format!("/v1/clips/jobs/{job}/poster"), &key, poster2.clone()).await.status(), 200);
    assert!(!dir.join(&name).exists(), "the older poster is gone");
    assert!(dir.join(poster_name(job, &sha_hex(&poster2))).exists());

    let res = post(&app, &format!("/v1/clips/jobs/{job}/fail"), &other, json!({ "reason": "error" })).await;
    assert_eq!(res.status(), 409);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["code"], "lease");
    // An unknown job, or a path that is not a job id: 404.
    let res = post(&app, "/v1/clips/jobs/abc/fail", &key, json!({ "reason": "error" })).await;
    assert_eq!(res.status(), 404);
}

#[tokio::test]
async fn a_job_fails_and_is_handed_back_by_job_id() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let job = highlight(&app, &w, 900, 0, 10).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);
    let res = post(&app, &format!("/v1/clips/jobs/{job}/fail"), &key, json!({ "reason": "paused" })).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v, json!({ "job": job, "state": "queued", "reason": null, "attempts": 0 }));
}

#[tokio::test]
async fn a_poster_is_a_small_jpeg() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let other = worker_key(&app, "other").await;
    let job = highlight(&app, &w, 900, 0, 10).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);
    let path = format!("/v1/clips/jobs/{job}/poster");
    let code = |res: reqwest::Response| async move {
        let status = res.status().as_u16();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        (status, v["code"].as_str().unwrap_or_default().to_owned())
    };
    assert_eq!(code(put(&app, &path, &key, b"GIF89a....".to_vec()).await).await, (400, "not_jpeg".to_owned()));
    let big = jpeg(&vec![0u8; POSTER_MAX_BYTES]);
    assert_eq!(code(put(&app, &path, &key, big).await).await, (413, "too_large".to_owned()));
    assert_eq!(code(put(&app, &path, &other, jpeg(b"x")).await).await, (409, "lease".to_owned()));
    let null: Option<String> =
        sqlx::query_scalar("SELECT poster FROM clip_jobs WHERE id = ?").bind(job).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(null, None);
}

#[tokio::test]
async fn a_full_size_1080p_highlight_uploads() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "new").await;
    let job = highlight(&app, &w, 900, 0, 10).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);
    let mut body = mp4(&[]);
    body.resize(36_000_000, 0);
    let res = put(&app, &format!("/v1/clips/jobs/{job}"), &key, body).await;
    assert_eq!(res.status(), 200);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["state"], "ready");
}

/// Which skin the claimed job's game shows on each port: the render map of `crate::skins`, built from
/// verified reports of approved skins whose player shows them; a retail port is not listed.
#[tokio::test]
async fn claim_includes_skin_map_for_approved_public_only() {
    let app = app().await;
    let w = world(&app).await;
    let key = worker_key(&app, "box").await;
    let db = &app.state.db;
    let (_m, job) = card(&app, &w, 5).await;
    let sha = "c".repeat(64);
    let skin: i64 = sqlx::query_scalar(
        "INSERT INTO skins (skin_key, sha256, nucleus_mod, nucleus_file, character, colour, title, author, page_url,
             state, created_at, updated_at)
         VALUES (?, ?, 12816, 7271, 0, 0, 'Jessie', 'au', 'https://ssbmnucleus.net/post/1', 'approved', 1, 1) RETURNING id",
    )
    .bind(&sha)
    .bind(&sha)
    .fetch_one(db)
    .await
    .unwrap();
    // Account a reported port 1 for this game, linked to it and proven.
    sqlx::query(
        "INSERT INTO skin_reports (account_id, set_id, game_no, game_key, port, skin_id, game_id, verified, created_at)
         SELECT ?, set_id, 1, game_key, 1, ?, id, 1, 1 FROM ladder_games WHERE id = ?",
    )
    .bind(w.a)
    .bind(skin)
    .bind(w.game)
    .execute(db)
    .await
    .unwrap();
    let skins_of = |jobs: Vec<Value>| jobs[0]["skins"].clone();
    let free = || async {
        sqlx::query("UPDATE clip_jobs SET state = 'queued', claimed_by = NULL, claimed_at = NULL")
            .execute(db)
            .await
            .unwrap();
    };
    let caps = ["gpu", "nvenc", "highlight"];
    // Setting Off (the default): nothing to show.
    let jobs = claim(&app, &key, 1, &caps).await;
    assert_eq!(jobs[0]["job"], job);
    assert_eq!(skins_of(jobs), json!({"v": 1, "ports": []}));
    // On: the skin, with the partner fields beside each other.
    sqlx::query("UPDATE accounts SET skin_public = 1 WHERE id = ?").bind(w.a).execute(db).await.unwrap();
    free().await;
    let s = skins_of(claim(&app, &key, 1, &caps).await);
    assert_eq!(
        s,
        json!({"v": 1, "ports": [{"port": 1, "character": 0, "colour": 0, "nucleus_mod": 12816, "nucleus_file": 7271,
                                  "sha256": sha, "partner_file": null, "partner_sha256": null, "why": "player"}]})
    );
    // The old-shape worker gets it too.
    free().await;
    let old = claim(&app, &key, 1, &OLD_CAPS).await;
    assert_eq!(old[0]["skins"], s);
    // Rejected after the fact: gone at the next claim.
    sqlx::query("UPDATE skins SET state = 'rejected'").execute(db).await.unwrap();
    free().await;
    assert_eq!(skins_of(claim(&app, &key, 1, &caps).await), json!({"v": 1, "ports": []}));
    // Approved again, but the report is not proven: not used.
    sqlx::query("UPDATE skins SET state = 'approved'").execute(db).await.unwrap();
    sqlx::query("UPDATE skin_reports SET verified = 0").execute(db).await.unwrap();
    free().await;
    assert_eq!(skins_of(claim(&app, &key, 1, &caps).await), json!({"v": 1, "ports": []}));
}

async fn revoke_rendered_skins(trigger: &str, default_skin: bool) {
    use autobracket_server::testkit::TestWeb;
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
    }).await;
    let w = world(&app).await;
    let db = &app.state.db;
    let key = worker_key(&app, "box").await;
    // An existing retail render must survive every revocation unchanged.
    // On a second game of the set: card_moments allows one moment per game and side.
    let set: i64 = sqlx::query_scalar("SELECT set_id FROM ladder_games WHERE id = ?").bind(w.game).fetch_one(db).await.unwrap();
    let other = game(&app, set, 2).await;
    let (_, unaffected) = card_on(&app, &w, other, 20).await;
    assert_eq!(claim(&app, &key, 1, &HIGHLIGHT_NEEDS).await.len(), 1);
    assert_eq!(put(&app, &format!("/v1/clips/jobs/{unaffected}"), &key, mp4(b"retail")).await.status(), 200);
    let sha = "d".repeat(64);
    let skin: i64 = sqlx::query_scalar(
        "INSERT INTO skins (skin_key, sha256, nucleus_mod, nucleus_file, character, colour, title, author, page_url, state, created_at, updated_at)
         VALUES (?, ?, 1, 1, 0, 0, 'skin', '', '', 'approved', 1, 1) RETURNING id",
    ).bind(&sha).bind(&sha).fetch_one(db).await.unwrap();
    sqlx::query("UPDATE accounts SET skin_public = 1 WHERE id = ?").bind(w.a).execute(db).await.unwrap();
    if default_skin {
        sqlx::query("INSERT INTO skin_defaults (character, colour, skin_id, set_by, set_at) VALUES (0, 0, ?, 0, 1)")
            .bind(skin).execute(db).await.unwrap();
    } else {
        sqlx::query("INSERT INTO skin_reports (account_id, set_id, game_no, game_key, port, skin_id, game_id, verified, created_at) SELECT ?, set_id, 1, game_key, 1, ?, id, 1, 1 FROM ladder_games WHERE id = ?")
            .bind(w.a).bind(skin).bind(w.game).execute(db).await.unwrap();
    }
    let (moment, card_job) = card(&app, &w, 22).await;
    let (_, in_flight) = card(&app, &w, 23).await;
    let share = "0123456789abcdef0123456789abcdef";
    let hl: i64 = sqlx::query_scalar(
        "INSERT INTO highlights (share_id, set_id, game_id, kind, subject_side, from_frame, to_frame, created_at)
         SELECT ?, set_id, id, 'auto_kill', 0, 0, 100, 1 FROM ladder_games WHERE id = ? RETURNING id",
    ).bind(share).bind(w.game).fetch_one(db).await.unwrap();
    let hl_job = {
        let mut conn = db.acquire().await.unwrap();
        clips::queue_highlight(&mut conn, hl, 1).await.unwrap()
    };
    let jobs = claim(&app, &key, 4, &HIGHLIGHT_NEEDS).await;
    assert_eq!(jobs.len(), 3);
    for job in &jobs {
        assert_eq!(job["skins"]["ports"][0]["sha256"], sha);
        let id = job["job"].as_i64().unwrap();
        let stored: String = sqlx::query_scalar("SELECT skin_map FROM clip_jobs WHERE id = ?")
            .bind(id).fetch_one(db).await.unwrap();
        assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), job["skins"]);
        let owner: Option<i64> = sqlx::query_scalar("SELECT account_id FROM clip_job_skins WHERE job_id = ?")
            .bind(id).fetch_one(db).await.unwrap();
        assert_eq!(owner, if default_skin { None } else { Some(w.a) });
    }
    for job in [card_job, hl_job] {
        assert_eq!(put(&app, &format!("/v1/clips/jobs/{job}"), &key, mp4(b"skinned")).await.status(), 200);
        assert_eq!(put(&app, &format!("/v1/clips/jobs/{job}/poster"), &key, jpeg(b"skin")).await.status(), 200);
    }
    let paths = [format!("/cards/clip/{moment}.mp4"), format!("/clips/{share}.mp4"), format!("/clips/{share}.jpg")];
    for path in &paths {
        assert_eq!(reqwest::get(format!("{}{path}", app.url)).await.unwrap().status(), 200, "{path}");
    }
    let res = reqwest::get(format!("{}{}", app.url, paths[0])).await.unwrap();
    assert_eq!(res.headers()["cache-control"], "public, no-cache");
    // An opponent's privacy switch must not withdraw this player's render (or a default).
    assert_eq!(app.web(&TestWeb::player("b")).post_json("/account/api/settings", &json!({"skin_public": false})).await.status(), 204);
    let ready: String = sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?").bind(card_job).fetch_one(db).await.unwrap();
    assert_eq!(ready, "ready");
    let revoke = || async {
        if trigger == "privacy" {
            app.web(&TestWeb::player("a")).post_json("/account/api/settings", &json!({"skin_public": false})).await
        } else {
            app.web(&TestWeb::admin("admin")).post_json(&format!("/admin/api/skins/{skin}/state"), &json!({"state": trigger})).await
        }
    };
    for job in [card_job, hl_job, in_flight] {
        sqlx::query("INSERT INTO clip_job_engines (job_id, engine, created_at) VALUES (?, 'old-engine', 1)")
            .bind(job).execute(db).await.unwrap();
    }
    assert_eq!(revoke().await.status(), 204);
    for job in [card_job, hl_job, in_flight] {
        let row: (String, Option<String>, Option<String>, Option<i64>, i64, i64, i64, bool) = sqlx::query_as(
            "SELECT state, file, poster, claimed_by, attempts, from_frame, to_frame, retail_only FROM clip_jobs WHERE id = ?",
        ).bind(job).fetch_one(db).await.unwrap();
        assert_eq!(row, ("queued".into(), None, None, None, 0, 0, 100, true));
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM clip_job_engines").fetch_one(db).await.unwrap();
    assert_eq!(n, 0);
    for path in &paths {
        assert_eq!(reqwest::get(format!("{}{path}", app.url)).await.unwrap().status(), 404, "{path}");
    }
    assert_eq!(put(&app, &format!("/v1/clips/jobs/{in_flight}"), &key, mp4(b"stale")).await.status(), 409);
    let ready: String = sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?").bind(unaffected).fetch_one(db).await.unwrap();
    assert_eq!(ready, "ready");
    // Retail replacements can be claimed, and repeating the same revocation cannot reset them.
    let jobs = claim(&app, &key, 4, &HIGHLIGHT_NEEDS).await;
    assert_eq!(jobs.len(), 3);
    assert!(jobs.iter().all(|j| j["skins"] == json!({"v": 1, "ports": []})));
    assert_eq!(revoke().await.status(), 204);
    for job in [card_job, hl_job, in_flight] {
        let state: String = sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?").bind(job).fetch_one(db).await.unwrap();
        assert_eq!(state, "rendering");
        assert_eq!(put(&app, &format!("/v1/clips/jobs/{job}"), &key, mp4(b"replacement")).await.status(), 200);
    }
    for path in &paths[..2] {
        let res = reqwest::get(format!("{}{path}", app.url)).await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.bytes().await.unwrap().as_ref(), mp4(b"replacement").as_slice());
    }
}

#[tokio::test]
async fn privacy_revocation_requeues_card_and_highlight_renders() {
    revoke_rendered_skins("privacy", false).await;
}

#[tokio::test]
async fn approval_revocation_requeues_card_and_highlight_renders() {
    for state in ["rejected", "pending"] {
        for default_skin in [false, true] {
            revoke_rendered_skins(state, default_skin).await;
        }
    }
}
