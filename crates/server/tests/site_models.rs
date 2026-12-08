//! The site models' server side: `/models/`, the approval allowlist, the frames route and the
//! recap worker's models pass. Synthetic weights and replays only.

use std::path::Path;
use std::sync::Arc;

use autobracket_server::config::Config;
use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig, OneSided};
use autobracket_server::recap::worker;
use autobracket_server::recap::{self, Card};
use autobracket_server::testkit::{store_replays_as, Stored, TestApp, TestWeb};
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha2::Digest;
use sqlx::SqlitePool;
use stats_engine::testkit::{site_danger_weights, site_punish_weights};
use stats_engine::{Models, Weights};

fn danger_bytes() -> Vec<u8> {
    site_danger_weights("mlp", 16, 1)
}

/// A synthetic punish model that expects some damage from both openings of `slp_fight` (a
/// random one often clamps to zero), found by seed once.
fn punish_bytes() -> Vec<u8> {
    static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    BYTES
        .get_or_init(|| {
            let file = slp_fight(1).build();
            (2..500)
                .map(|seed| site_punish_weights(16, seed))
                .find(|bytes| {
                    let mut m = Models::default();
                    m.set("punish", bytes).unwrap();
                    let g = stats_engine::analyse(&m, &file).unwrap();
                    g.openings.len() >= 2 && g.openings.iter().all(|o| o.expected.is_some_and(|e| e > 1.0))
                })
                .expect("a seed with positive expected damage")
        })
        .clone()
}

fn id_of(bytes: &[u8]) -> String {
    Weights::from_bytes(bytes).unwrap().id
}

const HABITS: &str = r#"{"version":"pop-1","bands":[1.0,2.0,3.0],"min_n":1,"cells":{}}"#;

/// The table's id: the first 12 hex digits of the SHA-256 of its bytes (its `version` is a label).
fn habits_id() -> String {
    hex::encode(sha2::Sha256::digest(HABITS.as_bytes()))[..12].to_owned()
}

/// A models directory with `danger.bin` and `punish.bin`, and `habits_pop.json` when asked.
fn models_dir(habits: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("danger.bin"), danger_bytes()).unwrap();
    std::fs::write(dir.path().join("punish.bin"), punish_bytes()).unwrap();
    if habits {
        std::fs::write(dir.path().join("habits_pop.json"), HABITS).unwrap();
    }
    dir
}

async fn app_with(dir: &Path, approved: &[String], local: bool) -> TestApp {
    let (dir, approved) = (dir.to_path_buf(), approved.to_vec());
    TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() });
        cfg.models.dir = Some(dir);
        cfg.models.approved = approved;
        cfg.models.serve_unapproved_locally = local;
    })
    .await
}

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() })
    })
    .await
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new().get(format!("{}{path}", app.url)).send().await.unwrap()
}

// ---- /models/ ----

