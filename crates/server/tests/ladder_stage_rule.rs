//! The ladder's stage rule (ladder/procedure.rs `random_then_loser_picks`): game 1 on a random
//! legal stage, then the previous game's loser picks, never the stage of their own last win in
//! the set (Dave's stupid rule); the queue status' fields and the set procedure endpoints.

use autobracket_server::db::{begin_write, now_unix};
use autobracket_server::ladder::config::ProcedureSecret;
use autobracket_server::ladder::procedure::{self, Loaded, LADDER_PRESET};
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use bracket::procedure::{By, MvKind, StepKind};
use reqwest::Method;
use serde_json::{json, Value};

const SECRET: &str = "procedure-secret-for-tests-0123456789";
const FD: i64 = 32;
const BF: i64 = 31;
const PS: i64 = 3;

fn ladder_cfg() -> LadderConfig {
    LadderConfig {
        members_only: false,
        verify_sample_pct: 0,
        procedure_secret: Some(ProcedureSecret(SECRET.into())),
        ..LadderConfig::default()
    }
}

fn bearer(app: &TestApp, sub: &str) -> String {
    let now = now_unix();
    let jwt = app.sign_id_token(
        "t1",
        &json!({"iss": TEST_ISSUER, "aud": [TEST_NATIVE_CLIENT_ID], "sub": sub, "iat": now, "exp": now + 3600}),
    );
    format!("Bearer {jwt}")
}

async fn call(app: &TestApp, sub: &str, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let mut r = reqwest::Client::new()
        .request(method, format!("{}{path}", app.url))
        .header("authorization", bearer(app, sub));
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

/// sub-1 (TEST#001, side a) and sub-2 (TEST#002, side b) paired into an active ladder set whose
/// stage rule has started (`start_new`, as the queue's tick does). Returns the set id.
async fn ladder_set(app: &TestApp) -> i64 {
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("warn").try_init();
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
        let r = call(app, sub, Method::POST, "/ladder/api/queue", None).await;
        assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
    let id: i64 = sqlx::query_scalar("SELECT id FROM ladder_sets WHERE state = 'active' ORDER BY id DESC LIMIT 1")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let cfg = app.state.cfg.ladder.clone().unwrap();
    let mut tx = begin_write(&app.state.db).await.unwrap();
    procedure::start_new(&mut tx, &cfg, now_unix()).await.unwrap();
    tx.commit().await.unwrap();
    id
}

async fn loaded(app: &TestApp, id: i64) -> Loaded {
    let mut conn = app.state.db.acquire().await.unwrap();
    procedure::load(&mut conn, id).await.unwrap().expect("a procedure")
}

/// Game `n` of set `id` counted on `stage`, won by `winner` (0 = side a), then the next game's
/// procedure begins (ingest.rs `settle` → `advance`).
async fn won(app: &TestApp, id: i64, n: i64, stage: i64, winner: i64) {
    sqlx::query(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b,
             winner_side, last_frame, client, replay_sha256)
         VALUES (?, ?, ?, 'counted', ?, ?, 20, 2, ?, 4000, 'test', '')",
    )
    .bind(id)
    .bind(format!("g{n}"))
    .bind(n)
    .bind(n)
    .bind(stage)
    .bind(winner)
    .execute(&app.state.db)
    .await
    .unwrap();
    let mut tx = begin_write(&app.state.db).await.unwrap();
    procedure::advance(&mut tx, id, usize::try_from(n).unwrap(), now_unix()).await.unwrap();
    tx.commit().await.unwrap();
}

async fn queue(app: &TestApp, sub: &str) -> Value {
    call(app, sub, Method::GET, "/ladder/api/queue", None).await.json().await.unwrap()
}

async fn proc_state(app: &TestApp, sub: &str, id: i64) -> Value {
    let r = call(app, sub, Method::GET, &format!("/ladder/api/sets/{id}/procedure?wait=0"), None).await;
    assert_eq!(r.status(), 200);
    r.json().await.unwrap()
}

