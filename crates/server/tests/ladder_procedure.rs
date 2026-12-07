//! Bracket set procedures (ladder/procedure.rs): the move log and its revision, the endpoints and
//! long-poll, timeouts and the return window, the checks after each game, organiser overrides and
//! gentleman's offers.

use std::time::Duration;

use autobracket_server::db::{begin_write, now_unix};
use autobracket_server::ladder::config::ProcedureSecret;
use autobracket_server::ladder::procedure::{self, Loaded};
use autobracket_server::ladder::{self, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb, TEST_ISSUER, TEST_NATIVE_CLIENT_ID};
use bracket::procedure::{By, Mv, MvKind, ProcError};
use bracket::Format;
use reqwest::Method;
use serde_json::{json, Value};

const SECRET: &str = "procedure-secret-for-tests-0123456789";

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

fn req(app: &TestApp, sub: &str, method: Method, path: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .request(method, format!("{}{path}", app.url))
        .header("authorization", bearer(app, sub))
}

async fn call(app: &TestApp, sub: &str, method: Method, path: &str, body: Option<Value>) -> reqwest::Response {
    let mut r = req(app, sub, method, path);
    if let Some(b) = body {
        r = r.json(&b);
    }
    r.send().await.unwrap()
}

async fn link(app: &TestApp, sub: &str, code: &str) {
    let r = call(app, sub, Method::POST, "/ladder/api/link", Some(json!({"code": code}))).await;
    assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
}

/// The account of `sub` owns the bracket player `tag`.
async fn own(app: &TestApp, sub: &str, tag: &str) -> i64 {
    let _ = call(app, sub, Method::GET, "/ladder/api/queue", None).await;
    let acc: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = ?")
        .bind(sub)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    sqlx::query("UPDATE players SET account_id = ? WHERE tag = ?")
        .bind(acc)
        .bind(tag)
        .execute(&app.state.db)
        .await
        .unwrap();
    acc
}

/// A started two-player event, One (sub-1, TEST#001, bracket slot 0) against Two (sub-2,
/// TEST#002), whose set's procedure has started (one tick). Returns `(event, ladder set id)`.
async fn ready_set(app: &TestApp) -> (i64, i64) {
    let _ = tracing_subscriber::fmt().with_test_writer().with_env_filter("warn").try_init();
    let one = app.player("One").await;
    let two = app.player("Two").await;
    let event = app.create_event(Format::SingleElim).await;
    one.sign_up(event).await;
    two.sign_up(event).await;
    own(app, "sub-1", "One").await;
    own(app, "sub-2", "Two").await;
    link(app, "sub-1", "TEST#001").await;
    link(app, "sub-2", "TEST#002").await;
    let r = app.as_to().post_json(&format!("/v1/admin/events/{event}/start"), &json!({})).await;
    assert_eq!(r.status(), 200);
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM ladder_sets WHERE event_id = ? AND bracket_set = 0")
        .bind(event)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    (event, id)
}

async fn loaded(app: &TestApp, id: i64) -> Loaded {
    let mut conn = app.state.db.acquire().await.unwrap();
    procedure::load(&mut conn, id).await.unwrap().expect("a procedure")
}

fn player(slot: u8, kind: MvKind, value: i32) -> Mv {
    Mv { seq: 0, slot, kind, value, by: By::Player, at: 0 }
}

/// Appends a player's move at the current revision; panics on a refusal.
async fn play(app: &TestApp, id: i64, slot: u8, kind: MvKind, value: i32) {
    play_at(app, id, slot, kind, value, now_unix()).await
}

/// [`play`] at wall time `now`.
async fn play_at(app: &TestApp, id: i64, slot: u8, kind: MvKind, value: i32, now: i64) {
    let l = loaded(app, id).await;
    let mut tx = begin_write(&app.state.db).await.unwrap();
    procedure::append(&mut tx, id, l.row.rev, l.row.game, player(slot, kind, value), now, None)
        .await
        .unwrap()
        .unwrap_or_else(|e| panic!("{kind:?} by {slot}: {e}"));
    tx.commit().await.unwrap();
}