#[tokio::test]
async fn models_route_serves_only_approved() {
    let dir = models_dir(true);
    let (danger, punish) = (danger_bytes(), punish_bytes());
    let (did, pid) = (id_of(&danger), id_of(&punish));
    let app = app_with(dir.path(), std::slice::from_ref(&did), false).await;

    let res = get(&app, &format!("/models/danger.bin?v={did}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "public, max-age=31536000, immutable");
    assert_eq!(res.bytes().await.unwrap().as_ref(), danger.as_slice());

    // Loaded but not approved, a wrong or missing `v`, an unknown or absent file: 404.
    for path in [
        format!("/models/punish.bin?v={pid}"),
        format!("/models/danger.bin?v={pid}"),
        "/models/danger.bin".to_owned(),
        format!("/models/danger.bin?v={did}0"),
        format!("/models/other.bin?v={did}"),
        format!("/models/habits_pop.json?v={}", habits_id()),
    ] {
        assert_eq!(get(&app, &path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }

    // The table is approved by its version, and served as JSON.
    // Approving the table's version label approves nothing; its content id does.
    let app = app_with(dir.path(), &["pop-1".into()], false).await;
    assert_eq!(get(&app, "/models/habits_pop.json?v=pop-1").await.status(), StatusCode::NOT_FOUND);
    let hid = habits_id();
    let app = app_with(dir.path(), &[hid.clone()], false).await;
    assert_eq!(get(&app, "/models/habits_pop.json?v=pop-1").await.status(), StatusCode::NOT_FOUND);
    let res = get(&app, &format!("/models/habits_pop.json?v={hid}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/json");
    assert_eq!(res.text().await.unwrap(), HABITS);
}

#[tokio::test]
async fn models_api_lists_servable_only() {
    let dir = models_dir(true);
    let (did, pid) = (id_of(&danger_bytes()), id_of(&punish_bytes()));

    let app = app_with(dir.path(), &[], false).await;
    let v: Value = get(&app, "/ladder/api/models").await.json().await.unwrap();
    assert_eq!(v, json!({"danger": null, "punish": null, "habits": null}));

    let app = app_with(dir.path(), &[pid.clone(), "not-loaded".into()], false).await;
    let v: Value = get(&app, "/ladder/api/models").await.json().await.unwrap();
    assert_eq!(v, json!({"danger": null, "punish": pid, "habits": null}));

    // Local development serves what is loaded (the test app binds loopback).
    let app = app_with(dir.path(), &[], true).await;
    let v: Value = get(&app, "/ladder/api/models").await.json().await.unwrap();
    assert_eq!(v, json!({"danger": did, "punish": pid, "habits": habits_id()}));
    assert_eq!(get(&app, &format!("/models/danger.bin?v={did}")).await.status(), StatusCode::OK);
}

#[test]
fn serve_unapproved_refused_on_public_bind() {
    let mut cfg = Config::new(Vec::new());
    cfg.allow_no_organiser = true;
    cfg.models.serve_unapproved_locally = true;
    for bind in ["127.0.0.1:8080", "[::1]:8080", "localhost:8080"] {
        cfg.bind = bind.into();
        cfg.validate().unwrap_or_else(|e| panic!("{bind}: {e:#}"));
    }
    for bind in ["0.0.0.0:8080", "192.0.2.7:8080", "[::]:8080", "example.com:8080"] {
        cfg.bind = bind.into();
        let err = format!("{:#}", cfg.validate().unwrap_err());
        assert!(err.contains("serve_unapproved_locally"), "{bind}: {err}");
    }
    // Off, any bind is fine.
    cfg.models.serve_unapproved_locally = false;
    cfg.bind = "0.0.0.0:8080".into();
    cfg.validate().unwrap();
}

// ---- fixtures: a rated set of two games with conversions in them ----

async fn account(db: &SqlitePool, sub: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id")
        .bind(sub)
        .fetch_one(db)
        .await
        .unwrap()
}

fn pf(action: u16, percent: f32, stocks: u8) -> PlayerFrame {
    PlayerFrame { action, percent, stocks, facing: 1.0, ..PlayerFrame::default() }
}

/// Port 1 hits port 2 at frame 100 (+18%), port 2 hits port 1 at frame 500 (+25%), and port 1
/// wins on stocks.
fn slp_fight(n: u32) -> SlpBuilder {
    let mut b = SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-7", n)
        .seed(n);
    for f in -123..=800 {
        let (hit1, hit2) = ((500..530).contains(&f), (100..130).contains(&f));
        let (pct1, pct2) = (if f >= 500 { 25.0 } else { 0.0 }, if f >= 100 { 18.0 } else { 0.0 });
        b = b
            .frame_state(f, 1, pf(if hit1 { 0x4B } else { 0x0E }, pct1, 4))
            .frame_state(f, 2, pf(if hit2 { 0x4B } else { 0x0E }, pct2, 4));
    }
    b.frame_state(801, 1, pf(0x0E, 25.0, 2)).frame_state(801, 2, pf(0x0E, 18.0, 0)).end(2, None)
}

/// A rated best-of-3 of two games, each ingested from `slp_fight`. Returns (a, b).
async fn rated_set(app: &TestApp) -> (i64, i64) {
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    for (acc, code, uid) in [(a, "TEST#001", "uid-1"), (b, "TEST#002", "uid-2")] {
        sqlx::query("INSERT INTO ladder_links (account_id, code, slippi_uid, linked_at, verified_at) VALUES (?, ?, ?, 1, 1)")
            .bind(acc)
            .bind(code)
            .bind(uid)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, created_at, last_activity_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, 'active', ?, ?)",
    )
    .bind(a)
    .bind(b)
    .bind(now_unix())
    .bind(now_unix())
    .execute(&app.state.db)
    .await
    .unwrap();
    let bc = Broadcast {
        id: "b1".into(),
        name: "TEST#001".into(),
        broadcaster: Broadcaster { name: "TEST#001".into(), uid: "uid-1".into() },
    };
    for n in 1..=2 {
        ladder::ingest(&app.state, Some(&bc), &slp_fight(n).build(), now_unix()).await.unwrap();
    }
    let state: String = sqlx::query_scalar("SELECT state FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(state, "done");
    (a, b)
}

async fn set_state(app: &TestApp, state: &str) {
    sqlx::query("UPDATE ladder_sets SET state = ? WHERE id = 1").bind(state).execute(&app.state.db).await.unwrap();
}

// ---- the frames route ----

async fn res_etag(app: &TestApp) -> String {
    let res = get(app, "/ladder/api/sets/1/frames/1").await;
    res.headers()["etag"].to_str().unwrap().to_owned()
}

#[tokio::test]
async fn frames_route_blob_roundtrips() {
    frames_blob_roundtrips(Stored::Slp).await;
}

#[tokio::test]
async fn frames_route_blob_roundtrips_from_a_slpz() {
    frames_blob_roundtrips(Stored::Slpz).await;
}

async fn frames_blob_roundtrips(stored: Stored) {
    let app = app().await;
    rated_set(&app).await;
    store_replays_as(&app.state.cfg.replay_dir, stored);
    let res = get(&app, "/ladder/api/sets/1/frames/1").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "public, max-age=86400");
    let body = res.bytes().await.unwrap();
    let file = slp_fight(1).build();
    let want = replay::frames(&file).unwrap();
    assert_eq!(stats_engine::blob::from_blob(&body).unwrap(), want);
    assert!(!body.windows(8).any(|w| w == b"TEST#001" || w == b"TEST#002"), "no connect codes");
    assert!(!body.windows(6).any(|w| w == b"Tester"), "no names");
    // The sha is the ETag: a repeat with it is a 304 and no body.
    let etag = res_etag(&app).await;
    let again = reqwest::Client::new()
        .get(format!("{}/ladder/api/sets/1/frames/1", app.url))
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(again.headers()["etag"], etag.as_str());
    assert!(again.bytes().await.unwrap().is_empty());
    // The second game is its own blob.
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/2").await.status(), StatusCode::OK);
}

#[tokio::test]
async fn frames_route_404s() {
    let app = app().await;
    rated_set(&app).await;
    for path in [
        "/ladder/api/sets/99/frames/1",
        "/ladder/api/sets/1/frames/9",
        "/ladder/api/sets/1/frames/0",
    ] {
        assert_eq!(get(&app, path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
    for state in ["active", "void", "disputed"] {
        set_state(&app, state).await;
        assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::NOT_FOUND, "{state}");
    }
    set_state(&app, "done").await;
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::OK);
    // A game that is not counted, and one whose replay is gone or unreadable.
    sqlx::query("UPDATE ladder_games SET state = 'excluded' WHERE game_no = 1").execute(&app.state.db).await.unwrap();
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::NOT_FOUND);
    let sha: String = sqlx::query_scalar("SELECT replay_sha256 FROM ladder_games WHERE game_no = 2")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let path = app.state.cfg.replay_dir.join("ladder").join("1").join(format!("{sha}.slp"));
    std::fs::remove_file(path.with_extension("slpz")).unwrap();
    std::fs::write(&path, b"not a replay").unwrap();
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/2").await.status(), StatusCode::NOT_FOUND);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/2").await.status(), StatusCode::NOT_FOUND);
}

/// Security audit L2: a set whose player turned public recaps off shows its frames to its two
/// players only (uncached); the parse is kept next to the replay and served from there.
#[tokio::test]
async fn frames_route_follows_the_recap_opt_out_and_keeps_the_parse() {
    let app = app().await;
    let (a, _b) = rated_set(&app).await;
    let sha: String = sqlx::query_scalar("SELECT replay_sha256 FROM ladder_games WHERE game_no = 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let dir = app.state.cfg.replay_dir.join("ladder").join("1");
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::OK);
    assert!(dir.join(format!("{sha}.frames")).exists(), "the parse is kept");
    std::fs::remove_file(dir.join(format!("{sha}.slpz"))).unwrap();
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::OK, "served from the kept parse");

    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = ?").bind(a).execute(&app.state.db).await.unwrap();
    assert_eq!(get(&app, "/ladder/api/sets/1/frames/1").await.status(), StatusCode::NOT_FOUND);
    assert_eq!(app.web(&TestWeb::player("someone-else")).get("/ladder/api/sets/1/frames/1").await.status(), StatusCode::NOT_FOUND);
    let res = app.web(&TestWeb::player("a")).get("/ladder/api/sets/1/frames/1").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
}

#[tokio::test]
async fn frames_route_is_public() {
    let app = app().await;
    rated_set(&app).await;
    // No cookie, no header: an anonymous request for a finished set.
    let res = get(&app, "/ladder/api/sets/1/frames/1").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().get("set-cookie").is_none());
    assert!(!res.bytes().await.unwrap().is_empty());
}