async fn pick(app: &TestApp, sub: &str, id: i64, stage: i64) -> (u16, Value) {
    let s = proc_state(app, sub, id).await;
    let body = json!({"rev": s["rev"], "game_no": s["game_no"], "kind": "pick", "value": stage});
    let r = call(app, sub, Method::POST, &format!("/ladder/api/sets/{id}/procedure/moves"), Some(body)).await;
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

/// sub-1 (side a) and sub-2 (side b) paired into an active ladder set, its rule given as it
/// became active, its procedure not started yet: its game is live on the relay from before it
/// became active, so the queue's background tick holds it back
/// (`app.relay_following(id, false)` lets it start). Returns the set id.
async fn unstarted_set(app: &TestApp) -> i64 {
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
        assert_eq!(r.status(), 204);
        let r = call(app, sub, Method::POST, "/ladder/api/queue", None).await;
        assert_eq!(r.status(), 204);
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let (id, a, b): (i64, i64, i64) = sqlx::query_as("SELECT id, a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    app.relay_following(id, true);
    for acc in [a, b] {
        ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
    }
    id
}

/// Game 1's stage is the site's random draw among the legal stages, made when the set starts, and
/// the queue status carries it with no picker.
#[tokio::test]
async fn game_one_is_a_random_legal_stage() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    let l = loaded(&app, id).await;
    assert_eq!(l.def.preset, LADDER_PRESET);
    assert_eq!(l.row.game, 1);
    assert_eq!(l.moves.len(), 1);
    assert_eq!((l.moves[0].kind, l.moves[0].by), (MvKind::RandomStage, By::Auto));
    let st = l.state().unwrap();
    let legal = ladder_cfg().legal_stages;
    let chosen = st.chosen_stage.expect("game 1's stage");
    assert!(legal.contains(&chosen), "{chosen} not in {legal:?}");
    // The HMAC draw over the legal stages, in list order.
    let r = procedure::rolls(SECRET.as_bytes(), id, 1);
    assert_eq!(usize::from(legal.iter().position(|s| *s == chosen).unwrap()), (r.roll("random_stage", 0) % legal.len() as u64) as usize);
    assert!(st.done && st.step.is_none());

    for sub in ["sub-1", "sub-2"] {
        let q = queue(&app, sub).await;
        assert_eq!(q["state"], "matched", "{q}");
        assert_eq!(q["stage_rule"], LADDER_PRESET);
        assert_eq!(q["stage_game"], 1);
        assert_eq!(q["chosen_stage"], chosen);
        assert_eq!(q["picker"], Value::Null);
        assert_eq!(q["pick_deadline"], Value::Null);
        assert_eq!(q["excluded_stages"], json!([]));
        assert!(q.get("procedure").is_none(), "{q}");
    }
    let s = proc_state(&app, "sub-1", id).await;
    assert_eq!(s["stage_rule"], LADDER_PRESET);
    assert_eq!(s["phase"], "ready");
    assert_eq!(s["chosen_stage"], chosen);
    // Another start makes no second draw.
    let mut tx = begin_write(&app.state.db).await.unwrap();
    assert!(procedure::start_new(&mut tx, &ladder_cfg(), now_unix()).await.unwrap().is_empty());
    tx.commit().await.unwrap();
    assert_eq!(loaded(&app, id).await.moves.len(), 1);
}

/// After game 1 the loser (and only the loser) picks game 2's stage, with `pick_secs` to do it; a
/// picker with no win in the set has nothing excluded.
#[tokio::test]
async fn the_loser_picks_and_the_winner_cannot() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    let before = now_unix();
    won(&app, id, 1, BF, 0).await;
    sqlx::query("UPDATE ladder_sets SET wins_a = 1 WHERE id = ?").bind(id).execute(&app.state.db).await.unwrap();

    let st = loaded(&app, id).await.state().unwrap();
    let step = st.step.expect("the pick");
    assert_eq!((step.kind, step.slot, step.timer_s), (StepKind::Pick, Some(1), 30));
    assert_eq!(st.chosen_stage, None);

    let qb = queue(&app, "sub-2").await;
    assert_eq!(qb["stage_game"], 2, "{qb}");
    assert_eq!(qb["picker"], "me");
    assert_eq!(qb["chosen_stage"], Value::Null);
    assert_eq!(qb["excluded_stages"], json!([]), "no win, no exclusion");
    let deadline = qb["pick_deadline"].as_i64().unwrap();
    assert!((before + 30..=now_unix() + 31).contains(&deadline), "{deadline}");
    let qa = queue(&app, "sub-1").await;
    assert_eq!(qa["picker"], "opponent");
    assert_eq!(qa["pick_deadline"], deadline);

    let s = proc_state(&app, "sub-2", id).await;
    assert_eq!((s["step"]["kind"].as_str(), s["step"]["who"].as_str()), (Some("pick"), Some("me")), "{s}");
    assert_eq!(s["excluded_stages"], json!([]));

    // The winner cannot pick.
    let (code, body) = pick(&app, "sub-1", id, FD).await;
    assert_eq!(code, 409, "{body}");
    assert_eq!(body["code"], "not_your_turn");
    // The loser can, any legal stage (the one just played too).
    let (code, body) = pick(&app, "sub-2", id, BF).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["chosen_stage"], BF);
    assert_eq!(body["phase"], "ready");
    let qa = queue(&app, "sub-1").await;
    assert_eq!((qa["chosen_stage"].as_i64(), qa["picker"].clone()), (Some(BF), Value::Null));
    // A stage outside the legal list is refused (game 3, 1-1: side a lost game 2 and picks).
    won(&app, id, 2, BF, 1).await;
    let (code, body) = pick(&app, "sub-1", id, 1).await;
    assert_eq!((code, body["code"].as_str()), (409, Some("not_in_pool")), "{body}");
}