async fn move_count(app: &TestApp, id: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM procedure_moves WHERE ladder_set = ?")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

// ---- S3: the move log ----

/// The procedure starts with the set's row: the coin is its first move, so rev 2 (start + coin).
#[tokio::test]
async fn the_coin_is_tossed_when_the_set_is_ready() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let l = loaded(&app, id).await;
    assert_eq!(l.row.game, 1);
    assert_eq!(l.moves.len(), 1);
    assert_eq!((l.moves[0].kind, l.moves[0].by), (MvKind::Coin, By::Auto));
    let st = l.state().unwrap();
    assert!(st.first_mover.is_some());
    // Another tick starts nothing new.
    ladder::queue::tick(&app.state, now_unix()).await.unwrap();
    assert_eq!(move_count(&app, id).await, 1);
    // The coin is the HMAC draw.
    let r = procedure::rolls(SECRET.as_bytes(), id, 1);
    assert_eq!(st.first_mover, Some((r.roll("coin", 0) & 1) as u8));
}

/// Without a secret, bracket sets play as before: no procedure.
#[tokio::test]
async fn no_secret_no_procedure() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { procedure_secret: None, ..ladder_cfg() })
    })
    .await;
    let (_, id) = ready_set(&app).await;
    let mut conn = app.state.db.acquire().await.unwrap();
    assert!(procedure::load(&mut conn, id).await.unwrap().is_none());
}

/// A stale revision is refused and writes nothing.
#[tokio::test]
async fn append_with_a_stale_rev_writes_nothing() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let l = loaded(&app, id).await;
    let before = move_count(&app, id).await;
    let mut tx = begin_write(&app.state.db).await.unwrap();
    let r = procedure::append(&mut tx, id, l.row.rev - 1, 1, player(0, MvKind::Character, 2), now_unix(), None)
        .await
        .unwrap();
    assert_eq!(r.unwrap_err(), ProcError::Stale);
    // The wrong game is stale too.
    let r = procedure::append(&mut tx, id, l.row.rev, 2, player(0, MvKind::Character, 2), now_unix(), None)
        .await
        .unwrap();
    assert_eq!(r.unwrap_err(), ProcError::Stale);
    tx.commit().await.unwrap();
    assert_eq!(move_count(&app, id).await, before);
}

/// Two appends at the same revision: exactly one is written.
#[tokio::test]
async fn concurrent_appends_write_one_move() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let l = loaded(&app, id).await;
    let before = move_count(&app, id).await;
    let (rev, game) = (l.row.rev, l.row.game);
    let go = |slot: u8| {
        let db = app.state.db.clone();
        tokio::spawn(async move {
            let mut tx = begin_write(&db).await.unwrap();
            let r = procedure::append(&mut tx, id, rev, game, player(slot, MvKind::Character, 2), now_unix(), None)
                .await
                .unwrap();
            tx.commit().await.unwrap();
            r.map(|_| ())
        })
    };
    let (a, b) = (go(0), go(1));
    let (a, b) = (a.await.unwrap(), b.await.unwrap());
    assert_eq!(u8::from(a.is_ok()) + u8::from(b.is_ok()), 1, "{a:?} {b:?}");
    assert_eq!(a.err().or(b.err()), Some(ProcError::Stale));
    assert_eq!(move_count(&app, id).await, before + 1);
}

async fn counted_game(app: &TestApp, id: i64, n: i64, stage: i64, chars: (i64, i64), winner: i64) {
    sqlx::query(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b,
             winner_side, last_frame, client, replay_sha256)
         VALUES (?, ?, ?, 'counted', ?, ?, ?, ?, ?, 4000, 'test', '')",
    )
    .bind(id)
    .bind(format!("g{n}"))
    .bind(n)
    .bind(n)
    .bind(stage)
    .bind(chars.0)
    .bind(chars.1)
    .bind(winner)
    .execute(&app.state.db)
    .await
    .unwrap();
}

