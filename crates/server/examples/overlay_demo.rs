//! A local server for looking at the stream overlays: Player One (account 1) against Player Two
//! (account 2), one finished set with recaps, one set in progress at 0–1, and Player One's
//! overlay key. Lines on stdin move it on: `swing` lands game 2 (Player One wins it with a big
//! swing), `finish` lands game 3, ends the set 2–1, rates it and builds its recaps. `cargo run -p autobracket-server --example
//! overlay_demo [port]`, then open the printed links. Everything lives in a temporary directory
//! that goes when the process ends. Names and numbers are made up.

use autobracket_server::db::now_unix;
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
            pts.push(format!("[{},{:.3}]", (s * 60.0) as i32, p0 + (p1 - p0) * t));
            s += 0.5;
        }
    }
    let (s, p) = keys[keys.len() - 1];
    pts.push(format!("[{},{p}]", (s * 60.0) as i32));
    format!(r#"{{"lower_port":1,"points":[{}]}}"#, pts.join(","))
}

/// Game `no` of `set` (account 1 on port 1), won by side `win` (0: account 1), with its win%
/// analysis finished now.
#[allow(clippy::too_many_arguments)]
async fn game(
    db: &SqlitePool,
    set: i64,
    no: i64,
    stage: i64,
    win: i64,
    stocks: (i64, i64),
    secs: f32,
    keys: &[(f32, f32)],
    moment: Option<&str>,
    swings: &str,
) {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
             damage_a, damage_b, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, ?, 2, 9, ?, ?, ?, ?, 'test', 'x', 88, 121, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("s{set}g{no}"))
    .bind(no)
    .bind(stage)
    .bind(win)
    .bind(stocks.0)
    .bind(stocks.1)
    .bind((secs * 60.0) as i64)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, series_json, moment_json, swings_json, at)
         VALUES (?, 'done', ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(series(keys))
    .bind(moment)
    .bind(swings)
    .bind(now_unix())
    .execute(db)
    .await
    .unwrap();
}

async fn rate(db: &SqlitePool, set: i64, acc: i64, before: f64, after: f64) {
    exec(
        db,
        &format!(
            "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                 rating_after, rd_after, at) VALUES ({acc}, 1, {set}, {before}, 80, {after}, 78, {set})"
        ),
    )
    .await;
}

async fn ratings(db: &SqlitePool, one: f64, two: f64) {
    let now = now_unix();
    for (id, r) in [(1, one), (2, two)] {
        exec(
            db,
            &format!(
                "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                 VALUES ({id}, 1, {r}, 60, 0.06, 9, 5, 4, {now})
                 ON CONFLICT (account_id, season_id) DO UPDATE SET rating = excluded.rating"
            ),
        )
        .await;
    }
}