// ---- the recap worker's models pass ----

fn loaded() -> Arc<Models> {
    let mut m = Models::default();
    m.set("danger", &danger_bytes()).unwrap();
    m.set("punish", &punish_bytes()).unwrap();
    Arc::new(m)
}

async fn recap_for(app: &TestApp, viewer: i64) -> (i64, Vec<Card>) {
    let share: String = sqlx::query_scalar("SELECT share_id FROM recaps WHERE subject_id = 1 AND account_id = ?")
        .bind(viewer)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let mut c = app.state.db.acquire().await.unwrap();
    let r = recap::load(&mut c, &share).await.unwrap().unwrap();
    (r.version, r.cards)
}

#[tokio::test]
async fn worker_stores_game_models_and_rebuilds_recap() {
    models_and_recap(Stored::Slp).await;
}

#[tokio::test]
async fn worker_stores_game_models_and_rebuilds_recap_from_a_slpz() {
    models_and_recap(Stored::Slpz).await;
}

async fn models_and_recap(stored: Stored) {
    let app = app().await;
    let (a, b) = rated_set(&app).await;
    store_replays_as(&app.state.cfg.replay_dir, stored);
    let (v1, before) = recap_for(&app, a).await;
    assert!(before.iter().all(|c| !matches!(c, Card::Opening { .. })));
    assert!(matches!(before[0], Card::Result { set_danger: None, .. }));

    assert_eq!(worker::models_step(&app.state, &loaded(), 5).await.unwrap(), 2);
    type Row = (String, Option<String>, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Row> =
        sqlx::query_as("SELECT state, reason, ids_json, danger_json, openings_json FROM game_models ORDER BY game_id")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(rows.len(), 2);
    for (state, reason, ids, danger, openings) in &rows {
        assert_eq!(state, "done", "{reason:?}");
        let ids: Value = serde_json::from_str(ids.as_ref().unwrap()).unwrap();
        assert_eq!(ids, json!({"danger": id_of(&danger_bytes()), "punish": id_of(&punish_bytes())}));
        assert!(danger.is_some() && openings.is_some());
    }

    for viewer in [a, b] {
        let (v2, after) = recap_for(&app, viewer).await;
        assert!(v2 > v1, "{v2}");
        let Card::Result { set_danger: Some(d), .. } = &after[0] else { panic!("{:?}", after[0]) };
        assert_eq!(d.len(), 2);
        assert!(d.iter().all(|p| (0.0..=1.0).contains(p)), "{d:?}");
        let ops: Vec<&Card> = after.iter().filter(|c| matches!(c, Card::Opening { .. })).collect();
        assert!(!ops.is_empty() && ops.len() <= 2, "{ops:?}");
        assert!(matches!(ops[0], Card::Opening { best: true, .. }));
        for c in &ops {
            let Card::Opening { game_no, frame, damage, expected, .. } = c else { unreachable!() };
            assert!((1..=2).contains(game_no) && *frame >= 100);
            assert!(damage.is_finite() && expected.is_finite());
        }
    }
    // The viewer's own conversion: a (port 1) did 18 damage at frame 100 in each game.
    let (_, ca) = recap_for(&app, a).await;
    let Some(Card::Opening { frame, damage, .. }) = ca.iter().find(|c| matches!(c, Card::Opening { best: true, .. })) else {
        panic!()
    };
    assert!((100..=101).contains(frame) && (*damage - 18.0).abs() < 0.01, "{frame} {damage}");
    // b's only opening is the one at frame 500, for 25.
    let (_, cb) = recap_for(&app, b).await;
    let Some(Card::Opening { frame, damage, .. }) = cb.iter().find(|c| matches!(c, Card::Opening { best: true, .. })) else {
        panic!()
    };
    assert!((500..=501).contains(frame) && (*damage - 25.0).abs() < 0.01, "{frame} {damage}");

    // The fact is a label and a signed percent.
    let fact = ca.iter().find_map(|c| match c {
        Card::Fact { label, value } if label == "Openings vs expected" => Some(value.clone()),
        _ => None,
    });
    let fact = fact.unwrap_or_else(|| panic!("openings fact in {ca:?}"));
    assert!(fact.starts_with(['+', '-']) && fact.ends_with('%') && fact[1..fact.len() - 1].parse::<u32>().is_ok(), "{fact}");

    // The panel sits after the swings.
    let kinds: Vec<_> = recap::panels(&ca).into_iter().map(|p| p.kind).collect();
    let at = |k| kinds.iter().position(|x| *x == k).unwrap();
    assert!(at(recap::PanelKind::Openings) < at(recap::PanelKind::Games));

    // Its share image renders, for both sizes.
    let share: String = sqlx::query_scalar("SELECT share_id FROM recaps WHERE subject_id = 1 AND account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let idx = at(recap::PanelKind::Openings);
    for size in ["story", "unfurl"] {
        let res = get(&app, &format!("/r/{share}/{idx}.png?size={size}")).await;
        assert_eq!(res.status(), StatusCode::OK, "{size}");
        assert_eq!(res.headers()["content-type"], "image/png");
    }

    // Nothing left waiting, and a worker without models touches nothing.
    assert_eq!(worker::models_step(&app.state, &loaded(), 6).await.unwrap(), 0);
}

#[tokio::test]
async fn models_pass_without_models_or_replay() {
    let app = app().await;
    rated_set(&app).await;
    assert_eq!(worker::models_step(&app.state, &Arc::new(Models::default()), 5).await.unwrap(), 0);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM game_models").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0);
    std::fs::remove_dir_all(app.state.cfg.replay_dir.join("ladder")).unwrap();
    assert_eq!(worker::models_step(&app.state, &loaded(), 5).await.unwrap(), 2);
    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM game_models").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(states, ["unusable", "unusable"]);
    assert_eq!(worker::models_step(&app.state, &loaded(), 6).await.unwrap(), 0);
}

#[test]
fn old_cards_json_still_loads() {
    let old = r#"[{"type":"result","won":true,"score":[2,0],"opponent":7,"rating_before":1500.0,
        "rating_after":1520.0,"set_series":[0.3]},{"type":"summary","won":true,"score":[2,0],
        "rating_after":1520.0,"delta":20.0}]"#;
    let cards: Vec<Card> = serde_json::from_str(old).unwrap();
    assert!(matches!(&cards[0], Card::Result { set_series: Some(_), set_danger: None, .. }));
}

