//! Channel overlays (OBS browser sources for the channel stream): the evalbar, scorebug, swing
//! and recap pages under the one channel key, the on-air choice (automatic, pinned, a pin ending
//! with its set) and the JSON they poll. Synthetic data only.

use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::recap;
use autobracket_server::testkit::TestApp;
use reqwest::StatusCode;
use serde_json::{json, Value};
use sqlx::SqlitePool;

#[path = "common/copy_rule.rs"]
mod copy_rule;

const KEY: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";
const KINDS: [&str; 4] = ["evalbar", "scorebug", "swing", "recap"];

/// An app with the ladder on and, with `key`, the channel key in a file; the dir keeps the file.
async fn app(key: Option<&str>) -> (TestApp, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("channel-key");
    if let Some(k) = key {
        std::fs::write(&path, format!("{k}\n")).unwrap();
    }
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() });
        if key.is_some() {
            cfg.stream.channel_overlay_key_file = Some(path);
            cfg.stream.channel_idle_secs = 2;
        }
    })
    .await;
    (app, dir)
}

/// A linked ladder player named `tag` with a made-up connect code and a rating of `rating`.
async fn player(db: &SqlitePool, sub: &str, tag: &str, code: &str, rating: f64) -> i64 {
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
    .bind(autobracket_server::db::now_unix())
    .execute(db)
    .await
    .unwrap();
    id
}

/// An active set a vs b, created `ago` seconds ago (recent, so the ladder's tick does not void
/// it), with the score `wins` (a's first).
async fn set(db: &SqlitePool, a: i64, b: i64, ago: i64, wins: (i64, i64)) -> i64 {
    let created = autobracket_server::db::now_unix() - ago;
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, 'active', ?, ?, NULL, NULL, ?, ?, NULL) RETURNING id",
    )
    .bind(a)
    .bind(b)
    .bind(wins.0)
    .bind(wins.1)
    .bind(created)
    .bind(created)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game of `set` (a on port 1, b on port 2) won by side `winner_side`.
async fn game(db: &SqlitePool, set: i64, no: i64, winner_side: i64) {
    sqlx::query(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
             damage_a, damage_b, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, 20, 2, ?, 1, 0, 3600, 'test', 'x', 40, 90, 1, 2)",
    )
    .bind(set)
    .bind(format!("k{no}"))
    .bind(no)
    .bind(winner_side)
    .execute(db)
    .await
    .unwrap();
}

/// Puts game `game_no` of ladder set `set` on the live relay (event 0).
fn go_live(app: &TestApp, event: i64, set: i64, game_no: i64) {
    app.state.live.set(event, set).connect(game_no, autobracket_server::db::now_unix());
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new().get(format!("{}{path}", app.url)).send().await.unwrap()
}

async fn post(app: &TestApp, path: &str, body: &Value) -> reqwest::Response {
    reqwest::Client::new().post(format!("{}{path}", app.url)).json(body).send().await.unwrap()
}