/// The facts of game 3 from two counted games.
#[tokio::test]
async fn facts_from_counted_games() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let first = loaded(&app, id).await.state().unwrap().first_mover;
    counted_game(&app, id, 1, 31, (20, 2), 0).await;
    counted_game(&app, id, 2, 3, (20, 9), 1).await;
    sqlx::query("UPDATE ladder_sets SET proc_game = 3 WHERE id = ?")
        .bind(id)
        .execute(&app.state.db)
        .await
        .unwrap();
    let l = loaded(&app, id).await;
    let f = &l.facts;
    assert_eq!((f.game_no, f.score, f.prev_winner), (3, [1, 1], Some(1)));
    assert_eq!(f.won_on, [vec![31], vec![3]]);
    assert_eq!(f.last_chars, [Some(20), Some(9)]);
    assert_eq!(f.first_mover, first);
    assert!(l.moves.is_empty());
}

// ---- S4: endpoints and long-poll ----

const CAPS: &str = "character,strike,ban,pick";

async fn get_state(app: &TestApp, sub: &str, id: i64, query: &str, caps: Option<&str>) -> (u16, Value) {
    let mut r = req(app, sub, Method::GET, &format!("/ladder/api/sets/{id}/procedure{query}"));
    if let Some(c) = caps {
        r = r.header("x-procedure-steps", c);
    }
    let r = r.send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

async fn post_move(app: &TestApp, sub: &str, id: i64, body: Value) -> (u16, Value) {
    let r = call(app, sub, Method::POST, &format!("/ladder/api/sets/{id}/procedure/moves"), Some(body)).await;
    (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
}

/// `sub-1` or `sub-2`, whichever moves first (the coin).
async fn first_and_other(app: &TestApp, id: i64) -> (&'static str, &'static str) {
    let (_, s) = get_state(app, "sub-1", id, "", None).await;
    if s["first_mover"] == "me" {
        ("sub-1", "sub-2")
    } else {
        ("sub-2", "sub-1")
    }
}

/// Both players declare (blind) through the endpoint.
async fn declare(app: &TestApp, id: i64, sub: &str, character: i32) -> Value {
    let (_, s) = get_state(app, sub, id, "", None).await;
    let (code, s) = post_move(app, sub, id, json!({"rev": s["rev"], "game_no": s["game_no"], "kind": "character", "value": character})).await;
    assert_eq!(code, 200, "{s}");
    s
}

#[tokio::test]
async fn both_players_first_read_shows_the_coin() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (c1, s1) = get_state(&app, "sub-1", id, "", None).await;
    let (c2, s2) = get_state(&app, "sub-2", id, "", None).await;
    assert_eq!((c1, c2), (200, 200), "{s1}");
    assert_eq!(s1["rev"], s2["rev"]);
    assert_eq!(s1["phase"], "procedure");
    assert_eq!(s1["step"]["kind"], "character");
    assert_eq!(s1["step"]["who"], "both");
    assert_eq!(s1["step"]["timer_s"], 60);
    assert_ne!(s1["first_mover"], s2["first_mover"]);
    assert!(s1["first_mover"] == "me" || s1["first_mover"] == "opponent");
    assert_eq!(s1["characters"], json!({"me": null, "opponent": null}));
    assert_eq!(s1["procedure"], json!({"preset": "melee-standard", "version": 1}));
    assert_eq!(s1["web_url"], format!("https://melee.rs/ladder/sets/{id}"));
    let ids: Vec<i64> = s1["stages"].as_array().unwrap().iter().map(|s| s["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, vec![31, 8, 28, 32, 2, 3]);
    // The queue status names the procedure.
    let q: Value = call(&app, "sub-1", Method::GET, "/ladder/api/queue", None).await.json().await.unwrap();
    assert_eq!(q["procedure"], json!({"preset": "melee-standard", "version": 1}), "{q}");
}

#[tokio::test]
async fn blind_pick_hidden_until_both_declared() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let s = declare(&app, id, "sub-1", 2).await;
    assert_eq!(s["characters"], json!({"me": 2, "opponent": null}));
    let (_, s2) = get_state(&app, "sub-2", id, "", None).await;
    assert_eq!(s2["characters"], json!({"me": null, "opponent": "hidden"}));
    assert_eq!(s2["step"]["who"], "me", "{s2}");
    let s2 = declare(&app, id, "sub-2", 20).await;
    assert_eq!(s2["characters"], json!({"me": 20, "opponent": 2}));
    assert_eq!(s2["step"]["kind"], "strike");
}

#[tokio::test]
async fn strikes_turns_and_refusals() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    declare(&app, id, "sub-1", 2).await;
    declare(&app, id, "sub-2", 20).await;
    let (first, other) = first_and_other(&app, id).await;
    let (_, s) = get_state(&app, first, id, "", None).await;
    assert_eq!((&s["step"]["who"], &s["step"]["left"]), (&json!("me"), &json!(1)));
    let rev = s["rev"].clone();
    // The other player out of turn.
    let (code, body) = post_move(&app, other, id, json!({"rev": rev, "game_no": 1, "kind": "strike", "value": 31})).await;
    assert_eq!((code, &body["code"]), (409, &json!("not_your_turn")), "{body}");
    assert_eq!(body["state"]["rev"], rev);
    // PS is not a starter.
    let (code, body) = post_move(&app, first, id, json!({"rev": rev, "game_no": 1, "kind": "strike", "value": 3})).await;
    assert_eq!((code, &body["code"]), (409, &json!("not_in_pool")));
    let (code, s) = post_move(&app, first, id, json!({"rev": rev, "game_no": 1, "kind": "strike", "value": 31})).await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["stages"][0], json!({"id": 31, "state": "struck", "by": "me"}));
    assert_eq!((&s["step"]["who"], &s["step"]["left"]), (&json!("opponent"), &json!(2)));
    // A stale rev: 409 with the fresh state.
    let (code, body) = post_move(&app, other, id, json!({"rev": rev, "game_no": 1, "kind": "strike", "value": 8})).await;
    assert_eq!((code, &body["code"]), (409, &json!("stale")));
    assert_eq!(body["state"]["rev"], s["rev"]);
    assert_eq!(body["state"]["stages"][0]["by"], "opponent");
    // A kind players do not send.
    let (code, body) = post_move(&app, other, id, json!({"rev": s["rev"], "game_no": 1, "kind": "coin", "value": 1})).await;
    assert_eq!((code, &body["code"]), (400, &json!("bad_kind")));
    // The web page's session (cookie and CSRF header) moves too.
    let r = app
        .web(&TestWeb::player(other))
        .post_json(&format!("/ladder/api/sets/{id}/procedure/moves"), &json!({"rev": s["rev"], "game_no": 1, "kind": "strike", "value": 8}))
        .await;
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn only_the_sets_players_see_it() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (code, body) = get_state(&app, "sub-3", id, "", None).await;
    assert_eq!((code, &body["code"]), (403, &json!("not_your_set")));
    let (code, _) = post_move(&app, "sub-3", id, json!({"rev": 0, "game_no": 1, "kind": "character", "value": 2})).await;
    assert_eq!(code, 403);
    let (code, _) = get_state(&app, "sub-1", id + 100, "", None).await;
    assert_eq!(code, 404);
}

