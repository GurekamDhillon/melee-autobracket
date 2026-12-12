//! The organiser page's Live sets (`/admin/api/ladder/live` and its actions), the presence rules
//! of an active ladder set (a player gone forfeits, both gone voids), disputed sets not blocking
//! the queue, pairing the only two waiters, and the channel director's title and `game_live`.
//! Synthetic data only.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, queue::Gone, LadderConfig};
use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::Method;
use serde_json::{json, Value};
use sqlx::SqlitePool;

const KEY: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

fn ladder_cfg() -> LadderConfig {
    LadderConfig { members_only: false, abandoned_set_secs: 60, left_set_secs: 60, ..LadderConfig::default() }
}

/// An app with the ladder on and the channel key in a file (the dir keeps the file).
async fn app_with(edit: impl FnOnce(&mut LadderConfig)) -> (TestApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("channel-key");
    std::fs::write(&path, format!("{KEY}\n")).unwrap();
    let mut l = ladder_cfg();
    edit(&mut l);
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(l);
        cfg.stream.channel_overlay_key_file = Some(path);
    })
    .await;
    (app, dir)
}

async fn app() -> (TestApp, tempfile::TempDir) {
    app_with(|_| {}).await
}

/// The same without the presence rules (the background tick runs on the real clock).
async fn quiet_app() -> (TestApp, tempfile::TempDir) {
    app_with(|l| {
        l.left_set_secs = 0;
        l.abandoned_set_secs = 0;
    })
    .await
}

fn admin() -> TestWeb {
    TestWeb::admin("sub-admin")
}

async fn send(app: &TestApp, who: &TestWeb, method: Method, path: &str, body: Option<&Value>) -> (u16, Value) {
    let mut req = app.web(who).request(method, path, &[]);
    if let Some(b) = body {
        req = req.json(b);
    }
    let res = req.send().await.unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

async fn live(app: &TestApp) -> Value {
    let (status, v) = send(app, &admin(), Method::GET, "/admin/api/ladder/live", None).await;
    assert_eq!(status, 200, "{v}");
    v
}

async fn post(app: &TestApp, path: &str) -> u16 {
    send(app, &admin(), Method::POST, path, Some(&json!({}))).await.0
}

/// A linked ladder player (`sub`, named `tag`, code `code`) rated `rating` in season 1.
async fn player(db: &SqlitePool, sub: &str, tag: &str, code: &str, rating: f64) -> i64 {
    sqlx::query("INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)")
        .execute(db)
        .await
        .unwrap();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO accounts (sub, connect_code, created_at, last_seen_at) VALUES (?, ?, 1, 1) RETURNING id",
    )
    .bind(sub)
    .bind(code)
    .fetch_one(db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
        .bind(format!("k-{sub}"))
        .bind(tag)
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES (?, ?, 1, 1)")
        .bind(id)
        .bind(code)
        .execute(db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
         VALUES (?, 1, ?, 60, 0.06, 5, 3, 2, ?)",
    )
    .bind(id)
    .bind(rating)
    .bind(now_unix())
    .execute(db)
    .await
    .unwrap();
    id
}

/// A ladder set a vs b in state `st`, created at `created` (its last activity too).
async fn set(db: &SqlitePool, a: i64, b: i64, st: &str, created: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             created_at, last_activity_at, ready_by)
         VALUES (1, ?, ?, (SELECT code FROM ladder_links WHERE account_id = ?),
                 (SELECT code FROM ladder_links WHERE account_id = ?), 3, ?, 0, 0, ?, ?,
                 CASE WHEN ? = 'pending' THEN ? END) RETURNING id",
    )
    .bind(a)
    .bind(b)
    .bind(a)
    .bind(b)
    .bind(st)
    .bind(created)
    .bind(created)
    .bind(st)
    .bind(created + 3600)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A game of `set` (a on port `port_a`, b on the other of 1 and 2) in `state`, won by side
