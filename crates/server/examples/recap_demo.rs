//! A local server holding two synthetic rated sets (one charted, one without win%) and their
//! recaps, after forty earlier made-up sets between eight players (so the ladder pages have
//! rows), for looking at the recap viewer and the ladder pages: `cargo run -p autobracket-server
//! --example recap_demo`, then open the printed links. Everything lives in a temporary directory
//! that goes when the process ends. Names, codes and numbers are made up.
//!
//! With `RECAP_DEMO_MODELS=1` the server also has synthetic site models (random weights and a
//! made-up habits table, served unapproved on loopback) and synthetic replays for the charted
//! set's games, so the recap's Danger, Openings and Habits tabs have numbers. Never real data.

use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::recap;
use autobracket_server::testkit::TestApp;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

async fn exec(db: &SqlitePool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(db).await.expect(sql);
}

/// Each made-up player's running rating and season record, by account id.
struct Walk {
    rating: [f64; 9],
    record: [(i64, i64); 9],
}

/// Rates `acc` in `set`: a win adds `delta`, a loss takes it away; one history row.
async fn rated(db: &SqlitePool, w: &mut Walk, set: i64, acc: usize, won: bool, delta: f64, at: i64) {
    let before = w.rating[acc];
    let after = if won { before + delta } else { before - delta };
    exec(
        db,
        &format!(
            "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                 rating_after, rd_after, at) VALUES ({acc}, 1, {set}, {before}, 80, {after}, 78, {at})"
        ),
    )
    .await;
    w.rating[acc] = after;
    if won {
        w.record[acc].0 += 1;
    } else {
        w.record[acc].1 += 1;
    }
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

/// `frames` as a replay: ports 1 and 2, the given (external) characters and stage.
fn demo_replay(frames: &[replay::FrameState], stage: u16, chars: (u8, u8)) -> Vec<u8> {
    use replay::testkit::SlpBuilder;
    use replay::PlayerKind;
    let mut b = SlpBuilder::new().stage(stage).player(1, chars.0, PlayerKind::Human).player(2, chars.1, PlayerKind::Human);
    for fs in frames {
        let mut p = fs.p;
        p[0].port = 1;
        p[1].port = 2;
        b = b.frame_state(fs.frame, 1, p[0]).frame_state(fs.frame, 2, p[1]);
    }
    b.end(2, None).build()
}

/// The synthetic site models: random danger weights, a punish model that values the demo's
/// openings, and a made-up habits table for Fox vs Marth. Never real weights or counts.
fn demo_models(dir: &std::path::Path) {
    // Hand-made (random weights give a flat line): stats_engine::testkit::demo_danger.
    let danger = stats_engine::testkit::demo_danger();
    std::fs::write(dir.join("danger.bin"), danger).unwrap();
    // A hand-made punish model too: stats_engine::testkit::demo_punish.
    let punish = stats_engine::testkit::demo_punish();
    let mut check = stats_engine::Models::default();
    check.set("punish", &punish).expect("the demo's punish model loads");
    std::fs::write(dir.join("punish.bin"), punish).unwrap();
    let cell = r#"{"tech":[310,260,240,190],"oos":[420,380,150,90,160,110,70],"ledge":[260,210,190,120,90],"getup":[150,220,260,170]}"#;
    let pop = format!(
        r#"{{"version":"demo-1","bands":[1450.0,1550.0,1650.0],"min_n":30,"cells":{{"1-18-all":{cell},"1-18-2":{cell},"1-18-3":{cell},"18-1-all":{cell}}}}}"#
    );
    std::fs::write(dir.join("habits_pop.json"), pop).unwrap();
}

#[tokio::main]
async fn main() {
    let port_arg = std::env::args().nth(1);
    let with_models = std::env::var("RECAP_DEMO_MODELS").is_ok_and(|v| v == "1");
    let models_dir = tempfile::tempdir().unwrap();
    if with_models {
        demo_models(models_dir.path());
    }
    let mdir = models_dir.path().to_path_buf();
    let app = TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: false,
            one_sided: OneSided::Accept,
            ..LadderConfig::default()
        });
        if let Some(p) = port_arg {
            cfg.bind = format!("127.0.0.1:{p}");
        }
        if with_models {
            cfg.models.dir = Some(mdir);
            cfg.models.serve_unapproved_locally = true;
        }
    })
    .await;
    let db = &app.state.db;
    // The server may have opened season 1 itself already; either way it is called S1.
    exec(db, "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1) ON CONFLICT (id) DO UPDATE SET name = 'S1'").await;
    let people = [
        (1, "one", "Player One"), (2, "five", "Player Five"), (3, "three", "Player Three"),
        (4, "four", "Player Four"), (5, "two", "Player Two"), (6, "six", "Player Six"),
        (7, "seven", "Player Seven"), (8, "eight", "Player Eight"),
    ];
    for (id, sub, tag) in people {
        exec(db, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, '{sub}', 1, 1)")).await;
        exec(db, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', '{tag}', 1, {id})")).await;
        // Linked (made-up codes), so the ladder player pages have rows.
        exec(db, &format!("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES ({id}, 'TEST-{id}', 1, 1)")).await;
    }
    // Earlier sets between made-up pairs (no games), so every leaderboard row has a trend.
    let mut walk = Walk { rating: [0.0; 9], record: [(0, 0); 9] };
    for (id, r) in walk.rating.iter_mut().enumerate() {
        *r = 1500.0 + 45.0 * (id % 5) as f64;
    }
    for i in 0..40usize {
        // Every pair in turn: b is a + 1..7 places on, so never a.
        let (a, b) = (1 + i % 8, 1 + (i + 1 + (i / 8) % 7) % 8);
        let a_won = (i * 7 + a) % 3 != 0;
        let (wa, wb) = if a_won { (2, i % 2) } else { (i % 2, 2) };
        let set = i as i64 + 1;
        let winner = if a_won { a } else { b };
        exec(
            db,
            &format!(
                "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                     winner, reason, created_at, last_activity_at, ended_at)
                 VALUES ({set}, 1, {a}, {b}, 'TEST-{a}', 'TEST-{b}', 3, 'done', {wa}, {wb}, {winner}, 'played', {set}, {set}, {set})"
            ),
        )
        .await;
        rated(db, &mut walk, set, a, a_won, 6.0 + ((i * 5) % 19) as f64, set).await;
        rated(db, &mut walk, set, b, !a_won, 6.0 + ((i * 5 + 3) % 19) as f64, set).await;
    }
    exec(
        db,
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (101, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'done', 2, 1, 1, 'played', 100, 100, 100)",
    )
    .await;
    rated(db, &mut walk, 101, 1, true, 18.0, 100).await;
    rated(db, &mut walk, 101, 2, false, 17.0, 100).await;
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
        // With the models: the game's synthetic replay, where the frames route finds it.
        let sha = if with_models {
            let file = demo_replay(&stats_engine::testkit::demo_game(secs, no as u32), stage as u16, (ca as u8, cb as u8));
            let sha = hex::encode(Sha256::digest(&file));
            let dir = app.state.cfg.replay_dir.join("ladder").join("101");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{sha}.slp")), file).unwrap();
            sha
        } else {
            "x".to_owned()
        };
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 damage_a, damage_b, port_a, port_b)
             VALUES (101, ?, ?, 'counted', 1, ?, ?, ?, ?, ?, ?, ?, 'test', ?, ?, ?, 1, 2) RETURNING id",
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
        .bind(&sha)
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
         VALUES (102, 1, 1, 3, 'TEST#001', 'TEST#003', 3, 'done', 0, 2, 3, 'played', 101, 101, 101)",
    )
    .await;
    rated(db, &mut walk, 102, 1, false, 13.0, 101).await;
    rated(db, &mut walk, 102, 3, true, 13.0, 101).await;
    // A third set, Player Four over Player Eight 2-0, whose loser opted out of public recaps:
    // the hidden case (its set page has no recap link; only the two players reach the recap).
    exec(
        db,
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (103, 1, 4, 8, 'TEST-4', 'TEST-8', 3, 'done', 2, 0, 4, 'played', 101, 101, 101)",
    )
    .await;
    rated(db, &mut walk, 103, 4, true, 12.0, 101).await;
    rated(db, &mut walk, 103, 8, false, 12.0, 101).await;
    for (no, stage, last, (da, db_)) in [(1, 31, 9000, (88.0, 140.0)), (2, 8, 7200, (60.0, 150.0))] {
        exec(
            db,
            &format!(
                "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                     char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                     damage_a, damage_b, port_a, port_b)
                 VALUES (103, 'h{no}', {no}, 'counted', 3, {stage}, 2, 20, 0, 2, 0, {last}, 'test', 'z', {da}, {db_}, 1, 2)"
            ),
        )
        .await;
    }
    exec(db, "UPDATE accounts SET recaps_public = 0 WHERE id = 8").await;
    // The charted set is the latest, so the home page's latest-set card leads to it.
    exec(db, "UPDATE ladder_sets SET ended_at = 102 WHERE id = 101").await;
    // Rated just now, so the ratings' deviation has not grown with time.
    let now = autobracket_server::db::now_unix();
    for (id, _, _) in people {
        let (wins, losses) = walk.record[id as usize];
        exec(
            db,
            &format!(
                "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                 VALUES ({id}, 1, {}, 60.0, 0.06, {}, {wins}, {losses}, {now})",
                walk.rating[id as usize],
                wins + losses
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
                 VALUES (102, 'm{no}', {no}, 'counted', 2, {stage}, 2, 20, 1, {sa}, {sb}, {last}, 'test', 'y', {da}, {db_}, 1, 2)"
            ),
        )
        .await;
    }
    let mut conn = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut conn, 101, 1).await.unwrap();
    recap::build_set_recaps(&mut conn, 102, 1).await.unwrap();
    recap::build_set_recaps(&mut conn, 103, 1).await.unwrap();
    drop(conn);
    let shares: Vec<(i64, i64, String)> =
        sqlx::query_as("SELECT subject_id, account_id, share_id FROM recaps ORDER BY subject_id, account_id")
            .fetch_all(db)
            .await
            .unwrap();
    for (set, acc, share) in shares {
        println!("set {set} account {acc}: {}/r/{share}", app.url);
    }
    println!("public recap: {}/ladder/sets/101/recap", app.url);
    println!("hidden recap (404 unless signed in as its players): {}/ladder/sets/103/recap", app.url);
    println!("home: {}/", app.url);
    std::future::pending::<()>().await;
}