/// Dave's stupid rule: a picker who won game 1 on FD and lost game 2 cannot pick FD for game 3
/// (409 `dsr`), and the API lists FD as excluded.
#[tokio::test]
async fn the_picker_cannot_pick_their_last_win() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    won(&app, id, 1, FD, 0).await;
    won(&app, id, 2, PS, 1).await;
    let q = queue(&app, "sub-1").await;
    assert_eq!(q["stage_game"], 3, "{q}");
    assert_eq!(q["picker"], "me");
    assert_eq!(q["excluded_stages"], json!([FD]));
    let s = proc_state(&app, "sub-1", id).await;
    assert_eq!(s["excluded_stages"], json!([FD]));
    let fd = s["stages"].as_array().unwrap().iter().find(|c| c["id"] == FD).unwrap();
    assert_eq!(fd["state"], "won_here", "{fd}");
    // The opponent sees the same exclusion.
    assert_eq!(queue(&app, "sub-2").await["excluded_stages"], json!([FD]));

    let (code, body) = pick(&app, "sub-1", id, FD).await;
    assert_eq!(code, 409, "{body}");
    assert_eq!(body["code"], "dsr");
    let (code, body) = pick(&app, "sub-1", id, PS).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["chosen_stage"], PS);
}

/// A pick not made in time is made by the site: a random legal stage, never the excluded one.
#[tokio::test]
async fn a_timed_out_pick_is_random_and_avoids_the_last_win() {
    // Two legal stages: with FD excluded, the draw can only be BF.
    let cfg = LadderConfig { legal_stages: vec![BF as u16, FD as u16], ..ladder_cfg() };
    let app = TestApp::spawn_identity(|c| c.ladder = Some(cfg.clone())).await;
    let id = ladder_set(&app).await;
    won(&app, id, 1, FD, 0).await;
    won(&app, id, 2, BF, 1).await;
    let st = loaded(&app, id).await.state().unwrap();
    let deadline = st.step.unwrap().deadline();
    let l = loaded(&app, id).await;
    let wall = l.row.wall(deadline, now_unix());

    // Not yet due.
    let mut tx = begin_write(&app.state.db).await.unwrap();
    assert_eq!(procedure::run_due(&mut tx, SECRET.as_bytes(), id, wall).await.unwrap(), 0);
    assert_eq!(procedure::run_due(&mut tx, SECRET.as_bytes(), id, wall + 1).await.unwrap(), 1);
    tx.commit().await.unwrap();
    let l = loaded(&app, id).await;
    let last = l.moves.last().unwrap();
    assert_eq!((last.kind, last.by, last.slot), (MvKind::Pick, By::Auto, 0));
    assert_eq!(l.state().unwrap().chosen_stage, Some(BF as u16));
    let s = proc_state(&app, "sub-1", id).await;
    assert_eq!(s["last_auto"], json!({"kind": "pick", "who": "me"}));

    // With the full list, the timeout draw is a legal stage other than the last win.
    let app = TestApp::spawn_identity(|c| c.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    won(&app, id, 1, FD, 1).await;
    won(&app, id, 2, PS, 0).await;
    let mut tx = begin_write(&app.state.db).await.unwrap();
    procedure::run_due(&mut tx, SECRET.as_bytes(), id, now_unix() + 120).await.unwrap();
    tx.commit().await.unwrap();
    let chosen = loaded(&app, id).await.state().unwrap().chosen_stage.unwrap();
    assert!(ladder_cfg().legal_stages.contains(&chosen) && i64::from(chosen) != FD, "{chosen}");
}

/// A game played on another stage than the chosen one is checked as a bracket set's is: excluded
/// as `wrong_stage` (the players may keep it).
#[tokio::test]
async fn a_game_on_another_stage_is_a_wrong_stage() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    let chosen = loaded(&app, id).await.state().unwrap().chosen_stage.unwrap();
    let other = ladder_cfg().legal_stages.into_iter().find(|s| *s != chosen).unwrap();
    let mut conn = app.state.db.acquire().await.unwrap();
    let ok = procedure::check_game(&mut conn, id, chosen, [20, 2]).await.unwrap();
    assert_eq!((ok.proc_game, ok.wrong_stage, ok.character), (Some(1), None, None));
    let bad = procedure::check_game(&mut conn, id, other, [20, 2]).await.unwrap();
    assert!(bad.wrong_stage.unwrap().starts_with(procedure::WRONG_STAGE));
}

