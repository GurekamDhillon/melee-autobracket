//! Set recaps: the cards built when a set is rated. Synthetic data only.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig, OneSided};
use autobracket_server::recap::{self, Card};
use autobracket_server::testkit::TestApp;
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use sqlx::SqlitePool;

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() })
    })
    .await
}

async fn account(db: &SqlitePool, sub: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id",
    )
    .bind(sub)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A finished set a (account) vs b, best of 3, with the given winner side; rating history for both.
async fn done_set(db: &SqlitePool, a: i64, b: i64, wins_a: i64, wins_b: i64) -> i64 {
    let winner = if wins_a > wins_b { a } else { b };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', ?, ?, ?, 'played', 1, 1, 1) RETURNING id",
    )
    .bind(a)
    .bind(b)
    .bind(wins_a)
    .bind(wins_b)
    .bind(winner)
    .fetch_one(db)
    .await
    .unwrap();
    for (acc, before, after) in [(a, 1500.0, 1520.0), (b, 1500.0, 1480.0)] {
        sqlx::query(
            "INSERT INTO ladder_rating_history
                 (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
             VALUES (?, 1, ?, ?, 300, ?, 290, 1)",
        )
        .bind(acc)
        .bind(id)
        .bind(before)
        .bind(after)
        .execute(db)
        .await
        .unwrap();
    }
    id
}

struct G {
    no: i64,
    state: &'static str,
    winner_side: i64,
    last_frame: i64,
    damage: (f64, f64),
}

fn g(no: i64, winner_side: i64) -> G {
    G { no, state: "counted", winner_side, last_frame: 3600, damage: (40.0, 90.0) }
}

/// Side a is on port 1 (lower), side b on port 2.
async fn game(db: &SqlitePool, set: i64, g: &G) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
             damage_a, damage_b, port_a, port_b)
         VALUES (?, ?, ?, ?, 1, 31, 20, 2, ?, 1, 0, ?, 'test', 'x', ?, ?, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{}", g.no))
    .bind(g.no)
    .bind(g.state)
    .bind(g.winner_side)
    .bind(g.last_frame)
    .bind(g.damage.0)
    .bind(g.damage.1)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn winprob(db: &SqlitePool, game: i64, series: &str, moment: Option<&str>) {
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, series_json, moment_json, at)
         VALUES (?, 'done', ?, ?, 1)",
    )
    .bind(game)
    .bind(series)
    .bind(moment)
    .execute(db)
    .await
    .unwrap();
}

async fn build(app: &TestApp, set: i64) {
    let mut c = app.state.db.acquire().await.unwrap();
    recap::build_set_recaps(&mut c, set, 100).await.unwrap();
}

async fn recap_for(app: &TestApp, set: i64, viewer: i64) -> (String, i64, Vec<Card>) {
    let (share, version): (String, i64) = sqlx::query_as(
        "SELECT share_id, version FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?",
    )
    .bind(set)
    .bind(viewer)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let mut c = app.state.db.acquire().await.unwrap();
    let r = recap::load(&mut c, &share).await.unwrap().unwrap();
    assert_eq!((r.viewer, r.version), (viewer, version));
    (share, version, r.cards)
}

const SERIES: &str = r#"{"lower_port":1,"points":[[0,0.5],[60,0.2],[120,0.9]]}"#;

#[tokio::test]
async fn result_card_always_first() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    game(&app.state.db, set, &g(1, 0)).await;
    game(&app.state.db, set, &g(2, 0)).await;
    build(&app, set).await;
    for (viewer, won, score, opp, before, after) in
        [(a, true, [2, 0], b, 1500.0, 1520.0), (b, false, [0, 2], a, 1500.0, 1480.0)]
    {
        let (_, v, cards) = recap_for(&app, set, viewer).await;
        assert_eq!(v, 1);
        assert_eq!(
            cards[0],
            Card::Result { won, score, opponent: opp, rating_before: before, rating_after: after, set_series: None }
        );
        assert!(matches!(cards.last(), Some(Card::Summary { .. })));
    }
}

