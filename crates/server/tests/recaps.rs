//! Set recaps: the cards built when a set is rated. Synthetic data only.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, LadderConfig, OneSided};
use autobracket_server::recap::{self, Card};
use autobracket_server::testkit::{store_replays_as, Stored, TestApp};
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use sqlx::SqlitePool;

#[path = "common/copy_rule.rs"]
mod copy_rule;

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
            Card::Result { won, score, opponent: opp, rating_before: before, rating_after: after, set_series: None, set_danger: None }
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
    series_and_rebuild(Stored::Slp).await;
}

#[tokio::test]
async fn step_writes_series_and_rebuilds_from_a_slpz() {
    series_and_rebuild(Stored::Slpz).await;
}

async fn series_and_rebuild(stored: Stored) {
    let app = app().await;
    let (a, _b) = rated_long_set(&app).await;
    store_replays_as(&app.state.cfg.replay_dir, stored);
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

// ---- Task 6: share links, the recap API, the viewer page and reports ----

use autobracket_server::recap::PanelKind;
use autobracket_server::testkit::TestWeb;
use axum::http::StatusCode;
use serde_json::{json, Value};

/// A rated 2–1 set (a won) with one recap each; returns (a, b, set, a's share id).
async fn shared_set(app: &TestApp) -> (i64, i64, i64, String) {
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 1).await;
    let g1 = game(&app.state.db, set, &g(1, 1)).await;
    game(&app.state.db, set, &g(2, 0)).await;
    game(&app.state.db, set, &g(3, 0)).await;
    swings_row(&app.state.db, g1, Some(&format!("[{},{}]", sw(1, "hit", 0.2), sw(2, "stock", 0.3))), None).await;
    build(app, set).await;
    let (share, _, _) = recap_for(app, set, a).await;
    (a, b, set, share)
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new().get(format!("{}{path}", app.url)).send().await.unwrap()
}

#[test]
fn panels_group_cards_into_five() {
    use autobracket_server::recap::panels;
    let game = |n| Card::Game {
        game_no: n,
        state: "counted".into(),
        stage: 31,
        chars: [20, 2],
        stocks: [Some(1), Some(0)],
        damage: [Some(40.0), Some(90.0)],
        winner_side: Some(0),
        series: None,
    };
    let swing = |by_viewer| Card::Swing {
        game_no: 1,
        from_frame: 10,
        to_frame: 70,
        by_viewer,
        kind: winprob::SwingKind::Hit,
        delta: 0.2,
    };
    let cards = vec![
        Card::Result { won: true, score: [2, 0], opponent: 2, rating_before: 1500.0, rating_after: 1520.0, set_series: None, set_danger: None },
        Card::Turning { game_no: 1, frame: 60, p_winner: 0.2, stocks_behind: 1, viewer_won_game: true },
        swing(true),
        swing(false),
        game(1),
        game(2),
        Card::Fact { label: "Longest game".into(), value: "1:00".into() },
        Card::Summary { won: true, score: [2, 0], rating_after: 1520.0, delta: 20.0 },
    ];
    let p = panels(&cards);
    let got: Vec<(PanelKind, Vec<usize>)> = p.into_iter().map(|p| (p.kind, p.cards)).collect();
    assert_eq!(
        got,
        vec![
            (PanelKind::Result, vec![0]),
            (PanelKind::Turning, vec![1]),
            (PanelKind::Swings, vec![2, 3]),
            (PanelKind::Games, vec![4, 5]),
            (PanelKind::Summary, vec![7, 6]),
        ]
    );
    // No turning point and no swings: those panels are left out, never empty.
    let plain = [cards[0].clone(), cards[4].clone(), cards[7].clone()];
    let kinds: Vec<PanelKind> = panels(&plain).into_iter().map(|p| p.kind).collect();
    assert_eq!(kinds, vec![PanelKind::Result, PanelKind::Games, PanelKind::Summary]);
}