/// Without `procedure_secret` a ladder set has no stage rule: the status carries no stage fields
/// (the client keeps its own random stage) and the set has no procedure.
#[tokio::test]
async fn no_secret_no_stage_rule() {
    let cfg = LadderConfig { procedure_secret: None, ..ladder_cfg() };
    let app = TestApp::spawn_identity(|c| c.ladder = Some(cfg.clone())).await;
    let id = ladder_set(&app).await;
    let q = queue(&app, "sub-1").await;
    assert_eq!(q["state"], "matched", "{q}");
    assert!(q.get("stage_rule").is_none() && q.get("chosen_stage").is_none(), "{q}");
    let r = call(&app, "sub-1", Method::GET, &format!("/ladder/api/sets/{id}/procedure?wait=0"), None).await;
    assert_eq!(r.status(), 404);
}

/// The queue's tick drives a ladder set's pick timer like a bracket set's.
#[tokio::test]
async fn the_tick_runs_a_ladder_sets_due_pick() {
    let cfg = LadderConfig { pick_secs: 1, ..ladder_cfg() };
    let app = TestApp::spawn_identity(|c| c.ladder = Some(cfg.clone())).await;
    let id = ladder_set(&app).await;
    won(&app, id, 1, BF, 0).await;
    assert_eq!(loaded(&app, id).await.state().unwrap().step.unwrap().timer_s, 1);
    ladder::queue::tick(&app.state, now_unix() + 5).await.unwrap();
    let st = loaded(&app, id).await.state().unwrap();
    assert!(st.chosen_stage.is_some(), "{st:?}");
}