#[tokio::test]
async fn turning_only_when_viewer_came_back() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    let g1 = game(&app.state.db, set, &g(1, 0)).await;
    let g2 = game(&app.state.db, set, &g(2, 0)).await;
    let m = |f: i32, p: f32| format!(r#"{{"frame":{f},"p_winner":{p},"stocks_behind":1}}"#);
    winprob(&app.state.db, g1, SERIES, Some(&m(60, 0.2))).await;
    winprob(&app.state.db, g2, SERIES, Some(&m(90, 0.1))).await;
    build(&app, set).await;
    let (_, _, ca) = recap_for(&app, set, a).await;
    assert_eq!(
        ca[1],
        Card::Turning { game_no: 2, frame: 90, p_winner: 0.1, stocks_behind: 1, viewer_won_game: true }
    );
    // The loser has no comeback card: the moments belong to the other player's wins.
    let (_, _, cb) = recap_for(&app, set, b).await;
    assert!(!cb.iter().any(|c| matches!(c, Card::Turning { .. })));
}

#[tokio::test]
async fn excluded_game_is_plain_without_series() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    game(&app.state.db, set, &g(1, 0)).await;
    let ex = game(&app.state.db, set, &G { state: "excluded", ..g(2, 0) }).await;
    winprob(&app.state.db, ex, SERIES, None).await;
    game(&app.state.db, set, &G { state: "pending", ..g(3, 0) }).await;
    build(&app, set).await;
    let (_, _, cards) = recap_for(&app, set, a).await;
    let games: Vec<_> = cards
        .iter()
        .filter_map(|c| match c {
            Card::Game { game_no, state, series, .. } => Some((*game_no, state.clone(), series.is_some())),
            _ => None,
        })
        .collect();
    assert_eq!(games, [(1, "counted".into(), false), (2, "excluded".into(), false)]);
}

#[tokio::test]
async fn series_oriented_to_viewer() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 1, 1).await;
    let g1 = game(&app.state.db, set, &g(1, 0)).await;
    winprob(&app.state.db, g1, SERIES, None).await;
    build(&app, set).await;
    let series_of = |cards: &[Card]| {
        cards.iter().find_map(|c| match c {
            Card::Game { series, .. } => series.clone(),
            _ => None,
        })
    };
    // a is on the lower port: points as stored. b is the higher port: 1 - p.
    let (_, _, ca) = recap_for(&app, set, a).await;
    assert_eq!(series_of(&ca).unwrap(), [(0, 0.5), (60, 0.2), (120, 0.9)]);
    let (_, _, cb) = recap_for(&app, set, b).await;
    let sb = series_of(&cb).unwrap();
    assert_eq!(sb.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 60, 120]);
    for (got, want) in sb.iter().zip([0.5f32, 0.8, 0.1]) {
        assert!((got.1 - want).abs() < 1e-6, "{got:?} vs {want}");
    }
    // The viewer's side comes first in every pair.
    match &cb[1] {
        Card::Game { chars, stocks, damage, winner_side, .. } => {
            assert_eq!(*chars, [2, 20]);
            assert_eq!(*stocks, [Some(0), Some(1)]);
            assert_eq!(*damage, [Some(90.0), Some(40.0)]);
            assert_eq!(*winner_side, Some(1));
        }
        c => panic!("{c:?}"),
    }
}

#[tokio::test]
async fn rebuild_bumps_version_keeps_share_id() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    game(&app.state.db, set, &g(1, 0)).await;
    build(&app, set).await;
    let (s1, v1, c1) = recap_for(&app, set, a).await;
    game(&app.state.db, set, &g(2, 0)).await;
    build(&app, set).await;
    let (s2, v2, c2) = recap_for(&app, set, a).await;
    assert_eq!((s1.clone(), v1, v2), (s2, 1, 2));
    assert_eq!(s1.len(), 32);
    assert!(s1.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert_eq!(c2.len(), c1.len() + 1);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM recaps").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn names_resolve_at_render() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    game(&app.state.db, set, &g(1, 0)).await;
    build(&app, set).await;
    let json = |app: &TestApp| {
        let db = app.state.db.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT cards_json FROM recaps WHERE account_id = ?")
                .bind(a)
                .fetch_one(&db)
                .await
                .unwrap()
        }
    };
    let mut c = app.state.db.acquire().await.unwrap();
    let before = recap::names(&mut c, &[a, b]).await.unwrap();
    assert_eq!(before[&b], format!("player {b}"));
    let cards_before = json(&app).await;
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k', 'Renamed', 1, ?)")
        .bind(b)
        .execute(&app.state.db)
        .await
        .unwrap();
    let after = recap::names(&mut c, &[a, b]).await.unwrap();
    assert_eq!(after[&b], "Renamed");
    assert_eq!(json(&app).await, cards_before);
    assert!(!cards_before.contains("Renamed"));
}