async fn onair(app: &TestApp) -> Value {
    let res = get(app, &format!("/overlay/channel/{KEY}/onair.json")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    res.json().await.unwrap()
}

/// Every channel path of key `k`, GET or POST.
fn paths(k: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = KINDS.iter().map(|kind| (false, format!("/overlay/channel/{k}/{kind}"))).collect();
    out.push((false, format!("/overlay/channel/{k}/onair.json")));
    out.push((false, format!("/overlay/channel/{k}/recap.json")));
    out.push((false, format!("/overlay/channel/{k}/director.json")));
    out.push((true, format!("/overlay/channel/{k}/onair")));
    out
}

async fn status(app: &TestApp, (is_post, path): &(bool, String)) -> StatusCode {
    if *is_post {
        post(app, path, &json!({"auto": true})).await.status()
    } else {
        get(app, path).await.status()
    }
}

#[tokio::test]
async fn channel_overlays_are_404_without_the_key() {
    // No key configured: nothing exists, whatever the key.
    let (off, _d) = app(None).await;
    for k in [KEY, "x", "0123456789abcdef0123456789abcdef"] {
        for p in paths(k) {
            assert_eq!(status(&off, &p).await, StatusCode::NOT_FOUND, "{p:?}");
        }
    }
    // Configured: only the exact key answers.
    let (app, _d) = app(Some(KEY)).await;
    let near = format!("{}1", &KEY[..KEY.len() - 1]);
    let long = format!("{KEY}0");
    for k in ["x", near.as_str(), long.as_str(), &KEY.to_uppercase()] {
        for p in paths(k) {
            assert_eq!(status(&app, &p).await, StatusCode::NOT_FOUND, "{p:?}");
        }
    }
    for p in paths(KEY) {
        let want = if p.1.ends_with("recap.json") { StatusCode::NOT_FOUND } else { StatusCode::OK };
        assert_eq!(status(&app, &p).await, want, "{p:?}");
    }
    // No other kind.
    assert_eq!(get(&app, &format!("/overlay/channel/{KEY}/winprob")).await.status(), StatusCode::NOT_FOUND);
}

#[test]
fn a_bad_key_file_stops_start_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = autobracket_server::config::Config::new(Vec::new());
    cfg.stream.channel_overlay_key_file = Some(dir.path().join("missing"));
    assert!(autobracket_server::channel::Channel::from_config(&cfg).is_err());
    let short = dir.path().join("short");
    std::fs::write(&short, "abc").unwrap();
    cfg.stream.channel_overlay_key_file = Some(short);
    let err = autobracket_server::channel::Channel::from_config(&cfg).unwrap_err().to_string();
    assert!(err.contains("channel_overlay_key_file"), "{err}");
    assert!(!err.contains("abc"), "the file's content is not echoed: {err}");
}

#[tokio::test]
async fn channel_pages_serve_transparent_with_pinned_csp() {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let (app, _d) = app(Some(KEY)).await;
    for kind in KINDS {
        let path = format!("/overlay/channel/{KEY}/{kind}");
        let res = get(&app, &path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.headers()["cache-control"], "no-store", "{path}");
        let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
        let page = res.text().await.unwrap();
        for (tag, directive) in [("script", "script-src"), ("style", "style-src")] {
            let open = format!("<{tag}>");
            assert_eq!(page.matches(&open).count(), 1, "{kind}: one <{tag}>");
            let inner = page.split(&open).nth(1).unwrap().split(&format!("</{tag}>")).next().unwrap();
            let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inner.as_bytes()));
            assert!(csp.contains(&format!("{directive} 'sha256-{hash}'")), "{kind}: {tag} pinned: {csp}");
        }
        for directive in ["default-src 'none'", "connect-src 'self'", "frame-ancestors 'none'"] {
            assert!(csp.contains(directive), "{kind}: {directive} in {csp}");
        }
        assert!(!csp.contains("unsafe"), "{kind}: {csp}");
        let style = page.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
        assert!(style.contains("background: transparent"), "{kind}");
        assert!(style.contains("width: 1920px") && style.contains("height: 1080px"), "{kind}");
        assert!(style.contains("overflow: hidden"), "{kind}: no scrollbars");
        let body = page.split("<body").nth(1).unwrap();
        for gone in ["<nav", "<button", "<a ", "<header", "<footer", "<form"] {
            assert!(!body.contains(gone), "{kind}: {gone}");
        }
        // Hidden until a set is on air; polls the on-air JSON and the live stats; the delay knob.
        assert!(body.contains(" hidden>"), "{kind}: starts hidden");
        for s in ["/onair.json", "/v1/live/", "delay_ms"] {
            assert!(page.contains(s), "{kind}: {s}");
        }
        assert_eq!(copy_rule::prose_in(&page), Vec::<String>::new(), "{kind}");
        assert!(!page.contains(KEY), "{kind}: the key is read from the address, not written in the page");
    }
}