// ---- approval changes after games were processed ----

async fn cards_of(app: &TestApp, viewer: i64) -> Vec<Card> {
    recap_for(app, viewer).await.1
}

fn openings(cards: &[Card]) -> usize {
    cards.iter().filter(|c| matches!(c, Card::Opening { .. })).count()
}

fn set_danger(cards: &[Card]) -> Option<Vec<f32>> {
    match &cards[0] {
        Card::Result { set_danger, .. } => set_danger.clone(),
        c => panic!("{c:?}"),
    }
}

fn only(kind: &str) -> Arc<Models> {
    let mut m = Models::default();
    match kind {
        "danger" => m.set("danger", &danger_bytes()).unwrap(),
        _ => m.set("punish", &punish_bytes()).unwrap(),
    };
    Arc::new(m)
}

#[tokio::test]
async fn revoked_model_numbers_vanish() {
    let app = app().await;
    let (a, _) = rated_set(&app).await;
    assert_eq!(worker::models_step(&app.state, &loaded(), 5).await.unwrap(), 2);
    let cards = cards_of(&app, a).await;
    assert!(openings(&cards) > 0 && set_danger(&cards).is_some());
    let png = recap::panels(&cards).iter().position(|p| p.kind == recap::PanelKind::Openings).unwrap();
    let share: String = sqlx::query_scalar("SELECT share_id FROM recaps WHERE account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(get(&app, &format!("/r/{share}/{png}.png")).await.status(), StatusCode::OK);

    // Read time: a rebuild under other ids ignores the stored rows without any worker run.
    let mut c = app.state.db.acquire().await.unwrap();
    let other = std::collections::BTreeMap::from([("danger".to_owned(), "000000000000".to_owned())]);
    recap::build_set_recaps_with(&mut c, 1, 6, &other).await.unwrap();
    drop(c);
    let cards = cards_of(&app, a).await;
    assert_eq!((openings(&cards), set_danger(&cards)), (0, None));

    // The punish model is revoked: openings go, danger stays.
    assert_eq!(worker::models_step(&app.state, &only("danger"), 7).await.unwrap(), 2);
    let cards = cards_of(&app, a).await;
    assert_eq!(openings(&cards), 0);
    assert_eq!(set_danger(&cards).map(|d| d.len()), Some(2));
    assert!(!recap::panels(&cards).iter().any(|p| p.kind == recap::PanelKind::Openings));
    // One panel fewer: the old last index is gone from the images.
    let n = recap::panels(&cards).len();
    assert_eq!(get(&app, &format!("/r/{share}/{n}.png")).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&app, &format!("/r/{share}/{}.png", n - 1)).await.status(), StatusCode::OK);
    // Settled: nothing to redo.
    assert_eq!(worker::models_step(&app.state, &only("danger"), 8).await.unwrap(), 0);

    // Every model revoked: the rows are cleared too.
    assert_eq!(worker::models_step(&app.state, &Arc::new(Models::default()), 9).await.unwrap(), 2);
    assert_eq!(set_danger(&cards_of(&app, a).await), None);
    assert_eq!(worker::models_step(&app.state, &Arc::new(Models::default()), 10).await.unwrap(), 0);
}

