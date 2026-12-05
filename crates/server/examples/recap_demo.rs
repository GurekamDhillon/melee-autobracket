//! A local server holding two synthetic rated sets (one charted, one without win%) and their
//! recaps, for looking at the recap viewer: `cargo run -p autobracket-server --example
//! recap_demo`, then open the printed links. Everything lives in a temporary directory that goes
//! when the process ends. Names, codes and numbers are made up.

use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::recap;
use autobracket_server::testkit::TestApp;
use sqlx::SqlitePool;

async fn exec(db: &SqlitePool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(db).await.expect(sql);
}

/// A made-up P(port 1 wins) line: `keys` are (second, p) pairs, joined straight, every half
/// second.
fn series(keys: &[(f32, f32)]) -> String {
    let mut pts = Vec::new();
    for w in keys.windows(2) {
        let ((s0, p0), (s1, p1)) = (w[0], w[1]);
        let mut s = s0;
        while s < s1 {
            let t = (s - s0) / (s1 - s0);
            let wobble = ((s * 0.21).sin() * 0.02) * (1.0 - (p0 - 0.5).abs());
            pts.push(format!("[{},{:.3}]", (s * 60.0) as i32, (p0 + (p1 - p0) * t + wobble).clamp(0.01, 0.99)));
            s += 0.5;
        }
    }
    let (s, p) = keys[keys.len() - 1];
    pts.push(format!("[{},{p}]", (s * 60.0) as i32));
    format!(r#"{{"lower_port":1,"points":[{}]}}"#, pts.join(","))
}

#[tokio::main]
async fn main() {
    let port_arg = std::env::args().nth(1);
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: false,
            one_sided: OneSided::Accept,
            ..LadderConfig::default()
        });
        if let Some(p) = port_arg {
            cfg.bind = format!("127.0.0.1:{p}");
        }
    })
    .await;
    let db = &app.state.db;
    exec(db, "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1)").await;
    for (id, sub, tag) in [(1, "one", "Player One"), (2, "five", "Player Five"), (3, "three", "Player Three")] {
        exec(db, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, '{sub}', 1, 1)")).await;
        exec(db, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', '{tag}', 1, {id})")).await;
    }
    // Linked and rated, so the leaderboard and the ladder player pages have rows (made-up codes).
    for (id, rating, wins, losses) in [(1, 1642.0, 7, 3), (2, 1874.0, 6, 4), (3, 1912.0, 8, 2)] {
        exec(db, &format!("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES ({id}, 'TEST-{id}', 1, 1)")).await;
        exec(
            db,
            &format!(
                "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                 VALUES ({id}, 1, {rating}, 60.0, 0.06, {}, {wins}, {losses}, 1)",
                wins + losses
            ),
        )
        .await;
    }
    exec(
        db,
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'done', 2, 1, 1, 'played', 1, 1, 1)",
    )
    .await;
    for (acc, before, after) in [(1, 1624.0, 1642.0), (2, 1700.0, 1683.0)] {
        exec(
            db,
            &format!(
                "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                     rating_after, rd_after, at) VALUES ({acc}, 1, 1, {before}, 80, {after}, 78, 1)"
            ),
        )
        .await;
    }
    // (game, stage, chars, winner side, stocks, damage, seconds, series keys, moment, swings)
    type Game = (i64, i64, (i64, i64), i64, (i64, i64), (f64, f64), f32, Vec<(f32, f32)>, Option<&'static str>, &'static str);
    let games: [Game; 3] = [
        (1, 31, (2, 9), 1, (0, 2), (148.0, 61.0), 252.0,
            vec![(0.0, 0.5), (40.0, 0.56), (75.0, 0.31), (120.0, 0.42), (180.0, 0.22), (252.0, 0.02)], None,
            r#"[{"from_frame":2400,"to_frame":4500,"by_port":2,"kind":"hit","delta":0.24}]"#),
        (2, 8, (2, 9), 0, (3, 0), (37.0, 122.0), 178.0,
            vec![(0.0, 0.5), (50.0, 0.64), (90.0, 0.58), (140.0, 0.86), (178.0, 0.98)], None, "[]"),
        (3, 3, (2, 9), 0, (1, 0), (156.0, 133.0), 320.0,
            vec![(0.0, 0.5), (60.0, 0.38), (120.0, 0.2), (161.0, 0.04), (182.0, 0.35), (230.0, 0.62), (290.0, 0.8), (320.0, 0.99)],
            Some(r#"{"frame":9660,"p_winner":0.04,"stocks_behind":2}"#),
            r#"[{"from_frame":9660,"to_frame":10920,"by_port":1,"kind":"stock","delta":0.31}]"#),
    ];
    for (no, stage, (ca, cb), win, (sa, sb), (da, db_), secs, keys, moment, swings) in games {
        let last = (secs * 60.0) as i64;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 damage_a, damage_b, port_a, port_b)
             VALUES (1, ?, ?, 'counted', 1, ?, ?, ?, ?, ?, ?, ?, 'test', 'x', ?, ?, 1, 2) RETURNING id",
        )
        .bind(format!("k{no}"))
        .bind(no)
        .bind(stage)
        .bind(ca)
        .bind(cb)
        .bind(win)
        .bind(sa)
        .bind(sb)
        .bind(last)
        .bind(da)
        .bind(db_)
        .fetch_one(db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO game_winprob (game_id, state, series_json, moment_json, swings_json, at)
             VALUES (?, 'done', ?, ?, ?, 1)",
        )
        .bind(id)
        .bind(series(&keys))
        .bind(moment)
        .bind(swings)
        .execute(db)
        .await
        .unwrap();
    }
    // A second set with no win% at all (no charts): Player Three beats Player One 2–0.
    exec(
        db,
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (2, 1, 1, 3, 'TEST#001', 'TEST#003', 3, 'done', 0, 2, 3, 'played', 2, 2, 2)",
    )
    .await;
    for (acc, before, after) in [(1, 1642.0, 1629.0), (3, 1590.0, 1603.0)] {
        exec(
            db,
            &format!(
                "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                     rating_after, rd_after, at) VALUES ({acc}, 1, 2, {before}, 78, {after}, 77, 2)"
            ),
        )
        .await;
    }
    for (no, stage, last, (sa, sb), (da, db_)) in [(1, 32, 13500, (0, 1), (122.0, 87.0)), (2, 2, 11040, (0, 2), (131.0, 64.0))] {
        exec(
            db,
            &format!(
                "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                     char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                     damage_a, damage_b, port_a, port_b)
                 VALUES (2, 'm{no}', {no}, 'counted', 2, {stage}, 2, 20, 1, {sa}, {sb}, {last}, 'test', 'y', {da}, {db_}, 1, 2)"
            ),
        )
        .await;
    }
    let mut conn = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut conn, 1, 1).await.unwrap();
    recap::build_set_recaps(&mut conn, 2, 1).await.unwrap();
    drop(conn);
    let shares: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT subject_id, account_id, share_id FROM recaps ORDER BY subject_id, account_id")
            .fetch_all(db)
            .await
            .unwrap();
    for (set, acc, share) in shares {
        println!("set {set} account {acc}: {}/r/{share}", app.url);
    }
    std::future::pending::<()>().await;
}