#[tokio::test]
async fn onair_follows_the_newest_ladder_set_and_a_pin_ends_with_its_set() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let a = player(db, "a", "Player One", "TEST#001", 1912.0).await;
    let b = player(db, "b", "Player Two", "TEST#002", 1874.0).await;
    let c = player(db, "c", "Player Three", "TEST#003", 1700.0).await;

    // Nothing on the relay: nothing on air.
    let v = onair(&app).await;
    assert_eq!(v, json!({"mode": "auto", "set": null, "recap": null, "between": null}));

    // Two ladder sets live: the one created last is on air.
    let s1 = set(db, a, b, 5, (1, 0)).await;
    game(db, s1, 1, 0).await;
    // The ladder's tick may have re-totalled the score between the two inserts; with the counted
    // game in, it agrees with 1-0 from now on.
    sqlx::query("UPDATE ladder_sets SET wins_a = 1, wins_b = 0 WHERE id = ?").bind(s1).execute(db).await.unwrap();
    let s2 = set(db, c, b, 10, (0, 0)).await;
    go_live(&app, 0, s1, 2);
    go_live(&app, 0, s2, 1);
    // A bracket set on the relay is never the automatic choice.
    go_live(&app, 7, 3, 1);
    let v = onair(&app).await;
    assert_eq!(v["mode"], "auto");
    let s = &v["set"];
    assert_eq!(s["event"], 0);
    assert_eq!(s["set"], s1, "{v}");
    assert_eq!(s["game_no"], 2);
    assert_eq!(s["ended"], false);
    assert_eq!(s["replay"], false);
    assert_eq!(s["state"], "active");
    assert_eq!(s["best_of"], 3);
    // No frames yet: side a first, ports and characters unknown.
    let p = &s["players"];
    assert_eq!(p[0]["name"], "Player One");
    assert_eq!(p[1]["name"], "Player Two");
    assert_eq!(p[0]["rating"].as_f64().unwrap().round(), 1912.0);
    assert_eq!(p[1]["rating"].as_f64().unwrap().round(), 1874.0);
    assert_eq!(p[0]["wins"], 1);
    assert_eq!(p[1]["wins"], 0);
    assert!(p[0]["port"].is_null() && p[0]["main"].is_null(), "{v}");
    let keys: Vec<&String> = s.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["best_of", "ended", "event", "game_no", "players", "replay", "season", "set", "state"]);
    let pk: Vec<&String> = p[0].as_object().unwrap().keys().collect();
    assert_eq!(pk, ["main", "name", "port", "rating", "wins"]);

    // A director pins s2.
    let res = post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": 0, "set": s2})).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["mode"], "pinned");
    assert_eq!(v["set"]["set"], s2);
    assert_eq!(v["set"]["players"][0]["name"], "Player Three");
    assert_eq!(onair(&app).await["set"]["set"], s2);
    // A bracket set may be pinned too: no names, the overlays fall back to ports.
    let v: Value = post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": 7, "set": 3})).await.json().await.unwrap();
    assert_eq!(v["set"]["event"], 7);
    assert!(v["set"]["players"][0]["name"].is_null(), "{v}");
    post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": 0, "set": s2})).await;

    // Only a set on the relay can be pinned; a malformed body is 400.
    for (body, want) in [
        (json!({"event": 0, "set": 9999}), StatusCode::NOT_FOUND),
        (json!({"event": 0}), StatusCode::BAD_REQUEST),
        (json!({"auto": true, "event": 0, "set": s1}), StatusCode::BAD_REQUEST),
        (json!({"auto": false}), StatusCode::BAD_REQUEST),
        (json!({"pin": 1}), StatusCode::BAD_REQUEST),
    ] {
        let res = post(&app, &format!("/overlay/channel/{KEY}/onair"), &body).await;
        assert_eq!(res.status(), want, "{body}");
    }
    assert_eq!(onair(&app).await["set"]["set"], s2, "a refused pin changes nothing");

    // Back to automatic, and pinned again.
    let v: Value = post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"auto": true})).await.json().await.unwrap();
    assert_eq!((v["mode"].clone(), v["set"]["set"].clone()), (json!("auto"), json!(s1)));
    post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": 0, "set": s2})).await;

    // s2 ends (it leaves the relay): the pin ends with it, s1 is on air again.
    app.state.live.forget(0, s2);
    let v = onair(&app).await;
    assert_eq!(v["mode"], "auto");
    assert_eq!(v["set"]["set"], s1);
    // s2 has no recap: none to show.
    assert!(v["recap"].is_null(), "{v}");
    assert_eq!(get(&app, &format!("/overlay/channel/{KEY}/recap.json")).await.status(), StatusCode::NOT_FOUND);

    // s1 finishes, is rated and gets its recaps: it leaves the relay and its recap is named.
    sqlx::query("UPDATE ladder_sets SET state = 'done', wins_a = 2, wins_b = 0, winner = ?, ended_at = 2 WHERE id = ?")
        .bind(a)
        .bind(s1)
        .execute(db)
        .await
        .unwrap();
    game(db, s1, 2, 0).await;
    for (acc, before, after) in [(a, 1900.0, 1912.0), (b, 1886.0, 1874.0)] {
        sqlx::query(
            "INSERT INTO ladder_rating_history
                 (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
             VALUES (?, 1, ?, ?, 80, ?, 78, 1)",
        )
        .bind(acc)
        .bind(s1)
        .bind(before)
        .bind(after)
        .execute(db)
        .await
        .unwrap();
    }
    let mut conn = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut conn, s1, 100).await.unwrap();
    drop(conn);
    app.state.live.forget(0, s1);
    app.state.live.forget(7, 3);
    let res = get(&app, &format!("/overlay/channel/{KEY}/onair.json")).await;
    let text = res.text().await.unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v["set"].is_null(), "{v}");
    assert_eq!(v["recap"]["set_id"], s1);
    assert!(v["recap"]["id"].is_string() && v["recap"]["version"].is_i64(), "{v}");
    let shares: Vec<String> = sqlx::query_scalar("SELECT share_id FROM recaps WHERE subject_id = ?").bind(s1).fetch_all(db).await.unwrap();
    assert!(!shares.is_empty());

    // The recap overlay's data: the winner's recap, names and panels, no share id.
    let res = get(&app, &format!("/overlay/channel/{KEY}/recap.json")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    let rtext = res.text().await.unwrap();
    let r: Value = serde_json::from_str(&rtext).unwrap();
    assert_eq!(r["set_id"], s1);
    assert_eq!(r["viewer"], a);
    assert_eq!(r["names"][b.to_string()], "Player Two");
    assert_eq!(r["panels"][0]["kind"], "result");
    // Never a connect code, a share id or a recap link.
    for t in [&text, &rtext] {
        for secret in ["TEST#00", "share_id", "/r/", "code"] {
            assert!(!t.contains(secret), "{secret} in {t}");
        }
        for s in &shares {
            assert!(!t.contains(s.as_str()), "share id in {t}");
        }
    }

    // A player turns public recaps off: the channel shows none.
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = ?").bind(b).execute(db).await.unwrap();
    assert!(onair(&app).await["recap"].is_null());
    assert_eq!(get(&app, &format!("/overlay/channel/{KEY}/recap.json")).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_replayed_set_counts_the_games_before_the_one_shown() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let a = player(db, "a", "Player One", "TEST#001", 1500.0).await;
    let b = player(db, "b", "Player Two", "TEST#002", 1500.0).await;
    let s = set(db, a, b, 1, (2, 1)).await;
    game(db, s, 1, 0).await;
    game(db, s, 2, 1).await;
    game(db, s, 3, 0).await;
    // The demo's replays (event -1) are never automatic, but can be pinned.
    go_live(&app, -1, s, 3);
    assert!(onair(&app).await["set"].is_null());
    let res = post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": -1, "set": s})).await;
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = res.json().await.unwrap();
    assert_eq!(v["set"]["replay"], true);
    assert_eq!(v["set"]["players"][0]["wins"], 1);
    assert_eq!(v["set"]["players"][1]["wins"], 1);
}

async fn director(app: &TestApp) -> (Value, String) {
    let res = get(app, &format!("/overlay/channel/{KEY}/director.json")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    let text = res.text().await.unwrap();
    (serde_json::from_str(&text).unwrap(), text)
}

#[tokio::test]
async fn director_goes_live_with_a_set_and_idles_out() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let a = player(db, "a", "Player One", "TEST#001", 1912.0).await;
    let b = player(db, "b", "Player Two", "TEST#002", 1874.0).await;

    // Start-up: nothing on air, never was: not live.
    let (v, _) = director(&app).await;
    assert_eq!(v, json!({"live": false, "game_live": false, "set": null, "title": null, "idle_since": null, "idle_secs": 2}));

    // A ladder set goes live: live, titled, no idle.
    let s = set(db, a, b, 5, (0, 0)).await;
    go_live(&app, 0, s, 1);
    let (v, text) = director(&app).await;
    assert_eq!(v["live"], true);
    assert_eq!(v["set"], json!({"event": 0, "set": s}));
    assert_eq!(v["title"], "melee.rs ladder: Player One vs Player Two");
    assert!(v["idle_since"].is_null());
    assert_eq!(v["game_live"], true);
    assert_eq!(v.as_object().unwrap().len(), 6);
    // Never a connect code, an account id key, a share id.
    for secret in ["TEST#00", "share", "code", "account"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // The set leaves: still live for the idle window, no title, idle_since set.
    app.state.live.forget(0, s);
    let (v, _) = director(&app).await;
    assert_eq!((v["live"].clone(), v["set"].clone(), v["title"].clone()), (json!(true), Value::Null, Value::Null));
    let since = v["idle_since"].as_i64().expect("idle_since");
    assert!((autobracket_server::db::now_unix() - since).abs() <= 2);
    // Past the window: off.
    tokio::time::sleep(std::time::Duration::from_millis(3200)).await;
    let (v, _) = director(&app).await;
    assert_eq!(v["live"], false);
    assert_eq!(v["idle_since"], since);
    // A new set brings it back.
    go_live(&app, 0, s, 2);
    let (v, _) = director(&app).await;
    assert_eq!((v["live"].clone(), v["idle_since"].clone()), (json!(true), Value::Null));
}

#[tokio::test]
async fn director_titles_truncate_the_names_and_follow_the_pin_rules() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let long = "N".repeat(200);
    let a = player(db, "a", &long, "TEST#001", 1500.0).await;
    let b = player(db, "b", "Bee", "TEST#002", 1500.0).await;
    let s = set(db, a, b, 5, (0, 0)).await;
    go_live(&app, 0, s, 1);
    let (v, _) = director(&app).await;
    let t = v["title"].as_str().unwrap();
    assert_eq!(t.chars().count(), 140);
    assert!(t.starts_with("melee.rs ladder: NNN") && t.ends_with(" vs Bee"), "{t}");

    // A bracket set is live only when pinned, and has no title.
    app.state.live.forget(0, s);
    go_live(&app, 7, 3, 1);
    let (v, _) = director(&app).await;
    assert_eq!(v["set"], Value::Null);
    post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": 7, "set": 3})).await;
    let (v, _) = director(&app).await;
    assert_eq!((v["live"].clone(), v["set"].clone(), v["title"].clone()), (json!(true), json!({"event": 7, "set": 3}), Value::Null));

    // A demo replay (event -1) only when pinned; live, no title.
    app.state.live.forget(7, 3);
    go_live(&app, -1, s, 1);
    let (v, _) = director(&app).await;
    assert_eq!(v["set"], Value::Null);
    post(&app, &format!("/overlay/channel/{KEY}/onair"), &json!({"event": -1, "set": s})).await;
    let (v, _) = director(&app).await;
    assert_eq!((v["live"].clone(), v["set"].clone(), v["title"].clone()), (json!(true), json!({"event": -1, "set": s}), Value::Null));
}

// --- The highlights idle loop (Idle scene) ---

/// A done set between new accounts with one counted game and `n` ready highlights of `kind`,
/// created at `at[i]` → their ids.
async fn ready_highlights(app: &TestApp, subs: (&str, &str), kinds: &[(&str, i64)]) -> Vec<i64> {
    let db = &app.state.db;
    let (ca, cb) = (format!("{}#001", subs.0.to_uppercase()), format!("{}#002", subs.1.to_uppercase()));
    let a = player(db, subs.0, subs.0, &ca, 1500.0).await;
    let b = player(db, subs.1, subs.1, &cb, 1500.0).await;
    let s = set(db, a, b, 600, (2, 0)).await;
    sqlx::query("UPDATE ladder_sets SET state = 'done', ended_at = 1 WHERE id = ?").bind(s).execute(db).await.unwrap();
    game(db, s, 1, 0).await;
    let g: i64 = sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ? AND game_no = 1").bind(s).fetch_one(db).await.unwrap();
    let mut ids = Vec::new();
    for (i, (kind, at)) in kinds.iter().enumerate() {
        let share = format!("{:032x}", s * 1000 + i as i64);
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO highlights (share_id, set_id, game_id, kind, subject_side, from_frame, to_frame, created_at)
             VALUES (?, ?, ?, ?, 0, 100, 400, ?) RETURNING id",
        )
        .bind(&share)
        .bind(s)
        .bind(g)
        .bind(kind)
        .bind(at)
        .fetch_one(db)
        .await
        .unwrap();
        let dir = app.state.cfg.replay_dir.join("ladder-clips");
        std::fs::create_dir_all(&dir).unwrap();
        let job: i64 = sqlx::query_scalar(
            "INSERT INTO clip_jobs (job_kind, ref_id, prio, season_id, game_id, side, from_frame, to_frame, state,
                 created_at, updated_at) SELECT 'highlight', ?, 1, season_id, ?, 0, 100, 400, 'ready', 1, 1
             FROM ladder_sets WHERE id = ? RETURNING id",
        )
        .bind(id)
        .bind(g)
        .bind(s)
        .fetch_one(db)
        .await
        .unwrap();
        let file = format!("{job}-aaaaaaaaaaaa.mp4");
        std::fs::write(dir.join(&file), b"\0\0\0\x10ftypisom clip").unwrap();
        sqlx::query("UPDATE clip_jobs SET file = ?, sha256 = ? WHERE id = ?")
            .bind(&file)
            .bind("a".repeat(64))
            .bind(job)
            .execute(db)
            .await
            .unwrap();
        ids.push(id);
    }
    ids
}