#[tokio::test]
async fn punish_approved_later_adds_openings() {
    let app = app().await;
    let (a, _) = rated_set(&app).await;
    assert_eq!(worker::models_step(&app.state, &only("danger"), 5).await.unwrap(), 2);
    let cards = cards_of(&app, a).await;
    assert_eq!(openings(&cards), 0);
    assert!(set_danger(&cards).is_some());
    // Punish is approved afterwards: the same games are redone and the openings appear.
    assert_eq!(worker::models_step(&app.state, &loaded(), 6).await.unwrap(), 2);
    assert!(openings(&cards_of(&app, a).await) > 0);
    assert_eq!(worker::models_step(&app.state, &loaded(), 7).await.unwrap(), 0);
}

#[tokio::test]
async fn worker_and_routes_carry_only_approved() {
    let dir = models_dir(false);
    let (did, pid) = (id_of(&danger_bytes()), id_of(&punish_bytes()));
    let app = app_with(dir.path(), std::slice::from_ref(&did), false).await;
    // The store the app loaded: one approved, one not.
    let store = &app.state.models;
    assert!(store.analysis_on());
    assert!(store.analysis().danger.is_some() && store.analysis().punish.is_none());
    assert_eq!(store.analysis().ids().into_iter().collect::<Vec<_>>(), [("danger".to_owned(), did.clone())]);
    // Nothing approved: the worker has nothing to run.
    let none = autobracket_server::models::ModelStore::load(&autobracket_server::config::ModelsConfig {
        dir: Some(dir.path().to_path_buf()),
        ..Default::default()
    });
    assert!(!none.analysis_on());

    let (a, _) = rated_set(&app).await;
    assert_eq!(worker::models_step(&app.state, store.analysis(), 5).await.unwrap(), 2);
    let ids: Vec<String> = sqlx::query_scalar("SELECT ids_json FROM game_models").fetch_all(&app.state.db).await.unwrap();
    for i in &ids {
        assert_eq!(serde_json::from_str::<Value>(i).unwrap(), json!({"danger": did}));
    }
    let cards = cards_of(&app, a).await;
    assert_eq!(openings(&cards), 0);
    assert!(set_danger(&cards).is_some());
    assert_eq!(get(&app, &format!("/models/danger.bin?v={did}")).await.status(), StatusCode::OK);
    assert_eq!(get(&app, &format!("/models/punish.bin?v={pid}")).await.status(), StatusCode::NOT_FOUND);
}