/// `winner`, numbered `no`.
async fn game(db: &SqlitePool, set: i64, no: i64, state: &str, winner: i64, port_a: i64) {
    sqlx::query(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b,
             uploaded_a, end_kind)
         VALUES (?, ?, ?, ?, 1, 31, 20, 2, ?, 1, 0, 3600, 'test', 'x', ?, ?, 1, 'game')",
    )
    .bind(set)
    .bind(format!("k{no}"))
    .bind(no)
    .bind(state)
    .bind(winner)
    .bind(port_a)
    .bind(3 - port_a)
    .execute(db)
    .await
    .unwrap();
}

async fn set_row(db: &SqlitePool, id: i64) -> (String, Option<i64>, Option<String>) {
    sqlx::query_as("SELECT state, winner, reason FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap()
}

// ---- the Live sets list -----------------------------------------------------------------------

/// Every ladder set not over is listed, newest first, with its players, games, idle time, relay
/// and channel state; finished and bracket sets are not. Only an organiser with a recent second
/// factor may read it or act; nothing else changes.
#[tokio::test]
async fn live_list_contents_and_auth() {
    let (app, _d) = quiet_app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let c = player(db, "c", "Third", "THRD#3", 1500.0).await;
    let old = set(db, a, b, "active", now - 100).await;
    game(db, old, 1, "counted", 0, 1).await;
    sqlx::query("UPDATE ladder_sets SET wins_a = 1, alive_a = ? WHERE id = ?").bind(now - 30).bind(old).execute(db).await.unwrap();
    let disputed = set(db, b, c, "disputed", now - 50).await;
    game(db, disputed, 1, "disputed", 1, 2).await;
    let pending = set(db, a, c, "pending", now - 10).await;
    let done = set(db, a, c, "done", now - 5).await;
    let bracket = set(db, b, c, "active", now - 1).await;
    sqlx::query("UPDATE ladder_sets SET event_id = 9, bracket_set = 1 WHERE id = ?").bind(bracket).execute(db).await.unwrap();
    app.state.live.set(0, old).connect(2, now);

    let v = live(&app).await;
    let ids: Vec<i64> = v["sets"].as_array().unwrap().iter().map(|s| s["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, vec![pending, disputed, old], "{v}");
    assert!(!ids.contains(&done) && !ids.contains(&bracket));
    assert_eq!(v["channel"]["configured"], true);
    let s = &v["sets"][2];
    assert_eq!(s["state"], "active");
    assert_eq!((s["a"]["name"].as_str(), s["a"]["code"].as_str()), (Some("Peace"), Some("PEAC#1")));
    assert_eq!(s["b"]["name"], "PeaceAlt");
    assert_eq!(s["wins"], json!([1, 0]));
    assert_eq!(s["best_of"], 3);
    assert_eq!(s["game_no"], 2, "the relay's game");
    assert_eq!(s["games"][0], json!({"game_no": 1, "state": "counted", "end": "game", "winner": "a",
        "uploaded_a": true, "uploaded_b": false, "held": false}));
    assert_eq!(s["held"], false);
    assert!(s["idle_secs"].as_i64().unwrap() <= 5, "the relay just connected: {s}");
    let seen = s["seen_secs"].as_array().unwrap();
    assert!((29..=40).contains(&seen[0].as_i64().unwrap()), "{s}");
    assert!(seen[1].is_null());
    assert_eq!(s["live"]["game_no"], 2);
    assert_eq!(s["live"]["ended"], false);
    assert_eq!(s["live"]["source"], "host");
    assert_eq!(s["live"]["href"], format!("/live/0/{old}"));
    assert_eq!((s["on_air"].clone(), s["pinned"].clone()), (json!(true), json!(false)), "the automatic choice");
    assert_eq!(s["page"], format!("/ladder/sets/{old}"));
    let d = &v["sets"][1];
    assert_eq!((d["state"].clone(), d["held"].clone(), d["live"].clone()), (json!("disputed"), json!(true), Value::Null));
    assert!(d["idle_secs"].as_i64().unwrap() >= 49);
    assert_eq!(v["sets"][0]["state"], "pending");
    assert_eq!(v["sets"][0]["game_no"], 1);

    // Auth: signed out 401; a player, an organiser without (or with a stale) second factor 403.
    let routes = [
        (Method::GET, "/admin/api/ladder/live".to_owned()),
        (Method::POST, format!("/admin/api/ladder/sets/{old}/onair")),
        (Method::POST, "/admin/api/channel/onair/auto".to_owned()),
    ];
    for (method, path) in &routes {
        let anon = reqwest::Client::new().request(method.clone(), format!("{}{path}", app.url)).json(&json!({})).send().await.unwrap();
        assert_eq!(anon.status(), 401, "{path} signed out");
        let no_mfa = TestWeb { amr: vec!["user".into()], ..TestWeb::admin("sub-nomfa") };
        let stale = TestWeb { auth_time_ago: 50_000, ..TestWeb::admin("sub-stale") };
        for who in [TestWeb::player("a"), no_mfa, stale] {
            let (status, _) = send(&app, &who, method.clone(), path, Some(&json!({}))).await;
            assert_eq!(status, 403, "{path} as {}", who.sub);
        }
    }
    assert_eq!(app.state.channel.air().pin, None, "a refused pin changes nothing");
}

/// Void and Award (the resolve route) from the list; Put on stream pins a set on the relay (404
/// for one that is not), Release goes back to automatic; each is audited.
#[tokio::test]
async fn live_actions_void_award_pin_release() {
    let (app, _d) = quiet_app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let c = player(db, "c", "Third", "THRD#3", 1500.0).await;
    let s1 = set(db, a, b, "active", now - 100).await;
    let s2 = set(db, c, b, "active", now - 10).await;
    let s3 = set(db, a, c, "disputed", now - 10).await;
    app.state.live.set(0, s1).connect(1, now);
    app.state.live.set(0, s2).connect(1, now);

    // The newest is on air by itself; pin the older one.
    let v = live(&app).await;
    let on_air = |v: &Value, id: i64| v["sets"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| (s["on_air"].clone(), s["pinned"].clone())).unwrap();
    assert_eq!(on_air(&v, s2), (json!(true), json!(false)));
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{s1}/onair")).await, 204);
    let v = live(&app).await;
    assert_eq!(on_air(&v, s1), (json!(true), json!(true)));
    assert_eq!(on_air(&v, s2), (json!(false), json!(false)));
    assert_eq!(v["channel"]["pinned"], true);
    assert_eq!(v["channel"]["on_air"], json!({"event": 0, "set": s1}));
    // The channel's own feed agrees.
    let onair: Value = reqwest::get(format!("{}/overlay/channel/{KEY}/onair.json", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!((onair["mode"].as_str(), onair["set"]["set"].as_i64()), (Some("pinned"), Some(s1)));
    // A set not on the relay cannot be pinned.
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{s3}/onair")).await, 404);
    assert_eq!(post(&app, "/admin/api/ladder/sets/99999/onair").await, 404);
    // Release: automatic again.
    assert_eq!(post(&app, "/admin/api/channel/onair/auto").await, 204);
    let v = live(&app).await;
    assert_eq!(on_air(&v, s2), (json!(true), json!(false)));
    assert_eq!(v["channel"]["pinned"], false);

    // Void, Award to A, Award to B (the disputed one).
    let resolve = |id: i64, outcome: &'static str| {
        let app = &app;
        async move { send(app, &admin(), Method::POST, &format!("/admin/api/ladder/sets/{id}/resolve"), Some(&json!({"outcome": outcome}))).await.0 }
    };
    assert_eq!(resolve(s1, "void").await, 204);
    assert_eq!(resolve(s2, "a").await, 204);
    assert_eq!(resolve(s3, "b").await, 204);
    assert_eq!(set_row(db, s1).await.0, "void");
    assert_eq!(set_row(db, s2).await.1, Some(c));
    assert_eq!(set_row(db, s3).await.1, Some(c));
    assert!(live(&app).await["sets"].as_array().unwrap().is_empty());
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(actions, ["channel.onair.pin", "channel.onair.auto", "ladder.set.resolve", "ladder.set.resolve", "ladder.set.resolve"]);
}

// ---- presence in a set ------------------------------------------------------------------------

/// Both sides on our game client.
const CLIENTS: [bool; 2] = [false, false];

#[test]
fn gone_rules() {
    let cfg = ladder_cfg();
    let t = 1_000_000;
    // Fresh set: nobody gone.
    assert_eq!(ladder::queue::gone(&cfg, t + 59, t, t, [0, 0], CLIENTS), Gone::Nobody);
    // Neither seen nor a game for the window: both gone.
    assert_eq!(ladder::queue::gone(&cfg, t + 60, t, t, [0, 0], CLIENTS), Gone::Both);
    // A recent game keeps it.
    assert_eq!(ladder::queue::gone(&cfg, t + 60, t, t + 30, [0, 0], CLIENTS), Gone::Nobody);
    // a never seen, b seen recently: a gone.
    assert_eq!(ladder::queue::gone(&cfg, t + 60, t, t, [0, t + 50], CLIENTS), Gone::One(0));
    // b seen long ago, a recently: b gone.
    assert_eq!(ladder::queue::gone(&cfg, t + 200, t, t, [t + 190, t + 100], CLIENTS), Gone::One(1));
    // Off.
    let off = LadderConfig { abandoned_set_secs: 0, left_set_secs: 0, ..ladder_cfg() };
    assert_eq!(ladder::queue::gone(&off, t + 10_000, t, t, [0, t + 9_990], CLIENTS), Gone::Nobody);
    // A website (stock Slippi) side may be unseeable: never "one gone"; both gone still voids.
    assert_eq!(ladder::queue::gone(&cfg, t + 60, t, t, [0, t + 50], [true, false]), Gone::Nobody);
    assert_eq!(ladder::queue::gone(&cfg, t + 60, t, t, [0, 0], [true, false]), Gone::Both);
    // A game in counts as both seen.
    assert_eq!(ladder::queue::gone(&cfg, t + 100, t, t + 50, [0, t + 90], CLIENTS), Gone::Nobody);
    // The owner's default: 5 minutes.
    assert_eq!(LadderConfig::default().left_set_secs, 300);
    assert_eq!(LadderConfig::default().abandoned_set_secs, 600);
}

/// Both players unseen for `abandoned_set_secs`: the tick voids the set, no rating change, no
/// strike.
#[tokio::test]
async fn an_abandoned_set_voids_itself() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "active", now).await;
    ladder::queue::tick(&app.state, now + 59).await.unwrap();
    assert_eq!(set_row(db, s).await.0, "active");
    ladder::queue::tick(&app.state, now + 61).await.unwrap();
    assert_eq!(set_row(db, s).await, ("void".to_owned(), None, Some("abandoned: both players gone".to_owned())));
    let history: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_rating_history").fetch_one(db).await.unwrap();
    let strikes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_cooldowns").fetch_one(db).await.unwrap();
    assert_eq!((history, strikes), (0, 0));
}

/// One side's client vanishes (no polls, no push, no upload) while the other's queue page keeps
/// its heartbeat: after `left_set_secs` the vanished side forfeits ("forfeit: left the set").
/// With no game yet, the no-show rule decides instead: void, the vanished player cooled down.
#[tokio::test]
async fn a_vanished_player_forfeits_the_set() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "active", now).await;
    // One game in (a set with none is the no-show rule's).
    game(db, s, 1, "counted", 1, 1).await;
    sqlx::query("UPDATE ladder_sets SET wins_b = 1 WHERE id = ?").bind(s).execute(db).await.unwrap();
    // b's queue page heartbeat is presence in the set.
    let r = app.web(&TestWeb::player("b")).post_json("/ladder/api/presence", &json!({})).await;
    assert_eq!(r.status(), 200);
    let (alive_a, alive_b): (i64, i64) = sqlx::query_as("SELECT alive_a, alive_b FROM ladder_sets WHERE id = ?").bind(s).fetch_one(db).await.unwrap();
    assert_eq!(alive_a, 0);
    assert!(alive_b >= now && alive_b <= now_unix(), "the heartbeat's time: {alive_b}");
    // b stays (seen again at now + 50); a was never seen.
    sqlx::query("UPDATE ladder_sets SET alive_b = ? WHERE id = ?").bind(now + 50).bind(s).execute(db).await.unwrap();
    ladder::queue::tick(&app.state, now + 59).await.unwrap();
    assert_eq!(set_row(db, s).await.0, "active");
    ladder::queue::tick(&app.state, now + 61).await.unwrap();
    assert_eq!(set_row(db, s).await, ("done".to_owned(), Some(b), Some("forfeit: left the set".to_owned())));

    // No game yet: the left rule waits for the no-show rule, which blames the vanished side
    // (a game client never broadcasts, so presence decides).
    let c = player(db, "c", "Third", "THRD#3", 1500.0).await;
    let d = player(db, "d", "Fourth", "FRTH#4", 1500.0).await;
    let s2 = set(db, c, d, "active", now).await;
    sqlx::query("UPDATE ladder_sets SET alive_b = ? WHERE id = ?").bind(now + 590).bind(s2).execute(db).await.unwrap();
    ladder::queue::tick(&app.state, now + 61).await.unwrap();
    assert_eq!(set_row(db, s2).await.0, "active", "no game: not a forfeit");
    ladder::queue::tick(&app.state, now + 601).await.unwrap();
    let (st, winner, reason) = set_row(db, s2).await;
    assert_eq!((st.as_str(), winner), ("void", None));
    assert!(reason.unwrap().starts_with("no-show"));
    let cooled: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_cooldowns").fetch_all(db).await.unwrap();
    assert_eq!(cooled, vec![c]);
}