async fn share_of(db: &SqlitePool, id: i64) -> String {
    sqlx::query_scalar("SELECT share_id FROM highlights WHERE id = ?").bind(id).fetch_one(db).await.unwrap()
}

async fn loop_ids(app: &TestApp) -> Vec<String> {
    let res = get(app, &format!("/overlay/channel/{KEY}/highlights.json")).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    let v: Value = res.json().await.unwrap();
    v["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let s = c["share_id"].as_str().unwrap().to_owned();
            assert_eq!(c["media"], format!("media/{s}.mp4"), "relative: the key is never in the JSON");
            assert!(c["players"][0]["name"].is_string(), "{c}");
            s
        })
        .collect()
}

#[tokio::test]
async fn the_playlist_puts_featured_first_then_newest_auto() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let ids = ready_highlights(
        &app,
        ("p1", "p2"),
        &[("auto_swing", 5), ("auto_kill", 6), ("auto_swing", 10), ("auto_kill", 30), ("auto_swing", 20), ("player", 40)],
    )
    .await;
    for (id, rank) in [(ids[0], 2), (ids[1], 1)] {
        sqlx::query("UPDATE highlights SET featured_at = 1, feature_rank = ? WHERE id = ?").bind(rank).bind(id).execute(db).await.unwrap();
    }
    let want = [ids[1], ids[0], ids[3], ids[4], ids[2]];
    let mut shares = Vec::new();
    for id in want {
        shares.push(share_of(db, id).await);
    }
    assert_eq!(loop_ids(&app).await, shares);
    let v: Value = get(&app, &format!("/overlay/channel/{KEY}/highlights.json")).await.json().await.unwrap();
    assert_eq!(v["clips"][0]["featured"], true);
    assert_eq!(v["clips"][2]["featured"], false);
    // 25 automatic clips: 20 in the loop.
    let many: Vec<(&str, i64)> = (0..25).map(|i| ("auto_swing", 100 + i)).collect();
    ready_highlights(&app, ("p3", "p4"), &many).await;
    assert_eq!(loop_ids(&app).await.len(), 20);
}