// ---- startup refresh and the worker's spawn ----

#[tokio::test]
async fn startup_refresh_drops_old_model_numbers_before_inference() {
    // Cards made under models A (danger seed 1, punish).
    let app = app().await;
    let (a, b) = rated_set(&app).await;
    assert_eq!(worker::models_step(&app.state, &loaded(), 5).await.unwrap(), 2);
    assert!(openings(&cards_of(&app, a).await) > 0);
    let before: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT ids_json, danger_json FROM game_models ORDER BY game_id").fetch_all(&app.state.db).await.unwrap();

    // "Restart" with danger model B approved instead: a store over a directory holding it.
    let dir = tempfile::tempdir().unwrap();
    let new_danger = site_danger_weights("mlp", 16, 9);
    std::fs::write(dir.path().join("danger.bin"), &new_danger).unwrap();
    let store = autobracket_server::models::ModelStore::load(&autobracket_server::config::ModelsConfig {
        dir: Some(dir.path().to_path_buf()),
        approved: vec![id_of(&new_danger)],
        ..Default::default()
    });
    let mut state = app.state.clone();
    state.models = Arc::new(store);
    assert!(worker::refresh_all(&state, 6).await.unwrap() >= 2);
    for viewer in [a, b] {
        let cards = cards_of(&app, viewer).await;
        assert_eq!((openings(&cards), set_danger(&cards)), (0, None), "{cards:?}");
        assert!(!cards.iter().any(|c| matches!(c, Card::Fact { label, .. } if label == "Openings vs expected")));
    }
    // No inference ran: the stored rows are untouched.
    let after: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT ids_json, danger_json FROM game_models ORDER BY game_id").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(before, after);
    // A second pass has nothing to rewrite.
    assert_eq!(worker::refresh_all(&state, 7).await.unwrap(), 0);
}

