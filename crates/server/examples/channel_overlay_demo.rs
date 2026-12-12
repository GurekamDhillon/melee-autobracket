//! A local server for looking at the channel overlays (`/overlay/channel/{key}/...`): Player One
//! against Player Two in ladder set 2 (1–0, game 2 on the relay), on air automatically, with a
//! made-up live win% that moves and a swing of 15% or more every 12 s. The live stats are
//! synthetic: a layer in this example answers `/v1/live/0/2/stats` (the server itself reads
//! real frames, which this demo has none of). A line `finish` on stdin ends the set 2–0, builds
//! its recaps and takes it off the relay, so the recap overlay shows. `cargo run -p
//! autobracket-server --example channel_overlay_demo [port]`, then open the printed links.
//! Everything lives in a temporary directory that goes when the process ends. Names and numbers
//! are made up.

use std::time::Instant;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::recap;
use autobracket_server::testkit::TestApp;
use axum::response::IntoResponse;
use serde_json::json;
use sqlx::SqlitePool;

const KEY: &str = "democ0ffee00democ0ffee00democ0ffee00";

async fn exec(db: &SqlitePool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned())).execute(db).await.expect(sql);
}

/// The made-up live stats `secs` into the game: port 1's win% drifting with a few big swings.
fn stats(secs: f64) -> serde_json::Value {
    let win = (0.5 + 0.3 * (secs / 7.0).sin() + 0.12 * (secs / 2.3).sin()).clamp(0.03, 0.97);
    let r3 = |p: f64| (p * 1000.0).round() / 1000.0;
    // One swing every 12 s, alternating sides, from the first one 6 s in.
    let n = if secs < 6.0 { 0 } else { ((secs - 6.0) / 12.0) as i64 + 1 };
    let swings: Vec<_> = (0..n)
        .map(|i| {
            let by = i % 2;
            let from = (360 + i * 720) as i64;
            json!({"id": format!("0-2-2-{from}-{}", by + 1), "by": by, "kind": if i % 3 == 2 { "hit" } else { "stock" },
                   "delta": r3(0.16 + 0.05 * (i % 3) as f64), "from_frame": from, "to_frame": from + 240,
                   "from": 0.41, "to": r3(0.57 + 0.05 * (i % 3) as f64)})
        })
        .collect();
    let frame = (secs * 60.0) as i64;
    json!({
        "event_id": 0, "set_id": 2, "game_no": 2, "frame": frame, "ended": false, "replay": false,
        "ladder": true, "stage": 31,
        "players": [
            {"port": 1, "char": 2, "costume": 0, "stocks": 3, "percent": 42.0},
            {"port": 2, "char": 9, "costume": 0, "stocks": 2, "percent": 87.0},
        ],
        "win_now": r3(win), "win": {"model": "demo", "points": [[frame, r3(win)]]},
        "swings": swings, "danger": null, "punish": null, "from_frame": 0,
    })
}

#[tokio::main]
async fn main() {
    let port_arg = std::env::args().nth(1);
    let dir = tempfile::tempdir().unwrap();
    let key_file = dir.path().join("channel-key");
    std::fs::write(&key_file, KEY).unwrap();
    let start = Instant::now();
    let app = TestApp::spawn_identity_wrapped(
        |cfg| {
            cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() });
            cfg.stream.channel_overlay_key_file = Some(key_file.clone());
            if let Some(p) = port_arg {
                cfg.bind = format!("127.0.0.1:{p}");
            }
        },
        move |router, _, _| {
            router.layer(axum::middleware::from_fn(move |req: axum::extract::Request, next: axum::middleware::Next| async move {
                if req.uri().path() == "/v1/live/0/2/stats" {
                    return axum::Json(stats(start.elapsed().as_secs_f64())).into_response();
                }
                next.run(req).await
            }))
        },
    )
    .await;
    let db = &app.state.db;
    exec(db, "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'S1', 1) ON CONFLICT (id) DO UPDATE SET name = 'S1'").await;
    let now = now_unix();
    for (id, tag, r) in [(1, "Player One", 1912.0), (2, "Player Two", 1874.0)] {
        exec(db, &format!("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES ({id}, 's{id}', 1, 1)")).await;
        exec(db, &format!("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k{id}', '{tag}', 1, {id})")).await;
        exec(db, &format!("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES ({id}, 'TEST#00{id}', 1, 1)")).await;
        exec(
            db,
            &format!(
                "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
                 VALUES ({id}, 1, {r}, 60, 0.06, 9, 5, 4, {now})"
            ),
        )
        .await;
    }
    exec(
        db,
        &format!(
            "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                 winner, reason, created_at, last_activity_at, ended_at)
             VALUES (2, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'active', 1, 0, NULL, NULL, {now}, {now}, NULL)"
        ),
    )
    .await;
    let game = |no: i64| {
        format!(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 damage_a, damage_b, port_a, port_b)
             VALUES (2, 'g{no}', {no}, 'counted', 1, 31, 2, 9, 0, 2, 0, 12000, 'test', 'x', 88, 121, 1, 2)"
        )
    };
    exec(db, &game(1)).await;
    app.state.live.set(0, 2).connect(2, now);

    for kind in ["evalbar", "scorebug", "swing", "recap"] {
        println!("{kind}: {}/overlay/channel/{KEY}/{kind}", app.url);
    }
    println!("onair: {}/overlay/channel/{KEY}/onair.json", app.url);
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
        if line.trim() == "finish" {
            exec(db, &game(2)).await;
            exec(db, "UPDATE ladder_sets SET state = 'done', wins_a = 2, winner = 1, reason = 'played', ended_at = 3 WHERE id = 2").await;
            for (acc, before, after) in [(1, 1896.0, 1912.0), (2, 1886.0, 1874.0)] {
                exec(
                    db,
                    &format!(
                        "INSERT INTO ladder_rating_history (account_id, season_id, set_id, rating_before, rd_before,
                             rating_after, rd_after, at) VALUES ({acc}, 1, 2, {before}, 80, {after}, 78, 3)"
                    ),
                )
                .await;
            }
            let mut c = db.acquire().await.unwrap();
            recap::build_set_recaps(&mut c, 2, 3).await.unwrap();
            drop(c);
            app.state.live.forget(0, 2);
            println!("set finished");
        }
    }
    let _keep = dir;
    std::future::pending::<()>().await;
}