fn slp(n: u32) -> SlpBuilder {
    SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-7", n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, 2, 40.0)
        .frame(4000, 2, 0, 90.0)
        .end(2, None)
}

#[tokio::test]
async fn rating_a_set_creates_two_recaps() {
    let app = app().await;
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
    // Current times, so the queue sweeper does not void the set as idle mid-test.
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
        ladder::ingest(&app.state, Some(&bc), &slp(n).build(), now_unix()).await.unwrap();
    }
    let state: String = sqlx::query_scalar("SELECT state FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(state, "done");
    let (_, v, ca) = recap_for(&app, 1, a).await;
    let (_, _, cb) = recap_for(&app, 1, b).await;
    assert_eq!(v, 1);
    assert!(matches!(ca[0], Card::Result { won: true, score: [2, 0], .. }));
    assert!(matches!(cb[0], Card::Result { won: false, score: [0, 2], .. }));
    assert!(matches!(ca.last(), Some(Card::Summary { won: true, .. })));
}

async fn plain_game_card(app: &TestApp, a: i64, b: i64, wp_state: &str, series: &str, ports: bool) -> Vec<Card> {
    let set = done_set(&app.state.db, a, b, 1, 0).await;
    let id = game(&app.state.db, set, &g(1, 0)).await;
    if !ports {
        sqlx::query("UPDATE ladder_games SET port_a = NULL, port_b = NULL WHERE id = ?")
            .bind(id)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO game_winprob (game_id, state, series_json, at) VALUES (?, ?, ?, 1)")
        .bind(id)
        .bind(wp_state)
        .bind(series)
        .execute(&app.state.db)
        .await
        .unwrap();
    build(app, set).await;
    recap_for(app, set, a).await.2
}

fn assert_plain(cards: &[Card]) {
    assert!(cards.iter().any(|c| matches!(c, Card::Game { series: None, .. })), "{cards:?}");
    assert!(matches!(&cards[0], Card::Result { set_series: None, .. }), "{cards:?}");
}

#[tokio::test]
async fn empty_series_is_plain_card() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    assert_plain(&plain_game_card(&app, a, b, "done", r#"{"lower_port":1,"points":[]}"#, true).await);
}

#[tokio::test]
async fn null_ports_give_plain_card() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    assert_plain(&plain_game_card(&app, a, b, "done", SERIES, false).await);
}

#[tokio::test]
async fn winprob_not_done_gives_plain_card() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    assert_plain(&plain_game_card(&app, a, b, "unusable", SERIES, true).await);
}

#[tokio::test]
async fn recap_failure_does_not_block_rating() {
    let app = app().await;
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
    // Current times, so the queue sweeper does not void the set as idle mid-test.
    .bind(now_unix())
    .bind(now_unix())
    .execute(&app.state.db)
    .await
    .unwrap();
    sqlx::query("DROP TABLE recaps").execute(&app.state.db).await.unwrap();
    let bc = Broadcast {
        id: "b1".into(),
        name: "TEST#001".into(),
        broadcaster: Broadcaster { name: "TEST#001".into(), uid: "uid-1".into() },
    };
    for n in 1..=2 {
        ladder::ingest(&app.state, Some(&bc), &slp(n).build(), now_unix()).await.unwrap();
    }
    let state: String = sqlx::query_scalar("SELECT state FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(state, "done");
    let hist: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_rating_history").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(hist, 2);
    let posts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(posts, 1);
    let table: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = 'recaps'").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(table, 0, "no recap rows can exist");
}

async fn swings_row(db: &SqlitePool, game: i64, swings: Option<&str>, moment: Option<&str>) {
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, series_json, moment_json, swings_json, at)
         VALUES (?, 'done', ?, ?, ?, 1)",
    )
    .bind(game)
    .bind(SERIES)
    .bind(moment)
    .bind(swings)
    .execute(db)
    .await
    .unwrap();
}