#[tokio::main]
async fn main() {
    let port_arg = std::env::args().nth(1);
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() });
        if let Some(p) = port_arg {
            cfg.bind = format!("127.0.0.1:{p}");
        }
    })
    .await;
    let db = &app.state.db;
    exec(db, "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1) ON CONFLICT (id) DO UPDATE SET name = 'S1'").await;
    for (id, tag) in [(1, "Player One"), (2, "Player Two")] {
        exec(db, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, 's{id}', 1, 1)")).await;
        exec(db, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', '{tag}', 1, {id})")).await;
        exec(db, &format!("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES ({id}, 'TEST#00{id}', 1, 1)")).await;
    }
    // Set 1: finished earlier, Player One 2–0, with recaps (old news for the recap overlay).
    exec(
        db,
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'done', 2, 0, 1, 'played', 1, 1, 1)",
    )
    .await;
    game(db, 1, 1, 31, 0, (2, 0), 200.0, &[(0.0, 0.5), (100.0, 0.7), (200.0, 0.97)], None, "[]").await;
    game(db, 1, 2, 32, 0, (1, 0), 220.0, &[(0.0, 0.5), (120.0, 0.6), (220.0, 0.95)], None, "[]").await;
    rate(db, 1, 1, 1880.0, 1896.0).await;
    rate(db, 1, 2, 1902.0, 1886.0).await;
    let mut c = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut c, 1, 1).await.unwrap();
    drop(c);
    // Set 2: in progress; Player Two took game 1 with a 26% swing (old news for the pop-up).
    // Active just now, so the ladder's tick does not void it as abandoned.
    let now = now_unix();
    exec(
        db,
        &format!(
            "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                 winner, reason, created_at, last_activity_at, ended_at)
             VALUES (2, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'active', 0, 1, NULL, NULL, {now}, {now}, NULL)"
        ),
    )
    .await;
    game(
        db, 2, 1, 8, 1, (0, 1), 240.0,
        &[(0.0, 0.5), (90.0, 0.62), (130.0, 0.36), (240.0, 0.03)],
        None,
        r#"[{"from_frame":5400,"to_frame":7800,"by_port":2,"kind":"stock","delta":0.26}]"#,
    )
    .await;
    ratings(db, 1896.0, 1886.0).await;
    // Player One's overlay key, as their ladder page would make it.
    let key = {
        use rand::RngCore;
        let mut b = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut b);
        hex::encode(b)
    };
    exec(db, &format!("INSERT INTO overlay_keys (account_id, key, created_at) VALUES (1, '{key}', 1)")).await;
    println!("overlay key of account 1: {key}");
    println!("overlays for account 1: {0}/overlay/{key}/scorebug {0}/overlay/{key}/swing {0}/overlay/{key}/recap", app.url);
    // The recap page itself, for comparing (a local demo: the links are printed like recap_demo's).
    let shares: Vec<(i64, String)> = sqlx::query_as("SELECT account_id, share_id FROM recaps ORDER BY account_id")
        .fetch_all(db)
        .await
        .unwrap();
    for (acc, share) in shares {
        println!("recap of set 1, account {acc}: {}/r/{share}", app.url);
    }
    println!("ready");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    while let Some(line) = rx.recv().await {
        match line.trim() {
            "swing" => {
                // Game 2: Player One comes back from 40% with a stock worth 31%.
                game(
                    db, 2, 2, 31, 0, (1, 0), 260.0,
                    &[(0.0, 0.5), (80.0, 0.4), (120.0, 0.4), (150.0, 0.71), (260.0, 0.97)],
                    None,
                    r#"[{"from_frame":7200,"to_frame":9000,"by_port":1,"kind":"stock","delta":0.31}]"#,
                )
                .await;
                exec(db, &format!("UPDATE ladder_sets SET wins_a = 1, last_activity_at = {} WHERE id = 2", now_unix())).await;
                println!("swing landed");
            }
            "finish" => {
                // Game 3: Player One falls to 6% and turns it around; the set ends 2–1.
                game(
                    db, 2, 3, 3, 0, (1, 0), 320.0,
                    &[(0.0, 0.5), (60.0, 0.38), (161.0, 0.06), (182.0, 0.35), (230.0, 0.62), (320.0, 0.99)],
                    Some(r#"{"frame":9660,"p_winner":0.06,"stocks_behind":2}"#),
                    r#"[{"from_frame":9660,"to_frame":10920,"by_port":1,"kind":"stock","delta":0.29},{"from_frame":3600,"to_frame":6000,"by_port":2,"kind":"hit","delta":0.18}]"#,
                )
                .await;
                exec(db, "UPDATE ladder_sets SET state = 'done', wins_a = 2, winner = 1, reason = 'played', ended_at = 3 WHERE id = 2").await;
                rate(db, 2, 1, 1896.0, 1912.0).await;
                rate(db, 2, 2, 1886.0, 1874.0).await;
                ratings(db, 1912.0, 1874.0).await;
                let mut c = db.acquire().await.unwrap();
                recap::build_set_recaps(&mut c, 2, 3).await.unwrap();
                drop(c);
                println!("set finished");
            }
            _ => {}
        }
    }
    std::future::pending::<()>().await;
}