#[tokio::test]
async fn long_poll_wakes_on_a_move_and_wait_zero_answers_at_once() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (_, s) = get_state(&app, "sub-1", id, "", None).await;
    let rev = s["rev"].as_i64().unwrap();
    // wait=0 with the current rev: at once.
    let t = std::time::Instant::now();
    let (code, s0) = get_state(&app, "sub-1", id, &format!("?rev={rev}&wait=0"), None).await;
    assert_eq!((code, s0["rev"].as_i64()), (200, Some(rev)));
    assert!(t.elapsed() < Duration::from_secs(2));
    // A held poll returns soon after the opponent's move.
    let (url, auth) = (format!("{}/ladder/api/sets/{id}/procedure?rev={rev}&wait=20", app.url), bearer(&app, "sub-1"));
    let poll = tokio::spawn(async move {
        let r = reqwest::Client::new().get(url).header("authorization", auth).send().await.unwrap();
        let body: Value = r.json().await.unwrap();
        (std::time::Instant::now(), body)
    });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!poll.is_finished(), "held until a change");
    declare(&app, id, "sub-2", 9).await;
    let moved = std::time::Instant::now();
    let (back, body) = poll.await.unwrap();
    let lag = back.saturating_duration_since(moved);
    assert!(lag < Duration::from_millis(500), "returned {lag:?} after the move");
    assert_eq!(body["rev"].as_i64(), Some(rev + 1));
    assert_eq!(body["characters"]["opponent"], "hidden");
}

