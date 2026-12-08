//! Move stats: the worker's per-game rows, the season sums and the players' moves route.
//! Synthetic replays only.

use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::moves::{self, MIN_HITS};
use autobracket_server::testkit::{TestApp, TestWeb};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::SqlitePool;

/// External character ids (the games' `char_a`/`char_b`) and the replays' internal ones.
const FALCON_EXT: i64 = 0;
const FOX_EXT: i64 = 2;
const FALCON: u8 = 2;
const FOX: u8 = 1;
const WAIT: u16 = 0x0E;
const KNEE: u16 = 66;
const SHINE: u16 = 360;

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() })
    })
    .await
}

/// A linked ladder account.
async fn account(db: &SqlitePool, sub: &str) -> i64 {
    let id: i64 =
        sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id")
            .bind(sub)
            .fetch_one(db)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO ladder_links (account_id, code, slippi_uid, linked_at, verified_at) VALUES (?, ?, ?, 1, 1)",
    )
    .bind(id)
    .bind(format!("TEST#{id:03}"))
    .bind(format!("uid-{id}"))
    .execute(db)
    .await
    .unwrap();
    id
}

async fn season(db: &SqlitePool) -> i64 {
    sqlx::query_scalar("INSERT INTO ladder_seasons (name, started_at) VALUES ('Season 1', 1) RETURNING id")
        .fetch_one(db)
        .await
        .unwrap()
}

async fn done_set(db: &SqlitePool, season: i64, a: i64, b: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (?, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', 1, 0, ?, 'played', 1, 1, 1) RETURNING id",
    )
    .bind(season)
    .bind(a)
    .bind(b)
    .bind(a)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game of `set` with side a on `port_a` (side b on the other of 1 and 2) and the
/// characters given; the replay `slp`, if any, stored where the ladder keeps it.
async fn game(app: &TestApp, set: i64, no: i64, chars: (i64, i64), port_a: i64, slp: Option<&[u8]>) -> i64 {
    let sha = format!("{no:064x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, ?, ?, 0, 1, 0, 3600, 'test', ?, ?, ?) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{set}-{no}"))
    .bind(no)
    .bind(chars.0)
    .bind(chars.1)
    .bind(&sha)
    .bind(port_a)
    .bind(3 - port_a)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    if let Some(bytes) = slp {
        let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{sha}.slp")), bytes).unwrap();
    }
    id
}

fn pf(ch: u8, action: u16, percent: f32) -> PlayerFrame {
    PlayerFrame { char_id: ch, action, stocks: 4, percent, facing: 1.0, ..PlayerFrame::default() }
}

/// Port 1 Falcon lands `knees` knees on port 2 Fox (each one 10%), then Fox whiffs `shines`
/// shines.
fn replay(knees: usize, shines: usize) -> Vec<u8> {
    let mut steps: Vec<(PlayerFrame, PlayerFrame)> = Vec::new();
    let mut pct = 0.0;
    let mut push = |a: u16, o: u16, pct: f32, n: usize| {
        for _ in 0..n {
            steps.push((pf(FALCON, a, 0.0), pf(FOX, o, pct)));
        }
    };
    push(WAIT, WAIT, pct, 5);
    for _ in 0..knees {
        push(KNEE, WAIT, pct, 3);
        pct += 10.0;
        push(KNEE, WAIT, pct, 3);
        push(WAIT, WAIT, pct, 20);
    }
    for _ in 0..shines {
        push(WAIT, SHINE, pct, 4);
        push(WAIT, WAIT, pct, 20);
    }
    let mut b = SlpBuilder::new().player(1, FALCON, PlayerKind::Human).player(2, FOX, PlayerKind::Human);
    for (t, (a, o)) in steps.iter().enumerate() {
        let f = t as i32;
        b = b.pre_frame(f, 1).frame_state(f, 1, *a).pre_frame(f, 2).frame_state(f, 2, *o);
    }
    b.end(7, None).build()
}

type MoveRow = (i64, String, String, i64, i64, i64, String);

async fn rows(db: &SqlitePool, game: i64) -> Vec<MoveRow> {
    sqlx::query_as(
        "SELECT side, character, move, hits, whiffs, kills, events_json FROM game_moves WHERE game_id = ?
         ORDER BY side, move",
    )
    .bind(game)
    .fetch_all(db)
    .await
    .unwrap()
}