// ---- disputed sets and the queue --------------------------------------------------------------

/// A player whose only open set is disputed may queue again, and the status (what a client
/// resumes at sign-in) never offers the disputed set; the set stays for review.
#[tokio::test]
async fn a_disputed_set_does_not_block_the_queue_or_resume() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "disputed", now - 100).await;
    let me: Value = app.web(&TestWeb::player("b")).get("/ladder/api/me").await.json().await.unwrap();
    assert_eq!(me["queue"]["state"], "idle", "{me}");
    let r = app.web(&TestWeb::player("a")).post_json("/ladder/api/queue", &json!({})).await;
    assert_eq!(r.status(), 204, "{}", r.text().await.unwrap());
    let st: Value = app.web(&TestWeb::player("a")).post_json("/ladder/api/presence", &json!({})).await.json().await.unwrap();
    assert_eq!(st["state"], "queued", "{st}");
    assert_eq!(set_row(db, s).await.0, "disputed");
    // An active set still blocks.
    let c = player(db, "c", "Third", "THRD#3", 1500.0).await;
    let active = set(db, b, c, "active", now).await;
    let r = app.web(&TestWeb::player("b")).post_json("/ladder/api/queue", &json!({})).await;
    assert_eq!(r.status(), 409);
    let v: Value = r.json().await.unwrap();
    assert_eq!((v["code"].as_str(), v["set_id"].as_i64()), (Some("in_set"), Some(active)));
}