/// The rule's cut-off: a ladder set already active when the rule came in (the site updated, or
/// the secret first configured) plays as before, even with no game recorded yet (game 1 may be
/// under way); a set made active afterwards gets the rule.
#[tokio::test]
async fn a_set_active_before_the_rule_plays_as_before() {
    let off = LadderConfig { procedure_secret: None, ..ladder_cfg() };
    let app = TestApp::spawn_identity(|c| c.ladder = Some(off.clone())).await;
    let id = ladder_set(&app).await;
    let def: Option<String> = sqlx::query_scalar("SELECT proc_def FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(def, None);
    // The rule comes in (the secret set): the set under way is not started.
    let mut tx = begin_write(&app.state.db).await.unwrap();
    let started = procedure::start_new(&mut tx, &ladder_cfg(), now_unix()).await.unwrap();
    tx.commit().await.unwrap();
    assert!(started.is_empty(), "{started:?}");
    let q = queue(&app, "sub-1").await;
    assert!(q.get("stage_rule").is_none(), "{q}");
    let r = call(&app, "sub-1", Method::GET, &format!("/ladder/api/sets/{id}/procedure?wait=0"), None).await;
    assert_eq!(r.status(), 404);
}

/// A ladder set whose game is live on the relay is not started (its game 1 is being played);
/// once it is not, it is.
#[tokio::test]
async fn a_live_set_is_not_started() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = unstarted_set(&app).await;
    let def: Option<String> = sqlx::query_scalar("SELECT proc_def FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(def.is_some(), "the rule is given as the set becomes active");
    let mut tx = begin_write(&app.state.db).await.unwrap();
    assert!(procedure::start_new_except(&mut tx, &ladder_cfg(), now_unix(), &[id]).await.unwrap().is_empty());
    tx.commit().await.unwrap();
    let mut tx = begin_write(&app.state.db).await.unwrap();
    assert_eq!(procedure::start_new_except(&mut tx, &ladder_cfg(), now_unix(), &[]).await.unwrap(), vec![id]);
    tx.commit().await.unwrap();
}

/// A client's first pick, at the `stage_rev` the queue status gave it and with its
/// `X-Procedure-Steps` (new caps, which bump the revision), is not refused as stale.
#[tokio::test]
async fn a_first_pick_at_the_status_revision_counts() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    won(&app, id, 1, BF, 0).await;
    let q = queue(&app, "sub-2").await;
    assert_eq!(q["picker"], "me", "{q}");
    let body = json!({"rev": q["stage_rev"], "game_no": q["stage_game"], "kind": "pick", "value": FD});
    let r = reqwest::Client::new()
        .post(format!("{}/ladder/api/sets/{id}/procedure/moves", app.url))
        .header("authorization", bearer(&app, "sub-2"))
        .header("x-procedure-steps", "pick")
        .json(&body)
        .send()
        .await
        .unwrap();
    let code = r.status().as_u16();
    let s: Value = r.json().await.unwrap();
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["chosen_stage"], FD);
}

/// A set voided by the tick (no-show) bumps its revision, so a set page's long-poll ends at once.
#[tokio::test]
async fn a_void_wakes_the_set_page() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    let before = proc_state(&app, "sub-1", id).await;
    let rev = before["rev"].as_i64().unwrap();
    ladder::queue::tick(&app.state, now_unix() + ladder_cfg().no_show_secs + 5).await.unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(state, "void");
    let after = proc_state(&app, "sub-1", id).await;
    assert!(after["rev"].as_i64().unwrap() > rev, "{after}");
    assert_eq!(after["phase"], "done");
}