#[tokio::test]
async fn caps_header_flips_front() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (_, s) = get_state(&app, "sub-1", id, "", Some(CAPS)).await;
    assert_eq!(s["front"], "web", "only one side announced");
    let (_, s) = get_state(&app, "sub-2", id, "", Some(CAPS)).await;
    assert_eq!(s["front"], "game");
    // A client that cannot draw characters hands the step to the web.
    let (_, s) = get_state(&app, "sub-2", id, "", Some("strike,ban,pick")).await;
    assert_eq!(s["front"], "web");
}

// ---- S5: timeouts, missed turns and the return window ----

/// The current step's deadline (wall) and slot.
async fn deadline(app: &TestApp, id: i64, now: i64) -> (i64, Option<u8>) {
    let l = loaded(app, id).await;
    let st = l.state().unwrap();
    let step = st.step.expect("a step");
    (l.row.wall(step.deadline(), now), step.slot)
}

async fn tick_at(app: &TestApp, now: i64) {
    ladder::queue::tick(&app.state, now).await.unwrap();
}

/// Game 1 after both declared: `(first mover's slot, wall time of the declarations)`.
async fn at_strikes(app: &TestApp, id: i64) -> (u8, i64) {
    let t = now_unix();
    play_at(app, id, 0, MvKind::Character, 2, t).await;
    play_at(app, id, 1, MvKind::Character, 20, t).await;
    let first = loaded(app, id).await.state().unwrap().first_mover.unwrap();
    (first, t)
}

#[tokio::test]
async fn a_missed_turn_is_a_random_move_and_a_real_move_resets_the_count() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (first, t) = at_strikes(&app, id).await;
    let (due, slot) = deadline(&app, id, t).await;
    assert_eq!((due, slot), (t + 20, Some(first)));
    // Not before the deadline.
    tick_at(&app, due).await;
    assert_eq!(loaded(&app, id).await.moves.len(), 3);
    tick_at(&app, due + 1).await;
    let l = loaded(&app, id).await;
    assert_eq!(l.moves.len(), 4, "one auto strike");
    let m = l.moves[3];
    assert_eq!((m.kind, m.by, m.slot), (MvKind::Strike, By::Auto, first));
    let note: Option<String> = sqlx::query_scalar("SELECT note FROM procedure_moves WHERE ladder_set = ? AND seq = 3")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(note.as_deref(), Some("P04"));
    let st = l.state().unwrap();
    assert_eq!(st.missed[usize::from(first)], 1);
    // The player's view says a time's-up strike was theirs.
    let sub = if first == 0 { "sub-1" } else { "sub-2" };
    let (_, v) = get_state(&app, sub, id, "", None).await;
    assert_eq!(v["last_auto"], json!({"kind": "strike", "who": "me"}));
    assert_eq!(v["missed"]["me"], 1);
    // The other strikes 2 by hand; the first mover's last strike by hand resets its count.
    let other = 1 - first;
    for _ in 0..2 {
        let open = loaded(&app, id).await.state().unwrap();
        let s = open.stages.iter().find(|s| s.cell == bracket::procedure::StageCell::Open).unwrap().id;
        play_at(&app, id, other, MvKind::Strike, i32::from(s), due + 2).await;
    }
    let open = loaded(&app, id).await.state().unwrap();
    let s = open.stages.iter().find(|s| s.cell == bracket::procedure::StageCell::Open).unwrap().id;
    play_at(&app, id, first, MvKind::Strike, i32::from(s), due + 3).await;
    let st = loaded(&app, id).await.state().unwrap();
    assert_eq!(st.missed, [0, 0]);
    assert!(st.done);
}

