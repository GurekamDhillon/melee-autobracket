//! A local server for looking at the highlights pages: three made-up players, two done ladder
//! sets with win% swings, the picker's clips rendered by a stand-in worker (with the mp4s and
//! posters in `MEDIA_DIR`, named `clip1.mp4`/`clip1.jpg`… and used in turn; without it, dummy
//! bytes), two of them featured, and Player Three's Share links Off (their clips are listed but
//! have no share page). `cargo run -p autobracket-server --example highlights_demo [port]
//! [MEDIA_DIR] [OUT.json]`, then open the printed links. With `OUT.json`, the identity headers of
//! Player One and of an organiser are written there for a headless browser (test keys only; the
//! tokens last an hour). Everything lives in a temporary directory that goes when the process
//! ends; it stops when stdin closes.

use autobracket_server::clips::HIGHLIGHT_NEEDS;
use autobracket_server::db::now_unix;
use autobracket_server::highlights::pick;
use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ORIGIN, TEST_PROXY_SECRET};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::path::PathBuf;

async fn exec(db: &SqlitePool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(db).await.expect(sql);
}

/// Done set `id` (`a` against `b`, `a` won 2–0, ended `ended`) with two counted games, each with
/// a dummy replay on disk and the win% swings `swings[game]`.
async fn set(app: &TestApp, id: i64, a: i64, b: i64, ended: i64, chars: [(i64, i64); 2], swings: [&str; 2]) {
    let db = &app.state.db;
    exec(
        db,
        &format!(
            "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                 winner, reason, created_at, last_activity_at, ended_at)
             VALUES ({id}, 1, {a}, {b}, 'DEMO#00{a}', 'DEMO#00{b}', 3, 'done', 2, 0, {a}, 'played', {ended}, {ended}, {ended})"
        ),
    )
    .await;
    for (i, ((ca, cb), sw)) in chars.iter().zip(swings).enumerate() {
        let no = i as i64 + 1;
        let sha = format!("{:064x}", id * 100 + no);
        let stage = [31, 32][i];
        let game: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b,
                 winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
             VALUES ({id}, 'k{id}-{no}', {no}, 'counted', 1, {stage}, {ca}, {cb}, 0, 1, 0, 9000, 'demo', '{sha}', 1, 2)
             RETURNING id"
        )))
        .fetch_one(db)
        .await
        .unwrap();
        let dir = app.state.cfg.replay_dir.join("ladder").join(id.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{sha}.slp")), b"not a real replay").unwrap();
        exec(
            db,
            &format!(
                "INSERT INTO game_winprob (game_id, state, model_id, series_json, swings_json, at)
                 VALUES ({game}, 'done', 'm', '[]', '{sw}', 1)"
            ),
        )
        .await;
    }
}