#[tokio::test]
async fn recap_page_has_og_tags() {
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    let res = get(&app, &format!("/r/{share}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
    // Shared by link only: not indexed, and the link never leaves as a referrer.
    assert_eq!(res.headers()["x-robots-tag"], "noindex");
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    let page = res.text().await.unwrap();
    let head = page.split("</head>").next().unwrap();
    for needle in [
        format!(r#"<meta property="og:title" content="player {a} 2–1 player {b}">"#),
        format!(r#"<meta property="og:image" content="https://melee.rs/r/{share}/0.png?size=unfurl&amp;v={}">"#, edition_of(&app, a, b, 1).await),
        r#"<meta name="twitter:card" content="summary_large_image">"#.to_owned(),
        r#"<meta property="og:image:width" content="1200">"#.to_owned(),
        r#"<meta property="og:image:height" content="630">"#.to_owned(),
        format!(r#"<meta property="og:url" content="https://melee.rs/r/{share}">"#),
    ] {
        assert!(head.contains(&needle), "head has {needle}\n{head}");
    }
    // The loser's recap has the same title: the winner comes first.
    let (b_share, _, _) = recap_for(&app, set, b).await;
    let page = get(&app, &format!("/r/{b_share}")).await.text().await.unwrap();
    assert!(page.contains(&format!(r#"content="player {a} 2–1 player {b}""#)), "{page}");
    // A name is escaped where it lands in an attribute.
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k', 'A\"<b>&', 1, ?)")
        .bind(a)
        .execute(&app.state.db)
        .await
        .unwrap();
    let page = get(&app, &format!("/r/{share}")).await.text().await.unwrap();
    assert!(page.contains("A&quot;&lt;b&gt;&amp; 2–1"), "escaped");
    assert!(!page.contains("A\"<b>&"), "no raw name");
}

/// The per-request head of a recap page (the tab title and the link-unfurl titles) is labels:
/// the players' names, the score and separators, never a sentence ("A beat B 2–1").
#[tokio::test]
async fn recap_head_titles_are_labels() {
    // The rule catches the old sentence title.
    assert_eq!(copy_rule::title_words("player 1 beat player 2 2–1", &["player 1", "player 2"]), vec!["beat"]);
    assert_eq!(copy_rule::title_words("player 2 lost to player 1 1–2", &["player 1", "player 2"]), vec!["lost", "to"]);
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    let (b_share, _, _) = recap_for(&app, set, b).await;
    let (na, nb) = (format!("player {a}"), format!("player {b}"));
    for s in [share, b_share] {
        let page = get(&app, &format!("/r/{s}")).await.text().await.unwrap();
        let titles = copy_rule::head_titles(&page);
        assert!(titles.len() >= 3, "{titles:?}");
        for t in &titles {
            let extra: Vec<String> = copy_rule::title_words(t, &[&na, &nb])
                .into_iter()
                .filter(|w| w != "Recap")
                .collect();
            assert!(extra.is_empty(), "{t:?} adds {extra:?}");
        }
    }
}

#[tokio::test]
async fn recap_api_returns_cards_and_names() {
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    let res = get(&app, &format!("/ladder/api/recaps/{share}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["viewer"], a);
    assert_eq!(v["names"][a.to_string()], format!("player {a}"));
    assert_eq!(v["names"][b.to_string()], format!("player {b}"));
    let (_, _, cards) = recap_for(&app, set, a).await;
    assert_eq!(v["cards"], serde_json::to_value(&cards).unwrap());
    let kinds: Vec<&str> = v["panels"].as_array().unwrap().iter().map(|p| p["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["result", "swings", "games", "summary"]);
    // One id per game card, in card order, for the report link.
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ? ORDER BY game_no")
        .bind(set)
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(v["game_ids"], json!(ids));
    // Names are the current ones.
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k', 'Renamed', 1, ?)")
        .bind(b)
        .execute(&app.state.db)
        .await
        .unwrap();
    let v: Value = get(&app, &format!("/ladder/api/recaps/{share}")).await.json().await.unwrap();
    assert_eq!(v["names"][b.to_string()], "Renamed");
}

#[tokio::test]
async fn unknown_share_and_bad_index_404() {
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let unknown = "0".repeat(32);
    for path in [
        format!("/r/{unknown}"),
        format!("/ladder/api/recaps/{unknown}"),
        "/r/not-hex".to_owned(),
        "/ladder/api/recaps/%27".to_owned(),
    ] {
        let res = get(&app, &path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
    // A ladder-off server has no recap routes at all.
    let off = TestApp::spawn(|_| {}).await;
    for path in [format!("/r/{share}"), format!("/ladder/api/recaps/{share}")] {
        let res = get(&off, &path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn recap_page_has_no_empty_clip_slot() {
    // No recap carries a clip yet: the viewer shows no "Clip" placeholder box at all.
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let page = get(&app, &format!("/r/{share}")).await.text().await.unwrap();
    assert!(!page.contains("rd-clip"), "no clip slot markup or style");
    assert!(!page.contains("\"Clip\""), "no clip label");
}

#[tokio::test]
async fn recap_page_csp_still_hash_pinned() {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let res = get(&app, &format!("/r/{share}")).await;
    let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    let page = res.text().await.unwrap();
    assert!(page.contains("og:title"), "the meta tags went in");
    // Browsers hash an inline block after turning CRLF into LF: a CR would break the pin.
    assert!(!page.contains('\r'), "no CR in the page");
    for (tag, directive) in [("script", "script-src"), ("style", "style-src")] {
        let open = format!("<{tag}>");
        assert_eq!(page.matches(&open).count(), 1, "one <{tag}>");
        let inner = page.split(&open).nth(1).unwrap().split(&format!("</{tag}>")).next().unwrap();
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inner.as_bytes()));
        let pins = csp.replace("script-src 'wasm-unsafe-eval' ", "script-src ");
        assert!(pins.contains(&format!("{directive} 'sha256-{hash}'")), "{tag} pinned: {csp}");
    }
    for directive in ["default-src 'none'", "img-src data: https://cdn.discordapp.com", "connect-src 'self'", "frame-ancestors 'none'"] {
        assert!(csp.contains(directive), "{directive} in {csp}");
    }
    // The one exception: the stats engine's wasm (`wasm_csp`).
    assert_eq!(csp.replace("'wasm-unsafe-eval'", "").matches("unsafe").count(), 0, "{csp}");
    // The page's script reads the recap API.
    assert!(page.contains("/ladder/api/recaps/"));
}

async fn report(app: &TestApp, who: &str, share: &str, game_id: i64) -> StatusCode {
    app.web(&TestWeb::player(who))
        .post_json(&format!("/ladder/api/recap/{share}/report"), &json!({"game_id": game_id}))
        .await
        .status()
}

async fn game_ids(app: &TestApp, set: i64) -> Vec<i64> {
    sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ? ORDER BY game_no")
        .bind(set)
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

async fn open_reports(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM game_reports WHERE resolved_at IS NULL")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn report_requires_participant() {
    let app = app().await;
    let (_, _, set, share) = shared_set(&app).await;
    let ids = game_ids(&app, set).await;
    // Signed out.
    let res = reqwest::Client::new()
        .post(format!("{}/ladder/api/recap/{share}/report", app.url))
        .json(&json!({"game_id": ids[0]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // Signed in, but not in the set.
    account(&app.state.db, "c").await;
    assert_eq!(report(&app, "c", &share, ids[0]).await, StatusCode::FORBIDDEN);
    // No CSRF header.
    let res = app
        .web(&TestWeb::player("a"))
        .request(reqwest::Method::POST, &format!("/ladder/api/recap/{share}/report"), &["x-ab-csrf"])
        .json(&json!({"game_id": ids[0]}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(open_reports(&app).await, 0);
    // A game of another set, and an unknown share.
    let (c, d) = (account(&app.state.db, "c2").await, account(&app.state.db, "d").await);
    let other = done_set(&app.state.db, c, d, 2, 0).await;
    let foreign = game(&app.state.db, other, &g(1, 0)).await;
    assert_eq!(report(&app, "a", &share, foreign).await, StatusCode::NOT_FOUND);
    assert_eq!(report(&app, "a", &"0".repeat(32), ids[0]).await, StatusCode::NOT_FOUND);
    // A pending game of the set: the recap never shows it, so it cannot be reported.
    let pending = game(&app.state.db, set, &G { state: "pending", ..g(4, 0) }).await;
    assert_eq!(report(&app, "a", &share, pending).await, StatusCode::NOT_FOUND);
    assert_eq!(open_reports(&app).await, 0);
    // Either player of the set may report, from either recap.
    assert_eq!(report(&app, "a", &share, ids[0]).await, StatusCode::NO_CONTENT);
    assert_eq!(report(&app, "b", &share, ids[0]).await, StatusCode::NO_CONTENT);
    assert_eq!(open_reports(&app).await, 2);
}

#[tokio::test]
async fn report_is_idempotent() {
    let app = app().await;
    let (a, _, set, share) = shared_set(&app).await;
    let ids = game_ids(&app, set).await;
    for _ in 0..3 {
        assert_eq!(report(&app, "a", &share, ids[1]).await, StatusCode::NO_CONTENT);
    }
    assert_eq!(open_reports(&app).await, 1);
    // Once resolved, the same player may report the same game again.
    sqlx::query("UPDATE game_reports SET resolved_at = 5").execute(&app.state.db).await.unwrap();
    assert_eq!(report(&app, "a", &share, ids[1]).await, StatusCode::NO_CONTENT);
    assert_eq!(open_reports(&app).await, 1);
    let row: (i64, i64) = sqlx::query_as("SELECT game_id, account_id FROM game_reports WHERE resolved_at IS NULL")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(row, (ids[1], a));
}

#[tokio::test]
async fn report_does_not_change_rating_or_recap() {
    let app = app().await;
    let (_, _, set, share) = shared_set(&app).await;
    let ids = game_ids(&app, set).await;
    let snapshot = |app: &TestApp| {
        let db = app.state.db.clone();
        async move {
            let hist: Vec<(i64, f64, f64)> =
                sqlx::query_as("SELECT account_id, rating_before, rating_after FROM ladder_rating_history ORDER BY id")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            let recaps: Vec<(String, i64, String, i64)> =
                sqlx::query_as("SELECT share_id, version, cards_json, updated_at FROM recaps ORDER BY id")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            let sets: Vec<(String, i64, i64, Option<i64>)> =
                sqlx::query_as("SELECT state, wins_a, wins_b, winner FROM ladder_sets ORDER BY id")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            let games: Vec<(i64, String, Option<i64>)> =
                sqlx::query_as("SELECT id, state, winner_side FROM ladder_games ORDER BY id")
                    .fetch_all(&db)
                    .await
                    .unwrap();
            format!("{hist:?}{recaps:?}{sets:?}{games:?}")
        }
    };
    let before = snapshot(&app).await;
    assert_eq!(report(&app, "a", &share, ids[2]).await, StatusCode::NO_CONTENT);
    assert_eq!(report(&app, "b", &share, ids[0]).await, StatusCode::NO_CONTENT);
    assert_eq!(snapshot(&app).await, before);
}

#[tokio::test]
async fn open_reports_listed_for_admins() {
    let app = app().await;
    let (a, _, set, share) = shared_set(&app).await;
    let ids = game_ids(&app, set).await;
    assert_eq!(report(&app, "a", &share, ids[0]).await, StatusCode::NO_CONTENT);
    let res = app.web(&TestWeb::player("a")).get("/ladder/api/admin/reports").await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let v: Value = app.web(&TestWeb::admin("org")).get("/ladder/api/admin/reports").await.json().await.unwrap();
    let rows = v["reports"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["game_id"], ids[0]);
    assert_eq!(rows[0]["account_id"], a);
    assert_eq!(rows[0]["set_id"], set);
    assert_eq!(rows[0]["game_no"], 1);
    assert_eq!(rows[0]["name"], format!("player {a}"));
}

// ---- Task 7: share images ----

use autobracket_server::recap::image::{self, ImageCtx, ImageSize};
use std::collections::HashMap;

/// A synthetic win% line: `n` points a second apart, wobbling around `base`.
fn wave(n: i32, base: f32, amp: f32, phase: f32) -> Vec<(i32, f32)> {
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let p = base + amp * (t * 9.0 + phase).sin() * (1.0 - t * 0.5) + (t - 0.5) * 0.2;
            (i * 60, p.clamp(0.02, 0.98))
        })
        .collect()
}

fn game_card(no: i64, winner_side: i64, series: Option<Vec<(i32, f32)>>) -> Card {
    Card::Game {
        game_no: no,
        state: "counted".into(),
        stage: [31, 32, 3][(no as usize - 1) % 3],
        chars: [20, 2],
        stocks: if winner_side == 0 { [Some(2), Some(0)] } else { [Some(0), Some(1)] },
        damage: [Some(84.0), Some(121.0)],
        winner_side: Some(winner_side),
        series,
    }
}

/// A synthetic set recap from the viewer's side (account 1 vs 2): won 2–1 with win% on every
/// game, or lost 1–2 with win% on two of three.
fn image_fixture(won: bool) -> (Vec<Card>, HashMap<i64, String>) {
    let names = HashMap::from([(1, "Player One".to_owned()), (2, "Player Five".to_owned())]);
    let (score, before, after) = if won { ([2, 1], 1624.0, 1642.0) } else { ([1, 2], 1624.0, 1609.0) };
    let g1 = wave(150, 0.45, 0.25, 0.0);
    let g2 = wave(180, 0.55, 0.3, 1.5);
    let g3 = wave(140, 0.4, 0.35, 3.0);
    let (w1, w2, w3) = if won { (1, 0, 0) } else { (0, 1, 1) };
    // The turning point and the viewer's swing start at game 3's low.
    let (low_f, low_p) = g3.iter().copied().fold((0, 1.0f32), |a, b| if b.1 < a.1 { b } else { a });
    let mut cards = vec![
        Card::Result {
            won,
            score,
            opponent: 2,
            rating_before: before,
            rating_after: after,
            set_series: Some(vec![0.31, 0.42, 0.12]),
            set_danger: None,
        },
        Card::Turning { game_no: 3, frame: low_f, p_winner: low_p, stocks_behind: 1, viewer_won_game: won },
        Card::Swing { game_no: 3, from_frame: low_f, to_frame: low_f + 1200, by_viewer: true, kind: winprob::SwingKind::Stock, delta: 0.31 },
        Card::Swing { game_no: 1, from_frame: 1200, to_frame: 1800, by_viewer: false, kind: winprob::SwingKind::Hit, delta: 0.22 },
        Card::Opening { game_no: 3, frame: 4500, damage: 52.4, expected: 21.0, kill: true, best: true },
        Card::Opening { game_no: 1, frame: 1340, damage: 6.0, expected: 24.7, kill: false, best: false },
        game_card(1, w1, Some(g1)),
        game_card(2, w2, Some(g2)),
        game_card(3, w3, if won { Some(g3) } else { None }),
        Card::Summary { won, score, rating_after: after, delta: after - before },
        Card::Fact { label: "Longest game".into(), value: "3:02".into() },
        Card::Fact { label: "Damage taken · win".into(), value: "121%".into() },
    ];
    if !won {
        cards.retain(|c| !matches!(c, Card::Turning { .. }));
    }
    (cards, names)
}

fn ctx<'a>(cards: &'a [Card], names: &'a HashMap<i64, String>) -> ImageCtx<'a> {
    ImageCtx { cards, viewer: 1, names, season: Some("S1") }
}

/// Width and height from a PNG's IHDR chunk.
fn png_dims(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "a PNG");
    assert_eq!(&png[12..16], b"IHDR");
    let be = |b: &[u8]| u32::from_be_bytes(b.try_into().unwrap());
    (be(&png[16..20]), be(&png[20..24]))
}

#[test]
fn story_png_is_1080x1350() {
    let (cards, names) = image_fixture(true);
    for p in recap::panels(&cards) {
        let png = image::render_png(&image::panel_svg(&ctx(&cards, &names), &p, ImageSize::Story)).unwrap();
        assert_eq!(png_dims(&png), (1080, 1350), "{:?}", p.kind);
    }
}

#[test]
fn unfurl_png_is_1200x630() {
    let (cards, names) = image_fixture(false);
    for p in recap::panels(&cards) {
        let png = image::render_png(&image::panel_svg(&ctx(&cards, &names), &p, ImageSize::Unfurl)).unwrap();
        assert_eq!(png_dims(&png), (1200, 630), "{:?}", p.kind);
    }
}

#[test]
fn svg_contains_score_and_delta() {
    let (cards, names) = image_fixture(true);
    let result = &recap::panels(&cards)[0];
    assert_eq!(result.kind, PanelKind::Result);
    for size in [ImageSize::Story, ImageSize::Unfurl] {
        let svg = image::panel_svg(&ctx(&cards, &names), result, size);
        assert!(svg.contains("2–1"), "score in {svg}");
        assert!(svg.contains("+18"), "delta in {svg}");
        assert!(svg.contains("<polyline"), "the win% line is a polyline");
        assert!(svg.contains("lunarmelee.com"), "win% carries the credit");
    }
    // A loss shows a minus sign; a recap without win% carries no credit.
    let (cards, names) = image_fixture(false);
    let svg = image::panel_svg(&ctx(&cards, &names), &recap::panels(&cards)[0], ImageSize::Story);
    assert!(svg.contains("1–2") && svg.contains("−15"), "{svg}");
    let plain = vec![
        Card::Result { won: true, score: [2, 0], opponent: 2, rating_before: 1500.0, rating_after: 1520.0, set_series: None, set_danger: None },
        game_card(1, 0, None),
        game_card(2, 0, None),
        Card::Summary { won: true, score: [2, 0], rating_after: 1520.0, delta: 20.0 },
    ];
    for p in recap::panels(&plain) {
        let svg = image::panel_svg(&ctx(&plain, &names), &p, ImageSize::Story);
        assert!(!svg.contains("lunarmelee.com"), "{:?} has no win%", p.kind);
    }
}

#[test]
fn names_are_escaped_in_svg() {
    let (cards, mut names) = image_fixture(true);
    names.insert(2, "A\"<b>&".into());
    let svg = image::panel_svg(&ctx(&cards, &names), &recap::panels(&cards)[0], ImageSize::Story);
    assert!(!svg.contains("<b>"), "{svg}");
    image::render_png(&svg).expect("still valid SVG");
}

#[test]
fn same_card_same_bytes() {
    let (cards, names) = image_fixture(true);
    for p in recap::panels(&cards) {
        for size in [ImageSize::Story, ImageSize::Unfurl] {
            let a = image::render_png(&image::panel_svg(&ctx(&cards, &names), &p, size)).unwrap();
            let b = image::render_png(&image::panel_svg(&ctx(&cards, &names), &p, size)).unwrap();
            assert!(a == b, "{:?} {size:?} deterministic", p.kind);
        }
    }
}

fn cache_files(app: &TestApp, share: &str) -> Vec<String> {
    let dir = app.dir.path().join("recap-img");
    let mut v: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.retain(|n| n.starts_with(share));
    v.sort();
    v
}

#[tokio::test]
async fn cached_file_reused_until_version_changes() {
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    let (e1, e2) = (edition_of(&app, a, b, 1).await, edition_of(&app, a, b, 2).await);
    let res = get(&app, &format!("/r/{share}/0.png?v=1")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["cache-control"], "public, max-age=300");
    assert_eq!(png_dims(&res.bytes().await.unwrap()), (1080, 1350));
    let res = get(&app, &format!("/r/{share}/0.png?size=unfurl&v=1")).await;
    assert_eq!(png_dims(&res.bytes().await.unwrap()), (1200, 630));
    assert_eq!(cache_files(&app, &share), [format!("{share}-{e1}-0-story.png"), format!("{share}-{e1}-0-unfurl.png")]);

    // The file on disk is what is served while the version stands.
    let path = app.dir.path().join("recap-img").join(format!("{share}-{e1}-0-story.png"));
    std::fs::write(&path, b"cached").unwrap();
    let body = get(&app, &format!("/r/{share}/0.png")).await.bytes().await.unwrap();
    assert_eq!(&body[..], b"cached");

    // A rebuild raises the version: a fresh image, and the old version's files are gone.
    build(&app, set).await;
    let res = get(&app, &format!("/r/{share}/0.png?v=2")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(png_dims(&res.bytes().await.unwrap()), (1080, 1350));
    assert_eq!(cache_files(&app, &share), [format!("{share}-{e2}-0-story.png")]);
}

/// [`recap::edition`] of version `v` of a recap between `a` and `b`, with their names now.
async fn edition_of(app: &TestApp, a: i64, b: i64, v: i64) -> String {
    let mut c = app.state.db.acquire().await.unwrap();
    recap::edition(v, &recap::names(&mut c, &[a, b]).await.unwrap())
}

/// Names resolve at render, so a rename (or an anonymised player) with no rebuild still gets a
/// fresh share image and a fresh unfurl link; the old name's images go.
#[tokio::test]
async fn renamed_player_gets_fresh_share_images() {
    let app = app().await;
    let (a, b, _, share) = shared_set(&app).await;
    let before = edition_of(&app, a, b, 1).await;
    assert_eq!(get(&app, &format!("/r/{share}/0.png")).await.status(), StatusCode::OK);
    assert_eq!(cache_files(&app, &share), [format!("{share}-{before}-0-story.png")]);
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k', 'Renamed', 1, ?)")
        .bind(b)
        .execute(&app.state.db)
        .await
        .unwrap();
    let after = edition_of(&app, a, b, 1).await;
    assert_ne!(after, before);
    let page = get(&app, &format!("/r/{share}")).await.text().await.unwrap();
    assert!(page.contains(&format!("0.png?size=unfurl&amp;v={after}")), "the unfurl link changes");
    assert_eq!(get(&app, &format!("/r/{share}/0.png")).await.status(), StatusCode::OK);
    assert_eq!(cache_files(&app, &share), [format!("{share}-{after}-0-story.png")]);
}

#[tokio::test]
async fn png_unknown_share_and_bad_index_404() {
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let unknown = "0".repeat(32);
    for path in [
        format!("/r/{unknown}/0.png"),
        "/r/not-hex/0.png".to_owned(),
        format!("/r/{share}/4.png"), // four panels: 0..=3
        format!("/r/{share}/99.png"),
        format!("/r/{share}/-1.png"),
        format!("/r/{share}/x.png"),
        format!("/r/{share}/0.jpg"),
        format!("/r/{share}/0"),
    ] {
        let res = get(&app, &path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let res = get(&app, &format!("/r/{share}/3.png?size=huge")).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = get(&app, &format!("/r/{share}/3.png?size=unfurl")).await;
    assert_eq!(res.status(), StatusCode::OK);
    // A ladder-off server has no image route.
    let off = TestApp::spawn(|_| {}).await;
    assert_eq!(get(&off, &format!("/r/{share}/0.png")).await.status(), StatusCode::NOT_FOUND);
}

/// Not a check: renders every panel of a won and a lost set at both sizes into
/// `$RECAP_SHOTS_DIR` and prints each render's time. `cargo test ... -- --ignored render_shots`.
#[test]
#[ignore]
fn render_shots() {
    let dir = std::path::PathBuf::from(std::env::var("RECAP_SHOTS_DIR").expect("RECAP_SHOTS_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut slowest = (0.0f64, String::new());
    for (tag, won) in [("won", true), ("lost", false)] {
        let (cards, names) = image_fixture(won);
        for (i, p) in recap::panels(&cards).iter().enumerate() {
            for size in [ImageSize::Story, ImageSize::Unfurl] {
                let t = std::time::Instant::now();
                let png = image::render_png(&image::panel_svg(&ctx(&cards, &names), p, size)).unwrap();
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                let name = format!("{tag}-{i}-{:?}-{size:?}.png", p.kind).to_lowercase();
                println!("{name}: {ms:.1} ms");
                if ms > slowest.0 {
                    slowest = (ms, name.clone());
                }
                std::fs::write(dir.join(name), png).unwrap();
            }
        }
    }
    println!("slowest: {} {:.1} ms", slowest.1, slowest.0);
}

#[tokio::test]
async fn parallel_requests_render_once() {
    use autobracket_server::recap::image_cache;
    let app = app().await;
    let (a, b, _, share) = shared_set(&app).await;
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let url = format!("{}/r/{share}/1.png?size=unfurl", app.url);
        tasks.push(tokio::spawn(async move {
            let res = reqwest::get(url).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            res.bytes().await.unwrap().to_vec()
        }));
    }
    let mut bodies = Vec::new();
    for t in tasks {
        bodies.push(t.await.unwrap());
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "one image for all");
    assert_eq!(png_dims(&bodies[0]), (1200, 630));
    let name = image_cache::file_name(&share, &edition_of(&app, a, b, 1).await, 1, ImageSize::Unfurl);
    assert_eq!(image_cache::render_count(&name), 1, "rendered once");
    assert_eq!(cache_files(&app, &share), [name]);
}

#[test]
fn huge_name_renders_quickly() {
    let (cards, mut names) = image_fixture(true);
    names.insert(2, "W".repeat(10_000));
    names.insert(1, "\u{e9}".repeat(10_000));
    let t = std::time::Instant::now();
    for p in recap::panels(&cards) {
        for size in [ImageSize::Story, ImageSize::Unfurl] {
            let svg = image::panel_svg(&ctx(&cards, &names), &p, size);
            assert!(!svg.contains(&"W".repeat(65)), "name cut before layout");
            let png = image::render_png(&svg).unwrap();
            assert_eq!(png_dims(&png), size.dims());
        }
    }
    let took = t.elapsed();
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
}

// ---- Task 17: the Openings panel and the danger line ----

/// The text of every `<text>` element in `svg`, tags inside it dropped.
fn svg_texts(svg: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in svg.split("<text").skip(1) {
        let body = &part[part.find('>').unwrap() + 1..part.find("</text>").unwrap()];
        let mut s = String::new();
        let mut in_tag = false;
        for c in body.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag => s.push(c),
                _ => {}
            }
        }
        out.push(s.replace("&amp;", "&"));
    }
    out
}

#[test]
fn openings_panel_renders_with_credit() {
    let (cards, names) = image_fixture(true);
    let panels = recap::panels(&cards);
    let p = panels.iter().find(|p| p.kind == PanelKind::Openings).expect("an Openings panel");
    for size in [ImageSize::Story, ImageSize::Unfurl] {
        let svg = image::panel_svg(&ctx(&cards, &names), p, size);
        let texts = svg_texts(&svg);
        let has = |t: &str| texts.iter().any(|x| x == t);
        assert!(svg.contains("Data from Lunar Melee (lunarmelee.com)"), "{size:?}: the credit");
        // Both damages, and what was expected of each.
        for t in ["52%", "6%", "21%", "25%"] {
            assert!(has(t), "{size:?}: {t} in {texts:?}");
        }
        // The best and the worst, each with its game and clock; the kill chip on the best only.
        for t in ["BEST", "WORST", "G3 1:15", "G1 0:22", "Kill"] {
            assert!(has(t), "{size:?}: {t} in {texts:?}");
        }
        assert_eq!(texts.iter().filter(|t| *t == "Kill").count(), 1, "{size:?}");
        // Labels and numbers only.
        for t in &texts {
            assert!(!copy_rule::sentence_like(t), "{size:?}: {t}");
        }
        assert_eq!(png_dims(&image::render_png(&svg).unwrap()), size.dims());
    }
    // The best alone (no worse opening): one card, no "Worst".
    let best_only: Vec<Card> = cards.iter().filter(|c| !matches!(c, Card::Opening { best: false, .. })).cloned().collect();
    let panels = recap::panels(&best_only);
    let p = panels.iter().find(|p| p.kind == PanelKind::Openings).unwrap();
    let texts = svg_texts(&image::panel_svg(&ctx(&best_only, &names), p, ImageSize::Story));
    assert!(texts.iter().any(|t| t == "BEST") && !texts.iter().any(|t| t == "WORST"), "{texts:?}");
}

/// The share images draw no danger (the owner's pick, Dec 5): the Result image is the win% line
/// alone, byte for byte the same with or without `set_danger`, and its credit only with win%.
#[test]
fn result_panel_never_draws_danger() {
    for won in [true, false] {
        let (cards, names) = image_fixture(won);
        let mut with = cards.clone();
        if let Card::Result { set_danger, .. } = &mut with[0] {
            *set_danger = Some(vec![0.62, 0.48, 0.81]);
        }
        for size in [ImageSize::Story, ImageSize::Unfurl] {
            let plain = image::panel_svg(&ctx(&cards, &names), &recap::panels(&cards)[0], size);
            let svg = image::panel_svg(&ctx(&with, &names), &recap::panels(&with)[0], size);
            assert_eq!(svg, plain, "{won} {size:?}: set_danger changes nothing");
            assert!(!svg_texts(&svg).iter().any(|t| t.eq_ignore_ascii_case("danger")), "{won} {size:?}");
        }
    }
    // Danger with no win% at all: no chart, no credit.
    let (cards, names) = image_fixture(true);
    let plain: Vec<Card> = cards
        .iter()
        .map(|c| match c {
            Card::Result { won, score, opponent, rating_before, rating_after, .. } => Card::Result {
                won: *won,
                score: *score,
                opponent: *opponent,
                rating_before: *rating_before,
                rating_after: *rating_after,
                set_series: None,
                set_danger: Some(vec![0.7, 0.5]),
            },
            Card::Game { game_no, winner_side: Some(w), .. } => game_card(*game_no, *w, None),
            c => c.clone(),
        })
        .collect();
    for size in [ImageSize::Story, ImageSize::Unfurl] {
        let svg = image::panel_svg(&ctx(&plain, &names), &recap::panels(&plain)[0], size);
        assert!(!svg.contains("<polyline") && !svg.contains("lunarmelee.com"), "{size:?}");
    }
}

/// The share image at `/r/{share}/{i}.png` is panel `i` of `panels()`, Openings included.
#[tokio::test]
async fn panel_index_includes_openings() {
    let app = app().await;
    let (a, b, _, share) = shared_set(&app).await;
    let mut c = app.state.db.acquire().await.unwrap();
    let mut r = recap::load(&mut c, &share).await.unwrap().unwrap();
    let at = r.cards.iter().position(|c| matches!(c, Card::Game { .. })).unwrap();
    r.cards.insert(at, Card::Opening { game_no: 2, frame: 900, damage: 48.0, expected: 20.0, kill: true, best: true });
    r.cards.insert(at + 1, Card::Opening { game_no: 3, frame: 2000, damage: 4.0, expected: 22.0, kill: false, best: false });
    sqlx::query("UPDATE recaps SET cards_json = ? WHERE share_id = ?")
        .bind(serde_json::to_string(&r.cards).unwrap())
        .bind(&share)
        .execute(&app.state.db)
        .await
        .unwrap();
    let names = recap::names(&mut c, &[a, b]).await.unwrap();
    let season = recap::set_info(&mut c, &share).await.unwrap().and_then(|i| i.season);
    drop(c);
    let panels = recap::panels(&r.cards);
    let kinds: Vec<PanelKind> = panels.iter().map(|p| p.kind).collect();
    assert_eq!(kinds, [PanelKind::Result, PanelKind::Swings, PanelKind::Openings, PanelKind::Games, PanelKind::Summary]);
    let ctx = ImageCtx { cards: &r.cards, viewer: a, names: &names, season: season.as_deref() };
    for (i, p) in panels.iter().enumerate() {
        let res = get(&app, &format!("/r/{share}/{i}.png?size=unfurl")).await;
        assert_eq!(res.status(), StatusCode::OK, "{i}");
        let want = image::render_png(&image::panel_svg(&ctx, p, ImageSize::Unfurl)).unwrap();
        assert!(res.bytes().await.unwrap() == want, "{i} is {:?}", p.kind);
    }
    let past = panels.len();
    assert_eq!(get(&app, &format!("/r/{share}/{past}.png")).await.status(), StatusCode::NOT_FOUND);
}

/// Not a check: the final renders of the Result and Openings images of a won and a lost set
/// (with `set_danger`, which they ignore) at every size into `$RECAP_SHOTS_DIR`.
/// `cargo test ... -- --ignored render_final_shots`.
#[test]
#[ignore]
fn render_final_shots() {
    let dir = std::path::PathBuf::from(std::env::var("RECAP_SHOTS_DIR").expect("RECAP_SHOTS_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    for (tag, won) in [("won", true), ("lost", false)] {
        let (mut cards, names) = image_fixture(won);
        if let Card::Result { set_danger, .. } = &mut cards[0] {
            *set_danger = Some(vec![0.62, 0.48, 0.81]);
        }
        for p in recap::panels(&cards) {
            let kind = match p.kind {
                PanelKind::Result => "result",
                PanelKind::Openings => "openings",
                _ => continue,
            };
            for size in [ImageSize::Story, ImageSize::Unfurl] {
                let png = image::render_png(&image::panel_svg(&ctx(&cards, &names), &p, size)).unwrap();
                let name = format!("final-{kind}-{tag}-{size:?}.png").to_lowercase();
                std::fs::write(dir.join(name), png).unwrap();
            }
        }
    }
}

#[tokio::test]
async fn stale_tmp_files_are_cleaned() {
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let dir = app.dir.path().join("recap-img");
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join(format!(".{share}-0000000000000000.tmp"));
    let fresh = dir.join(format!(".{share}-1111111111111111.tmp"));
    let other = dir.join(format!(".{}-0000000000000000.tmp", "f".repeat(32)));
    for p in [&old, &fresh, &other] {
        std::fs::write(p, b"x").unwrap();
    }
    let an_hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for p in [&old, &other] {
        std::fs::File::options().write(true).open(p).unwrap().set_modified(an_hour_ago).unwrap();
    }
    assert_eq!(get(&app, &format!("/r/{share}/0.png")).await.status(), StatusCode::OK);
    assert!(!old.exists(), "a stale temporary file of this share goes");
    assert!(fresh.exists(), "one that may be mid-write stays");
    assert!(other.exists(), "another share's is left to its own writes");
}

#[tokio::test]
async fn recap_api_has_game_frames() {
    let app = app().await;
    let (a, b) = (account(&app.state.db, "a").await, account(&app.state.db, "b").await);
    let set = done_set(&app.state.db, a, b, 2, 1).await;
    for (no, side, last) in [(1, 1, 15120), (2, 0, 10680), (3, 0, 19200)] {
        game(&app.state.db, set, &G { last_frame: last, ..g(no, side) }).await;
    }
    build(&app, set).await;
    let (share, _, _) = recap_for(&app, set, a).await;
    let v: Value = get(&app, &format!("/ladder/api/recaps/{share}")).await.json().await.unwrap();
    // One game length per game id, in the same order, for the Time column.
    assert_eq!(v["game_frames"], json!([15120, 10680, 19200]));
    assert_eq!(v["game_ids"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn recap_page_ships_desktop_tabs() {
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    let page = get(&app, &format!("/r/{share}")).await.text().await.unwrap();
    // The wide view: title row, tab list, main panel, side column, game table.
    for id in ["rd-head", "rd-tabs", "rd-panel", "rd-side", "rd-games"] {
        assert!(page.contains(&format!("id=\"{id}\"")), "{id} in the page");
    }
    assert!(page.contains("role=\"tablist\""), "the tabs are a tablist");
    assert!(page.contains("role=\"tabpanel\""), "the panel is its tabpanel");
    // No inline script beyond the one hashed block: no handlers, no javascript: URLs.
    assert_eq!(page.matches("<script").count(), 1, "one script block");
    let lower = page.to_ascii_lowercase();
    assert!(!lower.contains("javascript:"), "no javascript: URL");
    let handler = lower.split(|c: char| c.is_ascii_whitespace()).any(|w| {
        w.strip_prefix("on").is_some_and(|rest| {
            let name = rest.split('=').next().unwrap();
            rest.contains('=') && !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())
        })
    });
    assert!(!handler, "no inline event handler");
    // Task 6's narrow story view is still there.
    for id in ["rc-card", "rc-bars", "rc-games"] {
        assert!(page.contains(&format!("id=\"{id}\"")), "{id} still in the page");
    }
}

// ---- public recaps and the opt-out ----

async fn opt_out(app: &TestApp, account: i64) {
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = ?")
        .bind(account)
        .execute(&app.state.db)
        .await
        .unwrap();
}

#[tokio::test]
async fn public_recap_anonymous_when_both_public() {
    let app = app().await;
    let (a, _, set, _) = shared_set(&app).await;
    let page = get(&app, &format!("/ladder/sets/{set}/recap")).await;
    assert_eq!(page.status(), StatusCode::OK);
    let head = page.text().await.unwrap();
    assert!(head.contains(&format!("https://melee.rs/ladder/sets/{set}/recap/0.png?size=unfurl")), "{head}");
    let res = get(&app, &format!("/ladder/api/sets/{set}/recap")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = res.json().await.unwrap();
    // Neutral: the winner's side, no band, no share id.
    assert_eq!(v["viewer"], a);
    assert!(v["band"].is_null() && v["share_id"].is_null());
    assert_eq!(get(&app, &format!("/ladder/sets/{set}/recap/0.png?size=unfurl")).await.status(), StatusCode::OK);
    // The set page's data links it.
    let s: Value = get(&app, &format!("/ladder/api/sets/{set}")).await.json().await.unwrap();
    assert_eq!(s["recap"], format!("/ladder/sets/{set}/recap"));
}

#[tokio::test]
async fn hidden_recap_is_404_to_others() {
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    opt_out(&app, b).await;
    let (b_share, _, _) = recap_for(&app, set, b).await;
    account(&app.state.db, "c").await;
    let stranger = app.web(&TestWeb::player("c"));
    for path in [
        format!("/ladder/sets/{set}/recap"),
        format!("/ladder/api/sets/{set}/recap"),
        format!("/ladder/sets/{set}/recap/0.png"),
        format!("/r/{share}"),
        format!("/r/{b_share}"),
        format!("/r/{share}/0.png"),
        format!("/ladder/api/recaps/{share}"),
    ] {
        assert_eq!(get(&app, &path).await.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(stranger.get(&path).await.status(), StatusCode::NOT_FOUND, "{path} signed in");
    }
    // No link to it anywhere for them.
    let s: Value = get(&app, &format!("/ladder/api/sets/{set}")).await.json().await.unwrap();
    assert!(s["recap"].is_null());
    let p: Value = get(&app, &format!("/ladder/api/players/{a}")).await.json().await.unwrap();
    assert!(p["sets"][0]["recap"].is_null());
    let lb: Value = get(&app, "/ladder/api/leaderboard").await.json().await.unwrap();
    assert!(lb["recent"].as_array().unwrap().iter().all(|r| r["recap"].is_null()));
}

#[tokio::test]
async fn players_still_see_their_own_hidden_recap() {
    let app = app().await;
    let (a, b, set, share) = shared_set(&app).await;
    opt_out(&app, b).await;
    for who in ["a", "b"] {
        let me = app.web(&TestWeb::player(who));
        for path in [format!("/ladder/sets/{set}/recap"), format!("/ladder/api/sets/{set}/recap"), format!("/r/{share}")] {
            assert_eq!(me.get(&path).await.status(), StatusCode::OK, "{who} {path}");
        }
        let s: Value = me.get(&format!("/ladder/api/sets/{set}")).await.json().await.unwrap();
        assert_eq!(s["recap"], format!("/ladder/sets/{set}/recap"));
    }
    // Signed in as b, the public address shows b's own recap.
    let v: Value = app.web(&TestWeb::player("b")).get(&format!("/ladder/api/sets/{set}/recap")).await.json().await.unwrap();
    assert_eq!(v["viewer"], b);
    let _ = a;
}

#[tokio::test]
async fn share_links_still_work_for_their_owner() {
    let app = app().await;
    let (_, _, _, share) = shared_set(&app).await;
    assert_eq!(get(&app, &format!("/r/{share}")).await.status(), StatusCode::OK);
    let v: Value = get(&app, &format!("/ladder/api/recaps/{share}")).await.json().await.unwrap();
    assert_eq!(v["share_id"], share);
    assert_eq!(get(&app, &format!("/r/{share}/0.png")).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn recap_setting_toggles_and_defaults_on() {
    let app = app().await;
    let (a, _, _, _) = shared_set(&app).await;
    let me = app.web(&TestWeb::player("a"));
    let v: Value = me.get("/account/api/settings").await.json().await.unwrap();
    assert_eq!(v["recaps_public"], true);
    assert_eq!(me.post_json("/account/api/settings", &json!({"recaps_public": false})).await.status(), StatusCode::NO_CONTENT);
    let v: Value = me.get("/account/api/settings").await.json().await.unwrap();
    assert_eq!(v["recaps_public"], false);
    let on: i64 = sqlx::query_scalar("SELECT recaps_public FROM accounts WHERE id = ?").bind(a).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(on, 0);
}