/// The pending window: a ladder set under the rule whose procedure has not started yet (held back
/// while its game is live on the relay, or before the tick reaches it) still carries the rule in
/// both players' status, from `GET /ladder/api/queue` and the presence POST alike: game 1, nothing
/// chosen, no picker. Once it starts, game 1's random stage, at a later revision. A set with a
/// game in before its procedure started never starts: it plays as before, with no stage fields.
#[tokio::test]
async fn a_pending_rule_is_in_the_status() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = unstarted_set(&app).await;
    // Its game live on the relay: the queue's tick holds it back.
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    assert!(procedure::load(&mut app.state.db.acquire().await.unwrap(), id).await.unwrap().is_none());
    let mut rev = None;
    for sub in ["sub-1", "sub-2"] {
        let r = call(&app, sub, Method::POST, "/ladder/api/presence", None).await;
        assert_eq!(r.status(), 200);
        let posted: Value = r.json().await.unwrap();
        for q in [queue(&app, sub).await, posted] {
            assert_eq!(q["state"], "matched", "{q}");
            assert_eq!(q["set_id"], id, "{q}");
            assert_eq!(q["stage_rule"], LADDER_PRESET, "{q}");
            assert_eq!(q["stage_game"], 1, "{q}");
            for f in ["chosen_stage", "picker", "pick_deadline", "last_auto"] {
                assert!(q.get(f).is_some_and(Value::is_null), "{f}: {q}");
            }
            assert_eq!(q["excluded_stages"], json!([]), "{q}");
            assert!(q["stage_rev"].is_i64(), "{q}");
            rev = q["stage_rev"].as_i64();
        }
    }
    let r = call(&app, "sub-1", Method::GET, &format!("/ladder/api/sets/{id}/procedure?wait=0"), None).await;
    assert_eq!(r.status(), 404, "no procedure to read yet");
    // Without the secret nothing would start it: no pending rule.
    let off = LadderConfig { procedure_secret: None, ..ladder_cfg() };
    let mut conn = app.state.db.acquire().await.unwrap();
    assert!(procedure::ladder_stage(&mut conn, &ladder_cfg(), id, 0, now_unix()).await.unwrap().is_some());
    assert_eq!(procedure::ladder_stage(&mut conn, &off, id, 0, now_unix()).await.unwrap(), None);
    drop(conn);

    // The game over on the relay: the tick starts it, game 1's random stage at a later revision.
    app.relay_following(id, false);
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    let q = queue(&app, "sub-1").await;
    assert_eq!(q["stage_rule"], LADDER_PRESET, "{q}");
    assert!(q["chosen_stage"].is_u64(), "{q}");
    assert!(q["picker"].is_null() && q["last_auto"].is_null(), "{q}");
    assert!(q["stage_rev"].as_i64() > rev, "{q}");

    // A game in before the procedure started: the set never starts and plays as before.
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = unstarted_set(&app).await;
    won(&app, id, 1, BF, 0).await;
    app.relay_following(id, false);
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    let q = queue(&app, "sub-1").await;
    assert_eq!(q["state"], "matched", "{q}");
    assert!(q.get("stage_rule").is_none() && q.get("chosen_stage").is_none(), "{q}");
}

/// `last_auto` in the queue status, as the procedure's: null for game 1's random stage, while
/// picking, and for a stage the picker picked; `{"kind": "pick", "who": ...}` from each player's
/// side once a pick timed out and the site picked at random.
#[tokio::test]
async fn the_status_marks_a_timed_out_pick_as_last_auto() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let id = ladder_set(&app).await;
    let q = queue(&app, "sub-1").await;
    assert!(q["chosen_stage"].is_u64() && q["last_auto"].is_null(), "game 1's random stage: {q}");

    // sub-1 (side a) wins game 1: sub-2 picks game 2, and lets the timer run out.
    won(&app, id, 1, FD, 0).await;
    let q = queue(&app, "sub-2").await;
    assert_eq!(q["picker"], "me", "{q}");
    assert!(q["chosen_stage"].is_null() && q["last_auto"].is_null(), "{q}");
    let mut tx = begin_write(&app.state.db).await.unwrap();
    assert_eq!(procedure::run_due(&mut tx, SECRET.as_bytes(), id, now_unix() + 120).await.unwrap(), 1);
    tx.commit().await.unwrap();
    let (me, opp) = (queue(&app, "sub-2").await, queue(&app, "sub-1").await);
    assert_eq!(me["last_auto"], json!({"kind": "pick", "who": "me"}), "{me}");
    assert_eq!(opp["last_auto"], json!({"kind": "pick", "who": "opponent"}), "{opp}");
    assert!(me["chosen_stage"].is_u64() && me["chosen_stage"] == opp["chosen_stage"], "{me} {opp}");
    assert!(me["picker"].is_null(), "{me}");
    assert_eq!(proc_state(&app, "sub-2", id).await["last_auto"], me["last_auto"]);

    // sub-2 wins game 2: sub-1 picks game 3 in time; no longer the site's pick.
    won(&app, id, 2, me["chosen_stage"].as_i64().unwrap(), 1).await;
    let q = queue(&app, "sub-1").await;
    assert_eq!(q["picker"], "me", "{q}");
    assert!(q["last_auto"].is_null(), "a new game's pick: {q}");
    let (code, s) = pick(&app, "sub-1", id, PS).await;
    assert_eq!(code, 200, "{s}");
    for sub in ["sub-1", "sub-2"] {
        let q = queue(&app, sub).await;
        assert_eq!(q["chosen_stage"], PS, "{q}");
        assert!(q["last_auto"].is_null(), "{q}");
    }
}