fn swing(from: i32, port: u8, kind: &str, delta: f32) -> String {
    format!(r#"{{"from_frame":{from},"to_frame":{},"by_port":{port},"kind":"{kind}","delta":{delta}}}"#, from + 30)
}

async fn put(app: &TestApp, path: &str, key: &str, body: Vec<u8>) -> reqwest::StatusCode {
    let sha = hex::encode(Sha256::digest(&body));
    reqwest::Client::new()
        .put(format!("{}{path}", app.url))
        .header("authorization", format!("Bearer {key}"))
        .header("x-clip-sha256", sha)
        .body(body)
        .send()
        .await
        .unwrap()
        .status()
}

/// The headers the auth proxy would add for `who`, for a browser that sends them on every
/// request.
fn identity(app: &TestApp, who: &TestWeb) -> Value {
    json!({
        "x-auth-request-user": who.sub,
        "x-id-token": format!("Bearer {}", app.id_token(who).unwrap()),
        "x-autobracket-proxy": TEST_PROXY_SECRET,
    })
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let port_arg = args.next();
    let media: Option<PathBuf> = args.next().map(PathBuf::from);
    let out: Option<PathBuf> = args.next().map(PathBuf::from);
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() });
        if let Some(p) = port_arg {
            cfg.bind = format!("127.0.0.1:{p}");
        }
    })
    .await;
    let db = &app.state.db;
    exec(db, "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1) ON CONFLICT (id) DO UPDATE SET name = 'S1'").await;
    for (id, tag) in [(1, "Player One"), (2, "Player Two"), (3, "Player Three")] {
        exec(db, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, 's{id}', 1, 1)")).await;
        exec(db, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', '{tag}', 1, {id})")).await;
        exec(db, &format!("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES ({id}, 'DEMO#00{id}', 1, 1)")).await;
    }
    let now = now_unix();
    let ended = now - 600;
    set(
        &app, 1, 1, 2, ended, [(2, 20), (2, 9)],
        [
            &format!("[{},{},{}]", swing(1000, 1, "stock", 0.5), swing(3000, 2, "hit", 0.4), swing(5000, 1, "hit", 0.3)),
            &format!("[{},{}]", swing(1000, 2, "hit", 0.2), swing(3000, 1, "hit", 0.1)),
        ],
    )
    .await;
    set(
        &app, 2, 3, 1, ended + 60, [(0, 2), (12, 2)],
        [
            &format!("[{},{}]", swing(2000, 1, "stock", 0.45), swing(4000, 2, "hit", 0.35)),
            &format!("[{}]", swing(1500, 1, "stock", 0.6)),
        ],
    )
    .await;
    let picked = pick::pick_sets(&app.state, now).await.unwrap();
    // A stand-in worker renders every highlight.
    let res = app.as_to().post_json("/v1/admin/clips/keys", &json!({ "label": "demo" })).await;
    let key = res.json::<Value>().await.unwrap()["key"].as_str().unwrap().to_owned();
    let claim: Value = reqwest::Client::new()
        .post(format!("{}/v1/clips/claim", app.url))
        .header("authorization", format!("Bearer {key}"))
        .json(&json!({ "engine": "de0000000001", "slots": 8, "caps": HIGHLIGHT_NEEDS }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(claim["jobs"].is_array(), "claim: {claim}");
    let jobs = claim["jobs"].as_array().cloned().unwrap_or_default();
    for (i, j) in jobs.iter().enumerate() {
        let job = j["job"].as_i64().unwrap();
        let n = i % 3 + 1;
        let read = |ext: &str| media.as_ref().and_then(|d| std::fs::read(d.join(format!("clip{n}.{ext}"))).ok());
        let mp4 = read("mp4").unwrap_or_else(|| [&[0, 0, 0, 16][..], b"ftypisom", &[0, 0, 2, 0], &job.to_be_bytes()].concat());
        let jpg = read("jpg").unwrap_or_else(|| [&[0xFF, 0xD8, 0xFF, 0xE0][..], &job.to_be_bytes()].concat());
        // The same media for several jobs would be a duplicate upload: make each body its own.
        let mp4 = [mp4, job.to_be_bytes().to_vec()].concat();
        assert!(put(&app, &format!("/v1/clips/jobs/{job}/poster"), &key, jpg).await.is_success());
        assert!(put(&app, &format!("/v1/clips/jobs/{job}"), &key, mp4).await.is_success());
    }
    // Two featured; Player Three's Share links Off.
    exec(db, "UPDATE highlights SET featured_at = 1, feature_rank = 1 WHERE id = (SELECT MIN(id) FROM highlights)").await;
    exec(db, "UPDATE highlights SET featured_at = 1, feature_rank = 2 WHERE id = (SELECT MAX(id) FROM highlights)").await;
    exec(db, "UPDATE accounts SET hl_share = 0 WHERE id = 3").await;
    let shares: Vec<(String, i64)> =
        sqlx::query_as("SELECT share_id, set_id FROM highlights ORDER BY id").fetch_all(db).await.unwrap();
    println!("{picked} sets picked, {} clips rendered", jobs.len());
    let u = &app.url;
    println!("highlights: {u}/highlights  home: {u}/  ladder: {u}/ladder  player 1: {u}/ladder/players/1");
    for (s, set) in &shares {
        println!("set {set}: {u}/highlights/{s}  embed: {u}/highlights/{s}/embed");
    }
    if let Some(out) = out {
        let doc = json!({
            "url": u,
            "origin": TEST_ORIGIN,
            "shares": shares.iter().map(|(s, set)| json!({"share_id": s, "set": set})).collect::<Vec<_>>(),
            "player": identity(&app, &TestWeb::player("s1")),
            "admin": identity(&app, &TestWeb::admin("sub-admin")),
        });
        std::fs::write(&out, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
        println!("identity headers: {}", out.display());
    }
    println!("ready");
    let _ = tokio::task::spawn_blocking(|| for _ in std::io::stdin().lines().map_while(Result::ok) {}).await;
}