#[tokio::test]
async fn refresh_without_models_leaves_pre_branch_recaps_alone() {
    // A recap stored before this branch has no `set_danger` key. With no site models the
    // startup refresh must neither rewrite it nor bump its version.
    let app = app().await;
    rated_set(&app).await;
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, cards_json FROM recaps").fetch_all(&app.state.db).await.unwrap();
    assert!(!rows.is_empty());
    for (id, json) in &rows {
        let old = json.replace(r#","set_danger":null"#, "");
        assert!(!old.contains("set_danger"), "{old}");
        sqlx::query("UPDATE recaps SET cards_json = ? WHERE id = ?").bind(old).bind(id).execute(&app.state.db).await.unwrap();
    }
    let before: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT id, version, cards_json FROM recaps ORDER BY id").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(worker::refresh_all(&app.state, 9).await.unwrap(), 0);
    let after: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT id, version, cards_json FROM recaps ORDER BY id").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(before, after);
}

#[tokio::test]
async fn worker_spawns_with_models_only() {
    // No [recaps] model_path: only approved site models. The worker started by build_app runs
    // the models pass on its own.
    let dir = models_dir(false);
    let ids = [id_of(&danger_bytes()), id_of(&punish_bytes())];
    let app = app_with(dir.path(), &ids, false).await;
    rated_set(&app).await;
    assert!(app.state.cfg.recaps.model_path.is_none());
    let mut rows = 0_i64;
    for _ in 0..60 {
        rows = sqlx::query_scalar("SELECT COUNT(*) FROM game_models WHERE state = 'done'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        if rows == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert_eq!(rows, 2, "the spawned worker processed both games");
}
