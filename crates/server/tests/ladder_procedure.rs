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
    let l = loaded(app, id).await;
    let mut tx = begin_write(&app.state.db).await.unwrap();
    procedure::append(&mut tx, id, l.row.rev, l.row.game, player(slot, kind, value), now_unix(), None)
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
