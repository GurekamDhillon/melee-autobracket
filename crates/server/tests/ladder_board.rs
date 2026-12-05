//! The leaderboard's database work is fixed: the same number of statements for three players as
//! for forty. Its own test binary, so the statement counter (a global tracing subscriber) sees
//! nothing else. Synthetic data only.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use autobracket_server::ladder::{board, LadderConfig};
use sqlx::SqlitePool;
use tracing_subscriber::layer::SubscriberExt;

/// Counts sqlx's statement events (target `sqlx::query`, one per statement run).
struct Statements(Arc<AtomicUsize>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Statements {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target().starts_with("sqlx::query") {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn exec(db: &SqlitePool, sql: String) {
    sqlx::query(sqlx::AssertSqlSafe(sql)).execute(db).await.unwrap();
}

/// Accounts `from..=to`, each rated in season 1 after one set (against account 1, or 2 for 1).
async fn rated_players(db: &SqlitePool, from: i64, to: i64) {
    for id in from..=to {
        let opp = if id == 1 { 2 } else { 1 };
        exec(db, format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, 's{id}', 1, 1)")).await;
        exec(db, format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', 'Player {id}', 1, {id})")).await;
        exec(
            db,
            format!(
                "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                     winner, reason, created_at, last_activity_at, ended_at)
                 VALUES ({id}, 1, {id}, {opp}, 'TEST-{id}', 'TEST-{opp}', 3, 'done', 2, 0, {id}, 'played', 1, 1, 1)"
            ),
        )
        .await;
        exec(
            db,
            format!(
                "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                     rating_after, rd_after, at) VALUES ({id}, 1, {id}, 1500, 300, {}, 290, 1)",
                1500 + id
            ),
        )
        .await;
        exec(
            db,
            format!(
                "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                 VALUES ({id}, 1, {}, 290, 0.06, 1, 1, 0, 1)",
                1500 + id
            ),
        )
        .await;
    }
}

#[test]
fn board_statements_do_not_grow_with_players() {
    let count = Arc::new(AtomicUsize::new(0));
    tracing::subscriber::set_global_default(tracing_subscriber::registry().with(Statements(count.clone())))
        .unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let db = autobracket_server::db::open(&dir.path().join("board.sqlite")).await.unwrap();
        exec(&db, "INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1)".into()).await;
        let cfg = LadderConfig::default();
        let mut runs = Vec::new();
        for (from, to) in [(1, 3), (4, 40)] {
            rated_players(&db, from, to).await;
            let mut conn = db.acquire().await.unwrap();
            let before = count.load(Ordering::SeqCst);
            let page = board::page(&mut conn, &cfg, 1, 100, Some(1)).await.unwrap();
            let rank = board::rank(&mut conn, &cfg, 1, 100, 1).await.unwrap();
            runs.push(count.load(Ordering::SeqCst) - before);
            assert_eq!(page.total, to as usize);
            assert_eq!(page.rows.len(), to as usize);
            assert!(page.rows.iter().all(|r| r.trend.len() == 2 && r.last10 == [1, 0]), "{page:?}");
            // Account `to` has the highest rating, so it leads; account 1 is last.
            assert_eq!(page.rows[0].account_id, to);
            assert_eq!(rank, Some(to as usize));
        }
        assert!(runs[0] > 0, "statements are counted");
        assert_eq!(runs[0], runs[1], "three players and forty run the same statements");
    });
    // In the same test: a second one would run beside it and add to the count.
    page_caps_at_its_size_and_keeps_the_viewer(&rt);
    rank_matches_the_board(&rt);
}

/// More players than a page: the top [`board::PAGE`], plus the viewer's own row below them.
fn page_caps_at_its_size_and_keeps_the_viewer(rt: &tokio::runtime::Runtime) {
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let db = autobracket_server::db::open(&dir.path().join("cap.sqlite")).await.unwrap();
        exec(&db, "INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1)".into()).await;
        let n = board::PAGE as i64 + 5;
        rated_players(&db, 1, n).await;
        let mut conn = db.acquire().await.unwrap();
        let cfg = LadderConfig::default();
        let anon = board::page(&mut conn, &cfg, 1, 100, None).await.unwrap();
        assert_eq!((anon.total, anon.rows.len()), (n as usize, board::PAGE));
        // Account 1 ranks last; signed in, its row comes after the page.
        let me = board::page(&mut conn, &cfg, 1, 100, Some(1)).await.unwrap();
        assert_eq!(me.rows.len(), board::PAGE + 1);
        let last = me.rows.last().unwrap();
        assert_eq!((last.account_id, last.rank), (1, n as usize));
    });
}

/// `board::rank` (counted in SQL) agrees with the board's own order for every player: an
/// established player ahead of a provisional one, idle periods widening the deviation (one up
/// to the cap), a rating dated after `now`, and exact ties broken by account id.
fn rank_matches_the_board(rt: &tokio::runtime::Runtime) {
    rt.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let db = autobracket_server::db::open(&dir.path().join("rank.sqlite")).await.unwrap();
        exec(&db, "INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1)".into()).await;
        let cfg = LadderConfig::default();
        let now = 400 * 86_400;
        // (id, rating, rd, vol, sets, rated_at)
        let rows: &[(i64, f64, f64, f64, i64, i64)] = &[
            (1, 1700.0, 80.0, 0.06, 20, now),
            (2, 1700.0, 80.0, 0.06, 20, now),
            (3, 1650.0, 60.0, 0.06, 20, now - 30 * 86_400),
            (4, 1900.0, 90.0, 0.5, 20, 1), // idle long enough to reach max_rd
            (5, 2100.0, 200.0, 0.06, 1, now),
            (6, 1500.0, 50.0, 0.06, 20, now + 86_400),
            (7, 1700.0, 80.0, 0.06, 20, now),
            (8, 1400.0, 300.0, 0.06, 0, now - 5 * 86_400),
            (9, 1640.0, 61.0, 0.06, 20, now - 7 * 86_400),
        ];
        for (id, r, rd, vol, sets, at) in rows {
            exec(
                &db,
                format!(
                    "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                     VALUES ({id}, 1, {r}, {rd}, {vol}, {sets}, {sets}, 0, {at})"
                ),
            )
            .await;
        }
        let mut conn = db.acquire().await.unwrap();
        let page = board::page(&mut conn, &cfg, 1, now, None).await.unwrap();
        assert_eq!(page.rows.len(), rows.len());
        for row in &page.rows {
            let rank = board::rank(&mut conn, &cfg, 1, now, row.account_id).await.unwrap();
            assert_eq!(rank, Some(row.rank), "account {}: {page:?}", row.account_id);
        }
        let ties: Vec<i64> = page.rows.iter().filter(|r| r.rating == 1700.0).map(|r| r.account_id).collect();
        assert_eq!(ties, [1, 2, 7], "exact ties by account id");
        assert_eq!(board::rank(&mut conn, &cfg, 1, now, 99).await.unwrap(), None);
    });
}