fn swing_cards(cards: &[Card]) -> Vec<(i64, bool, f32)> {
    cards
        .iter()
        .filter_map(|c| match c {
            Card::Swing { game_no, by_viewer, delta, .. } => Some((*game_no, *by_viewer, *delta)),
            _ => None,
        })
        .collect()
}

const MOMENT: &str = r#"{"frame":60,"p_winner":0.2,"stocks_behind":1}"#;

fn sw(by_port: u8, kind: &str, delta: f32) -> String {
    format!(r#"{{"from_frame":10,"to_frame":70,"by_port":{by_port},"kind":"{kind}","delta":{delta}}}"#)
}

#[tokio::test]
async fn set_recap_has_viewer_biggest_swing_after_turning() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    let g1 = game(&app.state.db, set, &g(1, 0)).await;
    let g2 = game(&app.state.db, set, &g(2, 0)).await;
    // Port 1 is a (lower), port 2 is b.
    let one = format!("[{},{}]", sw(1, "hit", 0.2), sw(2, "stock", 0.3));
    let two = format!("[{},{}]", sw(1, "stock", 0.35), sw(2, "hit", 0.1));
    swings_row(&app.state.db, g1, Some(&one), Some(MOMENT)).await;
    swings_row(&app.state.db, g2, Some(&two), None).await;
    build(&app, set).await;

    let (_, _, ca) = recap_for(&app, set, a).await;
    assert!(matches!(ca[1], Card::Turning { .. }), "{ca:?}");
    match (&ca[2], &ca[3]) {
        (
            Card::Swing { game_no: 2, by_viewer: true, kind: winprob::SwingKind::Stock, delta: d1, .. },
            Card::Swing { game_no: 1, by_viewer: false, kind: winprob::SwingKind::Stock, delta: d2, .. },
        ) => assert!((*d1 - 0.35).abs() < 1e-6 && (*d2 - 0.3).abs() < 1e-6),
        c => panic!("{c:?}"),
    }
    assert!(matches!(ca[4], Card::Game { .. }));
    assert_eq!(swing_cards(&ca).len(), 2);

    // b lost both games, so there is no Turning card; the swings come right after Result.
    let (_, _, cb) = recap_for(&app, set, b).await;
    assert!(matches!(cb[0], Card::Result { .. }));
    assert_eq!(swing_cards(&cb), [(1, true, 0.3), (2, false, 0.35)]);
    assert!(matches!(cb[1], Card::Swing { by_viewer: true, .. }), "{cb:?}");
}

#[tokio::test]
async fn opponent_swing_below_threshold_is_left_out() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 1, 0).await;
    let g1 = game(&app.state.db, set, &g(1, 0)).await;
    let swings = format!("[{},{}]", sw(1, "hit", 0.1), sw(2, "hit", 0.14));
    swings_row(&app.state.db, g1, Some(&swings), None).await;
    build(&app, set).await;
    let (_, _, ca) = recap_for(&app, set, a).await;
    assert_eq!(swing_cards(&ca), [(1, true, 0.1)]);
}

#[tokio::test]
async fn no_swings_data_no_swing_card() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 0).await;
    let g1 = game(&app.state.db, set, &g(1, 0)).await;
    let g2 = game(&app.state.db, set, &g(2, 0)).await;
    swings_row(&app.state.db, g1, None, Some(MOMENT)).await;
    swings_row(&app.state.db, g2, Some("[]"), None).await;
    build(&app, set).await;
    let (_, _, ca) = recap_for(&app, set, a).await;
    assert!(swing_cards(&ca).is_empty(), "{ca:?}");
    assert!(matches!(ca[1], Card::Turning { .. }));
}

// ---- the win% worker ----

use autobracket_server::recap::worker;
use std::sync::Arc;
use winprob::WinProb;

fn model() -> Arc<WinProb> {
    Arc::new(WinProb::from_bytes(&winprob::synthetic_model_bytes()).unwrap())
}

/// A long enough game for a series: side a (port 1) wins, 700 frames.
fn slp_long(n: u32) -> SlpBuilder {
    let mut b = SlpBuilder::new()
        .stage(31)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id("mode.direct-7", n)
        .seed(n);
    for f in -123..=700 {
        b = b.frame(f, 1, 4, (f.max(0) % 90) as f32).frame(f, 2, 4, 20.0);
    }
    b.frame(701, 1, 2, 40.0).frame(701, 2, 0, 90.0).end(2, None)
}