// ---- pairing the only two waiters -------------------------------------------------------------

/// Queues `acc` directly, joined at `joined`, alive for a long while; `web` waits for a broadcast.
async fn queue_row(db: &SqlitePool, acc: i64, joined: i64, web: bool) {
    sqlx::query("INSERT INTO ladder_queue (account_id, joined_at, client_until, page_until, web, wait_since)
                 VALUES (?, ?, ?, ?, ?, CASE WHEN ? THEN ? END)")
        .bind(acc)
        .bind(joined)
        .bind(joined + 100_000)
        .bind(joined + 100_000)
        .bind(web)
        .bind(web)
        .bind(joined)
        .execute(db)
        .await
        .unwrap();
}

/// The background tick pairs on the real clock, so the players here join "in the future": the
/// tick never sees them waiting, while `pair` called at a later time does.
async fn pair_app() -> (TestApp, tempfile::TempDir) {
    app_with(|l| {
        l.window_base = 100.0;
        l.window_per_sec = 5.0;
        l.window_max = 700.0;
        l.broadcast_wait_secs = 100_000;
    })
    .await
}

#[tokio::test]
async fn the_only_two_waiters_pair_after_ten_seconds() {
    let (app, _d) = pair_app().await;
    let db = &app.state.db;
    let t = now_unix() + 1000;
    let a = player(db, "a", "Low", "LOWW#1", 1500.0).await;
    let b = player(db, "b", "High", "HIGH#2", 2100.0).await;
    queue_row(db, a, t, false).await;
    queue_row(db, b, t, false).await;
    assert!(ladder::queue::pair(&app.state, t + 9).await.unwrap().is_empty(), "not before 10 s");
    let made = ladder::queue::pair(&app.state, t + 10).await.unwrap();
    assert_eq!(made.len(), 1, "600 apart, paired at 10 s");
}

#[tokio::test]
async fn three_waiters_keep_the_rating_window() {
    let (app, _d) = pair_app().await;
    let db = &app.state.db;
    let t = now_unix() + 1000;
    let a = player(db, "a", "Low", "LOWW#1", 1500.0).await;
    let b = player(db, "b", "Mid", "MIDD#2", 2100.0).await;
    let c = player(db, "c", "High", "HIGH#3", 2700.0).await;
    for acc in [a, b, c] {
        queue_row(db, acc, t, false).await;
    }
    assert!(ladder::queue::pair(&app.state, t + 30).await.unwrap().is_empty(), "window 250 < 600");
    // The window (100 + 5/s) covers 600 at 100 s: the oldest pairs with the closest.
    let made = ladder::queue::pair(&app.state, t + 100).await.unwrap();
    assert_eq!(made.len(), 1);
}

#[tokio::test]
async fn a_player_waiting_for_a_broadcast_is_never_force_paired() {
    let (app, _d) = pair_app().await;
    let db = &app.state.db;
    let t = now_unix() + 1000;
    let a = player(db, "a", "Low", "LOWW#1", 1500.0).await;
    let b = player(db, "b", "Web", "WEBB#2", 1500.0).await;
    queue_row(db, a, t, false).await;
    queue_row(db, b, t, true).await;
    assert!(ladder::queue::pair(&app.state, t + 60).await.unwrap().is_empty(), "b waits for its broadcast");
}

// ---- the channel director ---------------------------------------------------------------------

async fn director(app: &TestApp) -> Value {
    reqwest::get(format!("{}/overlay/channel/{KEY}/director.json", app.url)).await.unwrap().json().await.unwrap()
}

/// The Twitch title keeps side a first when the live game's ports put side b on the lower port;
/// onair.json keeps port order.
#[tokio::test]
async fn title_order_is_side_a_first() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "active", now).await;
    // Game 1 had a on port 2, b on port 1.
    game(db, s, 1, "counted", 0, 2).await;
    app.state.live.set(0, s).connect(2, now);
    assert_eq!(director(&app).await["title"], "melee.rs ladder: Peace vs PeaceAlt");
    // The live game's ports become known.
    app.state.live_stats.put_full(0, s, json!({"players": [
        {"port": 1, "char": 2, "costume": 0}, {"port": 2, "char": 20, "costume": 0}]}));
    let onair: Value = reqwest::get(format!("{}/overlay/channel/{KEY}/onair.json", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(onair["set"]["players"][0]["name"], "PeaceAlt", "port order: {onair}");
    assert_eq!(director(&app).await["title"], "melee.rs ladder: Peace vs PeaceAlt");
}

/// `game_live`: true while the on-air game plays, for the debounce after it ended, false between
/// games and with no set; the next game brings it back.
#[tokio::test]
async fn director_game_live_follows_the_game() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    // No set.
    assert_eq!(director(&app).await["game_live"], false);
    let s = set(db, a, b, "active", now).await;
    let stream = app.state.live.set(0, s);
    let g = stream.connect(1, now);
    let v = director(&app).await;
    assert_eq!((v["game_live"].clone(), v["set"].clone()), (json!(true), json!({"event": 0, "set": s})));
    // The game ends: still true within the debounce, false after it, the set still on air.
    assert!(matches!(stream.ingest(g, r#"{"type":"end_game","cursor":0}"#), autobracket_server::live::Ingest::Ok));
    assert_eq!(director(&app).await["game_live"], true);
    tokio::time::sleep(autobracket_server::channel::GAME_DEBOUNCE + std::time::Duration::from_millis(300)).await;
    let v = director(&app).await;
    assert_eq!((v["game_live"].clone(), v["set"].clone()), (json!(false), json!({"event": 0, "set": s})));
    // The next game starts.
    stream.connect(2, now);
    assert_eq!(director(&app).await["game_live"], true);
    // The set leaves: no set, false.
    app.state.live.forget(0, s);
    let v = director(&app).await;
    assert_eq!((v["game_live"].clone(), v["set"].clone()), (json!(false), Value::Null));
}

/// Between games of the on-air set, recap.json carries its score so far (`mode: "between"`): the
/// players side a first with their wins and each counted game's stage, characters and stocks;
/// onair.json says so (`between`). While a game plays there is none. With a player's public
/// recaps off, only the names and the score.
#[tokio::test]
async fn recap_json_between_games_shows_the_set_so_far() {
    let (app, _d) = quiet_app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "active", now).await;
    game(db, s, 1, "counted", 0, 1).await;
    sqlx::query("UPDATE ladder_sets SET wins_a = 1 WHERE id = ?").bind(s).execute(db).await.unwrap();
    let get = |path: String| async move { reqwest::get(path).await.unwrap() };
    let onair = || get(format!("{}/overlay/channel/{KEY}/onair.json", app.url));
    let recap = || get(format!("{}/overlay/channel/{KEY}/recap.json", app.url));

    // Game 2 plays: nothing between, no recap to show.
    let stream = app.state.live.set(0, s);
    let g = stream.connect(2, now);
    assert_eq!(onair().await.json::<Value>().await.unwrap()["between"], Value::Null);
    assert_eq!(recap().await.status(), 404);
    // It ends; after the debounce the set is between games.
    stream.ingest(g, r#"{"type":"end_game","cursor":0}"#);
    tokio::time::sleep(autobracket_server::channel::GAME_DEBOUNCE + std::time::Duration::from_millis(300)).await;
    let v: Value = onair().await.json().await.unwrap();
    assert_eq!(v["between"], json!({"set_id": s, "games": 1}), "{v}");
    let r = recap().await;
    assert_eq!(r.status(), 200);
    let r: Value = r.json().await.unwrap();
    assert_eq!(r["mode"], "between");
    assert_eq!(r["set_id"], s);
    assert_eq!(r["best_of"], 3);
    assert_eq!(r["private"], false);
    assert_eq!(r["players"], json!([{"name": "Peace", "wins": 1}, {"name": "PeaceAlt", "wins": 0}]));
    assert_eq!(r["games"], json!([{"game_no": 1, "winner": "a", "stage": 31, "chars": [20, 2], "stocks": [1, 0]}]));
    let text = r.to_string();
    for secret in ["PEAC#1", "PALT#2", "share", "account"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    // A player turned public recaps off: names and score only.
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = ?").bind(b).execute(db).await.unwrap();
    let r: Value = recap().await.json().await.unwrap();
    assert_eq!((r["private"].clone(), r["games"].clone()), (json!(true), json!([])));
    assert_eq!(r["players"][0]["wins"], 1);
    // The next game starts: not between any more.
    stream.connect(3, now);
    assert_eq!(onair().await.json::<Value>().await.unwrap()["between"], Value::Null);
}

/// A long game: the client player does not poll mid-fight and the viewer's broadcast feeds the
/// relay instead of their push, yet the game on the relay keeps both players seen; a player whose
/// only sign is their broadcast stays seen too. A stock-Slippi (website) player who cannot be
/// seen at all is never forfeited by the rule.
#[tokio::test]
async fn a_long_game_or_a_broadcast_or_stock_slippi_never_reads_as_left() {
    let (app, _d) = app().await;
    let db = &app.state.db;
    let now = now_unix();
    let a = player(db, "a", "Peace", "PEAC#1", 1500.0).await;
    let b = player(db, "b", "PeaceAlt", "PALT#2", 1500.0).await;
    let s = set(db, a, b, "active", now).await;
    game(db, s, 1, "counted", 1, 1).await;
    // Game 2 on the relay, fed just now (by the viewer: a's client is mid-fight, not polling).
    let stream = app.state.live.set(0, s);
    stream.claim(2, autobracket_server::live::Source::Viewer, now).unwrap();
    sqlx::query("UPDATE ladder_sets SET alive_b = ? WHERE id = ?").bind(now + 50).bind(s).execute(db).await.unwrap();
    ladder::queue::tick(&app.state, now + 61).await.unwrap();
    assert_eq!(set_row(db, s).await.0, "active", "a long game is not leaving");
    let (alive_a, alive_b): (i64, i64) = sqlx::query_as("SELECT alive_a, alive_b FROM ladder_sets WHERE id = ?").bind(s).fetch_one(db).await.unwrap();
    assert_eq!((alive_a, alive_b), (now + 61, now + 61), "the live game marks both seen");
    app.state.live.forget(0, s);

    // Only a's broadcast: a stays seen.
    let c = player(db, "c", "Third", "THRD#3", 1500.0).await;
    let d = player(db, "d", "Fourth", "FRTH#4", 1500.0).await;
    let s2 = set(db, c, d, "active", now).await;
    game(db, s2, 1, "counted", 0, 1).await;
    sqlx::query("UPDATE ladder_sets SET alive_b = ? WHERE id = ?").bind(now + 50).bind(s2).execute(db).await.unwrap();
    app.state.ladder.set_broadcasts(vec![ladder_viewer::Broadcast {
        id: "b1".into(),
        name: "THRD#3".into(),
        broadcaster: ladder_viewer::Broadcaster { name: "THRD#3".into(), uid: "uid-3".into() },
    }]);
    ladder::queue::tick(&app.state, now + 61).await.unwrap();
    assert_eq!(set_row(db, s2).await.0, "active", "broadcasting is being seen");
    app.state.ladder.set_broadcasts(Vec::new());

    // A stock-Slippi player (joined from the website): no client, no broadcast, page shut. Their
    // client-side opponent stays; the website player is not forfeited.
    let e = player(db, "e", "Stock", "STCK#5", 1500.0).await;
    let f = player(db, "f", "Client", "CLNT#6", 1500.0).await;
    let s3 = set(db, e, f, "active", now).await;
    game(db, s3, 1, "counted", 1, 1).await;
    sqlx::query("UPDATE ladder_sets SET web_a = 1, alive_b = ? WHERE id = ?").bind(now + 290).bind(s3).execute(db).await.unwrap();
    ladder::queue::tick(&app.state, now + 301).await.unwrap();
    assert_eq!(set_row(db, s3).await.0, "active", "never forfeited for not running our client");
}