/// Two missed turns in a row: the set waits for the player (timers frozen); a request from them
/// brings the procedure back; not back in 2:00 forfeits the set.
#[tokio::test]
async fn two_missed_turns_wait_then_return_or_forfeit() {
    for comes_back in [true, false] {
        let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
        let (event, id) = ready_set(&app).await;
        let (first, t) = at_strikes(&app, id).await;
        let other = 1 - first;
        let open = loaded(&app, id).await.state().unwrap();
        let s = open.stages.iter().find(|s| s.cell == bracket::procedure::StageCell::Open).unwrap().id;
        play_at(&app, id, first, MvKind::Strike, i32::from(s), t).await;
        // The other's two strikes both time out.
        tick_at(&app, t + 21).await;
        tick_at(&app, t + 42).await;
        let l = loaded(&app, id).await;
        let st = l.state().unwrap();
        assert_eq!(st.missed[usize::from(other)], 2);
        let armed = t + 42;
        assert_eq!(l.row.rejoin.map(|r| (r.0, r.1)), Some((armed + 120, other)));
        assert_eq!(l.row.paused_at, Some(armed));
        let sub_other = if other == 0 { "sub-1" } else { "sub-2" };
        let sub_first = if first == 0 { "sub-1" } else { "sub-2" };
        // The first mover's strike is next, frozen: its deadline moves with the pause.
        let (d1, slot) = deadline(&app, id, armed + 10).await;
        let (d2, _) = deadline(&app, id, armed + 40).await;
        assert_eq!(slot, Some(first));
        assert_eq!(d2 - d1, 30);
        // No timeout move while paused.
        tick_at(&app, armed + 60).await;
        assert_eq!(loaded(&app, id).await.moves.len(), l.moves.len());
        if comes_back {
            // The view says the set waits for that player.
            let (_, v) = get_state(&app, sub_first, id, "", None).await;
            assert_eq!(v["phase"], "rejoin_wait", "{v}");
            assert_eq!(v["rejoin"]["side"], "opponent");
            assert_eq!(v["paused"]["by"], "rejoin");
            // A request from the player (presence) at armed + 70.
            let mut tx = begin_write(&app.state.db).await.unwrap();
            procedure::presence(&mut tx, id, other, None, armed + 70).await.unwrap();
            tx.commit().await.unwrap();
            let l = loaded(&app, id).await;
            assert!(l.row.rejoin.is_none());
            assert_eq!((l.row.paused_at, l.row.paused_total), (None, 70));
            // The first mover's turn got the paused 70 s back.
            let (d3, _) = deadline(&app, id, armed + 70).await;
            assert_eq!(d3, t + 42 + 20 + 70);
            // A later tick still finds the player back, and only the next deadline moves.
            tick_at(&app, armed + 80).await;
            assert!(loaded(&app, id).await.row.rejoin.is_none());
            let _ = sub_other;
        } else {
            tick_at(&app, armed + 121).await;
            let (st, winner, reason): (String, Option<i64>, Option<String>) =
                sqlx::query_as("SELECT state, winner, reason FROM ladder_sets WHERE id = ?")
                    .bind(id)
                    .fetch_one(&app.state.db)
                    .await
                    .unwrap();
            let first_acc: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = ?")
                .bind(sub_first)
                .fetch_one(&app.state.db)
                .await
                .unwrap();
            assert_eq!((st.as_str(), winner), ("done", Some(first_acc)), "{reason:?}");
            let bracket: String = sqlx::query_scalar("SELECT state FROM sets WHERE event_id = ? AND set_id = 0")
                .bind(event)
                .fetch_one(&app.state.db)
                .await
                .unwrap();
            assert_eq!(bracket, "done");
        }
    }
}

/// A tick and a player's move on the same due step: one move, never two.
#[tokio::test]
async fn a_tick_racing_a_move_makes_one_move() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (_, id) = ready_set(&app).await;
    let (first, t) = at_strikes(&app, id).await;
    let before = move_count(&app, id).await;
    let late = t + 30;
    let l = loaded(&app, id).await;
    let state = app.state.clone();
    let tick = tokio::spawn(async move { ladder::queue::tick(&state, late).await.unwrap() });
    let db = app.state.db.clone();
    let (rev, game) = (l.row.rev, l.row.game);
    let mv = tokio::spawn(async move {
        let mut tx = begin_write(&db).await.unwrap();
        let r = procedure::append(&mut tx, id, rev, game, player(first, MvKind::Strike, 31), late, None).await.unwrap();
        tx.commit().await.unwrap();
        r.is_ok()
    });
    tick.await.unwrap();
    let _ = mv.await.unwrap();
    assert_eq!(move_count(&app, id).await, before + 1);
}