/// A rated best-of-3 set of two games, each ingested from `slp_long`. Returns (a, b).
async fn rated_long_set(app: &TestApp) -> (i64, i64) {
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
    // Current times, so the queue sweeper does not void the set as idle mid-test.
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
        ladder::ingest(&app.state, Some(&bc), &slp_long(n).build(), now_unix()).await.unwrap();
    }
    let state: String = sqlx::query_scalar("SELECT state FROM ladder_sets").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(state, "done");
    (a, b)
}

async fn wp_rows(app: &TestApp) -> Vec<(i64, String, Option<String>, Option<String>, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT game_id, state, reason, series_json, moment_json, swings_json FROM game_winprob ORDER BY game_id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

#[tokio::test]
async fn step_writes_series_and_rebuilds() {
    let app = app().await;
    let (a, _b) = rated_long_set(&app).await;
    let (_, v1, before) = recap_for(&app, 1, a).await;
    assert_eq!(v1, 1);
    assert!(before.iter().all(|c| !matches!(c, Card::Game { series: Some(_), .. })));

    assert_eq!(worker::step(&app.state, &model(), 5).await.unwrap(), 2);
    let rows = wp_rows(&app).await;
    assert_eq!(rows.len(), 2);
    for (_, state, reason, series, moment, swings) in &rows {
        assert_eq!(state, "done", "{reason:?}");
        assert!(series.is_some() && swings.is_some());
        let _ = moment; // may legitimately be None for a flat synthetic model
    }
    let model_id: String = sqlx::query_scalar("SELECT model_id FROM game_winprob LIMIT 1").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(model_id, model().model_id());

    let (_, v2, after) = recap_for(&app, 1, a).await;
    assert!(v2 > v1, "{v2}");
    assert!(after.iter().any(|c| matches!(c, Card::Game { series: Some(s), .. } if !s.is_empty())));
    // Nothing left waiting.
    assert_eq!(worker::step(&app.state, &model(), 6).await.unwrap(), 0);
}

#[tokio::test]
async fn missing_replay_marks_unusable_once() {
    let app = app().await;
    rated_long_set(&app).await;
    std::fs::remove_dir_all(app.state.cfg.replay_dir.join("ladder")).unwrap();
    assert_eq!(worker::step(&app.state, &model(), 5).await.unwrap(), 2);
    let rows = wp_rows(&app).await;
    assert_eq!(rows.len(), 2);
    for (_, state, reason, series, ..) in &rows {
        assert_eq!(state, "unusable");
        assert!(reason.as_deref().is_some_and(|r| !r.is_empty()));
        assert!(series.is_none());
    }
    assert_eq!(worker::step(&app.state, &model(), 6).await.unwrap(), 0);
}

#[tokio::test]
async fn null_ports_give_series_without_moment() {
    let app = app().await;
    rated_long_set(&app).await;
    sqlx::query("UPDATE ladder_games SET port_a = NULL, port_b = NULL").execute(&app.state.db).await.unwrap();
    assert_eq!(worker::step(&app.state, &model(), 5).await.unwrap(), 2);
    for (_, state, _, series, moment, _) in wp_rows(&app).await {
        assert_eq!(state, "done");
        assert!(series.is_some());
        assert!(moment.is_none());
    }
}

#[tokio::test]
async fn only_counted_games_are_processed() {
    let app = app().await;
    rated_long_set(&app).await;
    sqlx::query("UPDATE ladder_games SET state = 'excluded' WHERE game_no = 1").execute(&app.state.db).await.unwrap();
    assert_eq!(worker::step(&app.state, &model(), 5).await.unwrap(), 1);
    assert_eq!(wp_rows(&app).await.len(), 1);
}

#[tokio::test]
async fn no_model_builds_plain_recaps() {
    let app = app().await;
    let (a, _) = rated_long_set(&app).await;
    // No model: the loop ends at once and never touches a game.
    tokio::time::timeout(std::time::Duration::from_secs(5), worker::run(app.state.clone(), None))
        .await
        .expect("run returns without a model");
    assert!(wp_rows(&app).await.is_empty());
    let (_, v, cards) = recap_for(&app, 1, a).await;
    assert_eq!(v, 1);
    assert!(cards.iter().all(|c| !matches!(c, Card::Game { series: Some(_), .. })));
}