async fn settled(db: &SqlitePool, game: i64) -> Option<String> {
    sqlx::query_scalar("SELECT state FROM game_moves_state WHERE game_id = ?")
        .bind(game)
        .fetch_optional(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn worker_stores_each_side_and_move_once() {
    worker_stores(false).await;
}

#[tokio::test]
async fn worker_stores_each_side_and_move_once_from_a_slpz() {
    worker_stores(true).await;
}

async fn worker_stores(compressed: bool) {
    let app = app().await;
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let g = game(&app, set, 1, (FALCON_EXT, FOX_EXT), 1, Some(&replay(2, 3))).await;
    if compressed {
        let b = autobracket_server::replay_store::compress_batch(&app.state.cfg.replay_dir, None, 100).unwrap();
        assert_eq!((b.compressed, b.failed.len()), (1, 0));
    }

    assert_eq!(moves::tick(&app.state, 10).await.unwrap(), 1);
    assert_eq!(settled(db, g).await.as_deref(), Some("done"));
    let r = rows(db, g).await;
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!((r[0].0, r[0].1.as_str(), r[0].2.as_str(), r[0].3, r[0].4, r[0].5), (0, "falcon", "knee", 2, 0, 0));
    assert_eq!((r[1].0, r[1].1.as_str(), r[1].2.as_str(), r[1].3, r[1].4, r[1].5), (1, "fox", "shine", 0, 3, 0));
    // [frame, hit, kill, value, angle]: the first knee started on frame 5 at 0%, the second at 10%.
    let events: Value = serde_json::from_str(&r[0].6).unwrap();
    assert_eq!(events, serde_json::json!([[5, 1, 0, 0.0, null], [31, 1, 0, 10.0, null]]));

    // Settled once: nothing waits, and a second tick changes nothing.
    assert_eq!(moves::tick(&app.state, 11).await.unwrap(), 0);
    assert_eq!(rows(db, g).await.len(), 2);
}

#[tokio::test]
async fn sides_follow_the_ports() {
    // Side a played port 2 (Fox), side b port 1 (Falcon).
    let app = app().await;
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let g = game(&app, set, 1, (FOX_EXT, FALCON_EXT), 2, Some(&replay(1, 1))).await;
    moves::tick(&app.state, 10).await.unwrap();
    let r = rows(db, g).await;
    let got: Vec<(i64, &str, &str)> = r.iter().map(|r| (r.0, r.1.as_str(), r.2.as_str())).collect();
    assert_eq!(got, [(0, "fox", "shine"), (1, "falcon", "knee")]);
}

#[tokio::test]
async fn unreadable_replays_are_unusable() {
    let app = app().await;
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let missing = game(&app, set, 1, (FALCON_EXT, FOX_EXT), 1, None).await;
    let garbage = game(&app, set, 2, (FALCON_EXT, FOX_EXT), 1, Some(b"not a replay")).await;
    assert_eq!(moves::tick(&app.state, 10).await.unwrap(), 2);
    for g in [missing, garbage] {
        assert_eq!(settled(db, g).await.as_deref(), Some("unusable"));
        assert!(rows(db, g).await.is_empty());
    }
    assert_eq!(moves::tick(&app.state, 11).await.unwrap(), 0);
}

#[tokio::test]
async fn a_few_games_per_tick() {
    let app = app().await;
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    let set = done_set(db, s, a, b).await;
    let slp = replay(1, 0);
    let n = moves::BATCH + 2;
    for no in 1..=n {
        game(&app, set, no, (FALCON_EXT, FOX_EXT), 1, Some(&slp)).await;
    }
    assert_eq!(moves::tick(&app.state, 10).await.unwrap(), moves::BATCH as usize);
    assert_eq!(moves::tick(&app.state, 11).await.unwrap(), 2);
    assert_eq!(moves::tick(&app.state, 12).await.unwrap(), 0);
}

/// Season 1: a (Falcon) lands enough knees for the badge over two games against b (Fox, three
/// whiffed shines a game); c plays Falcon too, with fewer knees.
async fn season_fixture(app: &TestApp) -> (i64, i64, i64, i64) {
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b, c) = (account(db, "a").await, account(db, "b").await, account(db, "c").await);
    let set = done_set(db, s, a, b).await;
    let per_game = (MIN_HITS as usize).div_ceil(2);
    game(app, set, 1, (FALCON_EXT, FOX_EXT), 1, Some(&replay(per_game, 3))).await;
    game(app, set, 2, (FALCON_EXT, FOX_EXT), 1, Some(&replay(per_game, 3))).await;
    let set2 = done_set(db, s, c, b).await;
    game(app, set2, 1, (FALCON_EXT, FOX_EXT), 1, Some(&replay(2, 0))).await;
    while moves::tick(&app.state, 10).await.unwrap() > 0 {}
    (s, a, b, c)
}

#[tokio::test]
async fn season_sums_per_account_character_and_move() {
    let app = app().await;
    let (s, a, b, c) = season_fixture(&app).await;
    let mut conn = app.state.db.acquire().await.unwrap();

    let mine = moves::for_account(&mut conn, a, s).await.unwrap();
    assert_eq!(mine.len(), 1);
    let k = &mine[0];
    let hits = 2 * (MIN_HITS as usize).div_ceil(2);
    assert_eq!((k.account, k.season, k.character.as_str(), k.mv.as_str()), (a, s, "falcon", "knee"));
    assert_eq!((k.hits as usize, k.whiffs, k.kills), (hits, 0, 0));
    assert!(k.holds);
    // Each game's knees at 0%, 10%, ... in game order.
    let one: Vec<f32> = (0..hits / 2).map(|i| i as f32 * 10.0).collect();
    assert_eq!(k.vals, [one.clone(), one].concat());
    assert_eq!(k.best, (hits / 2 - 1) as f32 * 10.0);
    assert!(k.kill_idx.is_empty());
    // Falcon's players are a and c, and only a holds it: 50%, tier I, and the season's #1.
    assert_eq!(k.share, 50.0);
    assert_eq!(k.tier, 1);
    assert!(k.shine);

    let theirs = moves::for_account(&mut conn, b, s).await.unwrap();
    assert_eq!(theirs.len(), 1);
    let sh = &theirs[0];
    assert_eq!((sh.character.as_str(), sh.mv.as_str(), sh.hits, sh.whiffs), ("fox", "shine", 0, 6));
    // Whiffs across games run on: six in a row.
    assert_eq!(sh.whiff_streak, 6);
    assert_eq!(sh.whiff_vals.len(), 6);
    assert!(!sh.holds && !sh.shine);
    assert_eq!((sh.share, sh.tier, sh.best, sh.angle), (0.0, 5, 0.0, 0.0));

    let cs = moves::for_account(&mut conn, c, s).await.unwrap();
    assert_eq!((cs[0].mv.as_str(), cs[0].hits, cs[0].holds, cs[0].shine), ("knee", 2, false, false));

    // Another season has nothing.
    assert!(moves::for_account(&mut conn, a, s + 1).await.unwrap().is_empty());
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new().get(format!("{}{path}", app.url)).send().await.unwrap()
}

#[tokio::test]
async fn moves_route() {
    let app = app().await;
    let (s, a, _b, _c) = season_fixture(&app).await;
    let res = get(&app, &format!("/ladder/api/players/{a}/moves?season={s}")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "public, max-age=60");
    let v: Value = res.json().await.unwrap();
    let m = &v["moves"][0];
    assert_eq!(m["move"], "knee");
    assert_eq!(m["character"], "falcon");
    assert_eq!(m["holds"], true);
    assert_eq!(m["tier"], 1);
    for key in [
        "account",
        "season",
        "hits",
        "whiffs",
        "kills",
        "vals",
        "kill_idx",
        "whiff_vals",
        "whiff_streak",
        "angle",
        "best",
        "share",
        "shine",
    ] {
        assert!(!m[key].is_null(), "{key} in {m}");
    }
    // The current season is the default (season 1 is open).
    let v: Value = get(&app, &format!("/ladder/api/players/{a}/moves")).await.json().await.unwrap();
    assert_eq!(v["moves"][0]["move"], "knee");
    // No such ladder player.
    assert_eq!(get(&app, "/ladder/api/players/9999/moves").await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn moves_route_follows_the_recap_opt_out() {
    let app = app().await;
    let (s, a, _b, _c) = season_fixture(&app).await;
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = ?").bind(a).execute(&app.state.db).await.unwrap();
    let path = format!("/ladder/api/players/{a}/moves?season={s}");
    assert_eq!(get(&app, &path).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(app.web(&TestWeb::player("c")).get(&path).await.status(), StatusCode::NOT_FOUND);
    let own = app.web(&TestWeb::player("a")).get(&path).await;
    assert_eq!(own.status(), StatusCode::OK);
    assert_eq!(own.headers()["cache-control"], "no-store");
    let v: Value = own.json().await.unwrap();
    assert_eq!(v["moves"][0]["move"], "knee");
}

#[tokio::test]
async fn moves_route_is_off_without_the_ladder() {
    let app = TestApp::spawn_identity(|_| {}).await;
    assert_eq!(get(&app, "/ladder/api/players/1/moves").await.status(), StatusCode::NOT_FOUND);
}