#[tokio::test]
async fn twitch_off_or_hidden_clips_leave_the_loop() {
    let (app, _d) = app(Some(KEY)).await;
    let db = &app.state.db;
    let mine = ready_highlights(&app, ("p1", "p2"), &[("auto_swing", 10)]).await;
    let other = ready_highlights(&app, ("p3", "p4"), &[("auto_swing", 20), ("auto_kill", 30)]).await;
    let s_mine = share_of(db, mine[0]).await;
    let media = format!("/overlay/channel/{KEY}/media/{s_mine}.mp4");
    let res = get(&app, &media).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "private, no-cache");
    assert_eq!(loop_ids(&app).await.len(), 3);
    sqlx::query("UPDATE accounts SET hl_twitch = 0 WHERE sub = 'p1'").execute(db).await.unwrap();
    let left = loop_ids(&app).await;
    assert_eq!(left.len(), 2);
    assert!(!left.contains(&s_mine));
    assert_eq!(get(&app, &media).await.status(), StatusCode::NOT_FOUND);
    sqlx::query("UPDATE highlights SET hidden_at = 5 WHERE id = ?").bind(other[0]).execute(db).await.unwrap();
    assert_eq!(loop_ids(&app).await, [share_of(db, other[1]).await]);
}

#[tokio::test]
async fn the_loop_needs_the_channel_key() {
    let (app, _d) = app(Some(KEY)).await;
    let ids = ready_highlights(&app, ("p1", "p2"), &[("auto_swing", 10)]).await;
    let s = share_of(&app.state.db, ids[0]).await;
    let page = get(&app, &format!("/overlay/channel/{KEY}/highlights")).await;
    assert_eq!(page.status(), StatusCode::OK);
    let csp = page.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(csp.contains("media-src 'self'"), "{csp}");
    let html = page.text().await.unwrap();
    assert!(!html.contains(KEY));
    assert_eq!(copy_rule::prose_in(&html), Vec::<String>::new());
    for k in ["x", &KEY.to_uppercase(), "0123456789abcdef0123456789abcdef"] {
        for path in [
            format!("/overlay/channel/{k}/highlights.json"),
            format!("/overlay/channel/{k}/highlights"),
            format!("/overlay/channel/{k}/media/{s}.mp4"),
        ] {
            let res = get(&app, &path).await;
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
            let body = res.text().await.unwrap();
            assert!(!body.contains(k) && !body.contains(KEY), "{path}: {body}");
        }
    }
    // The other overlays do not play media.
    let evalbar = get(&app, &format!("/overlay/channel/{KEY}/evalbar")).await;
    assert!(!evalbar.headers()["content-security-policy"].to_str().unwrap().contains("media-src"));
}
