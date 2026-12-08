//! The organiser page's API (`/admin/api/...`): organisers only, with a recent second factor;
//! series, events, check-in, and the audit log of each change.

use autobracket_server::db::now_unix;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::series;
use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::Method;
use serde_json::{json, Value};

fn admin() -> TestWeb {
    TestWeb::admin("sub-admin")
}

/// An organiser whose sign-in had no second factor.
fn admin_no_mfa() -> TestWeb {
    TestWeb { amr: vec!["user".into()], ..TestWeb::admin("sub-nomfa") }
}

/// An organiser whose second-factor sign-in is older than `admin_max_auth_age_secs`.
fn admin_stale() -> TestWeb {
    TestWeb { auth_time_ago: 50_000, ..TestWeb::admin("sub-stale") }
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

async fn get(app: &TestApp, path: &str) -> Value {
    let (status, v) = send(app, &admin(), Method::GET, path, None).await;
    assert_eq!(status, 200, "{path}: {v}");
    v
}

async fn post(app: &TestApp, path: &str, body: &Value) -> (u16, Value) {
    send(app, &admin(), Method::POST, path, Some(body)).await
}

/// The account of `sub` (made on first sight), with a player tagged `tag`.
async fn player(app: &TestApp, sub: &str, tag: &str) -> i64 {
    let res = app.web(&TestWeb::player(sub)).get("/account/api/ping").await;
    assert_eq!(res.status(), 204);
    let id: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = ?")
        .bind(sub)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
        .bind(format!("key-{sub}"))
        .bind(tag)
        .bind(id)
        .execute(&app.state.db)
        .await
        .unwrap();
    id
}

async fn as_player(app: &TestApp, sub: &str, method: Method, path: &str) -> (u16, Option<String>) {
    let res = app.web(&TestWeb::player(sub)).request(method, path, &[]).send().await.unwrap();
    let status = res.status().as_u16();
    let code = res.json::<Value>().await.ok().and_then(|v| v["code"].as_str().map(str::to_owned));
    (status, code)
}

async fn audit_actions(app: &TestApp) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as("SELECT action, actor_kind, target FROM audit_log ORDER BY id")
        .fetch_all(&app.state.db)
        .await
        .unwrap()
}

fn weekly() -> Value {
    json!({
        "name_pattern": "Weekly #{n}", "format": "double_elim", "best_of": 3,
        "cadence": "weekly", "weekday": 3, "time_mins": 19 * 60 + 30, "tz": "UTC",
        "checkin_mins": 45,
    })
}

/// Every admin route refuses a signed-out visitor, a player, an organiser without a second
/// factor and one whose second factor is stale; nothing is written.
#[tokio::test]
async fn admin_routes_need_the_group_and_a_recent_second_factor() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let routes: &[(Method, &str, Value)] = &[
        (Method::GET, "/admin/api/series", Value::Null),
        (Method::POST, "/admin/api/series", weekly()),
        (Method::POST, "/admin/api/series/1", weekly()),
        (Method::POST, "/admin/api/series/1/pause", json!({"paused": true})),
        (Method::GET, "/admin/api/events", Value::Null),
        (Method::POST, "/admin/api/events", json!({"name": "Cup", "starts_at": now_unix() + 3600})),
        (Method::POST, "/admin/api/events/1", json!({"name": "Cup", "starts_at": now_unix() + 3600})),
        (Method::POST, "/admin/api/events/1/cancel", json!({})),
        (Method::POST, "/admin/api/events/1/start", json!({})),
    ];
    for (method, path, body) in routes {
        let anon = reqwest::Client::new()
            .request(method.clone(), format!("{}{path}", app.url))
            .json(body)
            .send()
            .await
            .unwrap();
        assert_eq!(anon.status(), 401, "{path} signed out");
        for who in [TestWeb::player("sub-p"), admin_no_mfa(), admin_stale()] {
            let (status, v) = send(&app, &who, method.clone(), path, Some(body)).await;
            assert_eq!(status, 403, "{path} as {}: {v}", who.sub);
        }
    }
    let (status, v) = send(&app, &admin_no_mfa(), Method::GET, "/admin/api/series", None).await;
    assert_eq!(status, 403);
    assert_eq!(v["sign_in_url"], "/oauth2/sign_in?rd=/admin/", "{v}");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events").fetch_one(&app.state.db).await.unwrap();
    let series: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM event_series").fetch_one(&app.state.db).await.unwrap();
    assert_eq!((events, series), (0, 0));
    assert!(audit_actions(&app).await.is_empty());
}

/// `/admin` and `/admin/` serve the page; without sign-in configured they are 404.
#[tokio::test]
async fn the_admin_page_is_served_with_identity_only() {
    let app = TestApp::spawn_identity(|_| {}).await;
    for path in ["/admin", "/admin/"] {
        let res = reqwest::get(format!("{}{path}", app.url)).await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert!(res.text().await.unwrap().contains("data-page=\"admin\""));
    }
    let plain = TestApp::spawn(|_| {}).await;
    let res = reqwest::get(format!("{}/admin/", plain.url)).await.unwrap();
    assert_eq!(res.status(), 404);
}

/// Bad series and event bodies are 400s naming the field.
#[tokio::test]
async fn series_and_event_validation() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let cases = [
        (json!({"tz": "Mars/Olympus"}), "tz"),
        (json!({"cadence": "hourly"}), "cadence"),
        (json!({"weekday": null}), "weekday"),
        (json!({"weekday": 7}), "weekday"),
        (json!({"cadence": "monthly", "monthday": 30}), "monthday"),
        (json!({"time_mins": 1440}), "time_mins"),
        (json!({"every": 0}), "every"),
        (json!({"checkin_mins": 0}), "checkin_mins"),
        (json!({"best_of": 4}), "best_of"),
        (json!({"format": "swiss"}), "format"),
        (json!({"name_pattern": " "}), "name_pattern"),
    ];
    for (patch, field) in cases {
        let mut body = weekly();
        for (k, v) in patch.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (status, v) = post(&app, "/admin/api/series", &body).await;
        assert_eq!(status, 400, "{patch}: {v}");
        assert!(v["error"].as_str().unwrap().contains(field), "{patch}: {v}");
    }
    let later = now_unix() + 3600;
    let events = [
        (json!({"name": "", "starts_at": later}), "name"),
        (json!({"name": "Cup", "starts_at": -1}), "starts_at"),
        (json!({"name": "Cup", "starts_at": later, "checkin_mins": 2000}), "checkin_mins"),
        (json!({"name": "Cup", "starts_at": later, "best_of": 2}), "best_of"),
    ];
    for (body, field) in events {
        let (status, v) = post(&app, "/admin/api/events", &body).await;
        assert_eq!(status, 400, "{body}: {v}");
        assert!(v["error"].as_str().unwrap().contains(field), "{body}: {v}");
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM event_series").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(count, 0);
}

fn upcoming_of(events: &Value) -> Vec<Value> {
    events["upcoming"].as_array().unwrap().clone()
}

/// A series makes its first event at once; when it ends (cancelled or complete) the tick makes
/// the next, a week on, counting the name up; a paused series makes none until resumed. Each
/// step is in the audit log.
#[tokio::test]
async fn series_rolls_over_to_the_next_event() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let (status, made) = post(&app, "/admin/api/series", &weekly()).await;
    assert_eq!(status, 201, "{made}");
    let sid = made["id"].as_i64().unwrap();

    let up = upcoming_of(&get(&app, "/admin/api/events").await);
    assert_eq!(up.len(), 1);
    let first = &up[0];
    assert_eq!(first["name"], "Weekly #1");
    assert_eq!(first["state"], "signup");
    assert_eq!(first["series_id"], sid);
    assert_eq!(first["checkin_mins"], 45);
    assert_eq!(first["format"], "double_elim");
    let t1 = first["starts_at"].as_i64().unwrap();
    assert!(t1 > now_unix() && t1 - now_unix() <= 7 * 86_400, "{t1}");
    // Thursday 19:30 UTC.
    let z = jiff::Timestamp::from_second(t1).unwrap().to_zoned(jiff::tz::TimeZone::UTC);
    assert_eq!((z.weekday(), z.hour(), z.minute()), (jiff::civil::Weekday::Thursday, 19, 30));

    let list = get(&app, "/admin/api/series").await;
    assert_eq!(list["series"][0]["next"]["name"], "Weekly #1");
    assert_eq!(list["series"][0]["paused"], false);

    // Ticking while it is open changes nothing.
    series::tick(&app.state, now_unix()).await.unwrap();
    assert_eq!(upcoming_of(&get(&app, "/admin/api/events").await).len(), 1);

    // Cancelled: the next one is a week after it.
    let e1 = first["id"].as_i64().unwrap();
    let (status, _) = post(&app, &format!("/admin/api/events/{e1}/cancel"), &json!({})).await;
    assert_eq!(status, 204);
    series::tick(&app.state, now_unix()).await.unwrap();
    let up = upcoming_of(&get(&app, "/admin/api/events").await);
    assert_eq!(up.len(), 1);
    assert_eq!(up[0]["name"], "Weekly #2");
    assert_eq!(up[0]["starts_at"].as_i64().unwrap(), t1 + 7 * 86_400);
    let recent = get(&app, "/admin/api/events").await["recent"].clone();
    assert_eq!(recent[0]["state"], "cancelled");
    // A cancelled event leaves the public list.
    let public: Value = reqwest::get(format!("{}/v1/events", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(public.as_array().unwrap().len(), 1);

    // Complete: the next.
    let e2 = up[0]["id"].as_i64().unwrap();
    sqlx::query("UPDATE events SET state = 'complete' WHERE id = ?").bind(e2).execute(&app.state.db).await.unwrap();
    series::tick(&app.state, now_unix()).await.unwrap();
    let up = upcoming_of(&get(&app, "/admin/api/events").await);
    assert_eq!(up[0]["name"], "Weekly #3");
    assert_eq!(up[0]["starts_at"].as_i64().unwrap(), t1 + 14 * 86_400);

    // Paused: the open one stays, no new one after it ends.
    let (status, _) = post(&app, &format!("/admin/api/series/{sid}/pause"), &json!({"paused": true})).await;
    assert_eq!(status, 204);
    let e3 = up[0]["id"].as_i64().unwrap();
    post(&app, &format!("/admin/api/events/{e3}/cancel"), &json!({})).await;
    series::tick(&app.state, now_unix()).await.unwrap();
    assert!(upcoming_of(&get(&app, "/admin/api/events").await).is_empty());
    assert_eq!(get(&app, "/admin/api/series").await["series"][0]["paused"], true);

    // Edited while paused, then resumed: the next one comes from the new settings.
    let mut edit = weekly();
    edit["name_pattern"] = json!("Thursday {n}");
    edit["checkin_mins"] = json!(20);
    let (status, v) = post(&app, &format!("/admin/api/series/{sid}"), &edit).await;
    assert_eq!(status, 204, "{v}");
    let (status, _) = post(&app, &format!("/admin/api/series/{sid}/pause"), &json!({"paused": false})).await;
    assert_eq!(status, 204);
    let up = upcoming_of(&get(&app, "/admin/api/events").await);
    assert_eq!(up[0]["name"], "Thursday 4");
    assert_eq!(up[0]["checkin_mins"], 20);

    let (status, _) = post(&app, "/admin/api/series/999", &weekly()).await;
    assert_eq!(status, 404);

    let actions: Vec<(String, String)> =
        audit_actions(&app).await.into_iter().map(|(a, k, _)| (a, k)).collect();
    let has = |a: &str, k: &str| actions.contains(&(a.to_owned(), k.to_owned()));
    for (a, k) in [
        ("series.create", "account"),
        ("event.create", "system"),
        ("event.cancel", "account"),
        ("series.pause", "account"),
        ("series.edit", "account"),
        ("series.resume", "account"),
    ] {
        assert!(has(a, k), "{a} by {k}: {actions:?}");
    }
}

/// Check-in opens `checkin_mins` before the start and closes at it: entrants who did not check
/// in are dropped and the bracket is drawn with the rest, seeds closed up.
#[tokio::test]
async fn check_in_drops_entrants_who_did_not() {
    let app = TestApp::spawn_identity(|_| {}).await;
    for (sub, tag) in [("sub-a", "Ava"), ("sub-b", "Bo"), ("sub-c", "Cy"), ("sub-d", "Di")] {
        player(&app, sub, tag).await;
    }
    let now = now_unix();
    let (status, ev) = post(&app, "/admin/api/events", &json!({"name": "Cup", "starts_at": now + 3600, "checkin_mins": 30})).await;
    assert_eq!(status, 201, "{ev}");
    let id = ev["id"].as_i64().unwrap();
    let signup = format!("/v1/events/{id}/signup");
    let checkin = format!("/v1/events/{id}/checkin");
    for sub in ["sub-a", "sub-b", "sub-c", "sub-d"] {
        assert_eq!(as_player(&app, sub, Method::POST, &signup).await, (201, None));
    }
    // Before the window: refused.
    assert_eq!(as_player(&app, "sub-a", Method::POST, &checkin).await, (409, Some("not_open".into())));
    let st: Value = app.web(&TestWeb::player("sub-a")).get(&signup).await.json().await.unwrap();
    assert_eq!(st["checkin"], json!({"opens_at": now + 1800, "closes_at": now + 3600}));
    assert_eq!(st["checked_in"], false);

    // The window opens (the start moves nearer).
    let (status, v) = post(&app, &format!("/admin/api/events/{id}"), &json!({"name": "Cup", "starts_at": now + 600})).await;
    assert_eq!(status, 204, "{v}");
    for sub in ["sub-a", "sub-c", "sub-d"] {
        assert_eq!(as_player(&app, sub, Method::POST, &checkin).await, (204, None), "{sub}");
    }
    // Again: fine. Not entered: refused.
    assert_eq!(as_player(&app, "sub-a", Method::POST, &checkin).await, (204, None));
    player(&app, "sub-e", "Ed").await;
    assert_eq!(as_player(&app, "sub-e", Method::POST, &checkin).await, (409, Some("not_entered".into())));
    let st: Value = app.web(&TestWeb::player("sub-a")).get(&signup).await.json().await.unwrap();
    assert_eq!(st["checked_in"], true);
    // Withdrawing takes the check-in with it.
    assert_eq!(as_player(&app, "sub-d", Method::DELETE, &signup).await, (204, None));
    let counts = &upcoming_of(&get(&app, "/admin/api/events").await)[0];
    assert_eq!((counts["entrants"].as_i64(), counts["checked_in"].as_i64()), (Some(3), Some(2)));

    // The start comes: Bo is dropped, the bracket is drawn with Ava and Cy.
    series::tick(&app.state, now + 601).await.unwrap();
    let view: Value = reqwest::get(format!("{}/v1/events/{id}", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(view["summary"]["state"], "running", "{view}");
    assert_eq!(view["tags"], json!(["Ava", "Cy"]));
    let seeds: Vec<i64> = sqlx::query_scalar("SELECT seed FROM entrants WHERE event_id = ? ORDER BY seed")
        .bind(id)
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(seeds, vec![0, 1]);
    assert_eq!(as_player(&app, "sub-a", Method::POST, &checkin).await, (409, Some("not_open".into())));
    let actions = audit_actions(&app).await;
    assert!(actions.iter().any(|(a, k, t)| a == "event.checkin_close" && k == "system" && t.as_deref() == Some(&id.to_string())), "{actions:?}");
    assert!(actions.iter().any(|(a, k, _)| a == "event.start" && k == "system"), "{actions:?}");
}

/// An organiser starting an event once check-in has opened drops those who did not check in;
/// a due event with fewer than two checked in is cancelled. An event without check-in
/// (the signed API's) is left alone by the tick.
#[tokio::test]
async fn start_drops_and_too_few_cancels() {
    let app = TestApp::spawn_identity(|_| {}).await;
    for (sub, tag) in [("sub-a", "Ava"), ("sub-b", "Bo"), ("sub-c", "Cy")] {
        player(&app, sub, tag).await;
    }
    let now = now_unix();
    let make = |starts_at: i64| {
        let app = &app;
        async move {
            let (status, ev) = post(app, "/admin/api/events", &json!({"name": "Cup", "starts_at": starts_at, "checkin_mins": 30})).await;
            assert_eq!(status, 201, "{ev}");
            ev["id"].as_i64().unwrap()
        }
    };
    let one = make(now + 600).await;
    let two = make(now + 900).await;
    for id in [one, two] {
        for sub in ["sub-a", "sub-b", "sub-c"] {
            assert_eq!(as_player(&app, sub, Method::POST, &format!("/v1/events/{id}/signup")).await.0, 201);
        }
    }
    for sub in ["sub-a", "sub-b"] {
        assert_eq!(as_player(&app, sub, Method::POST, &format!("/v1/events/{one}/checkin")).await.0, 204);
    }
    assert_eq!(as_player(&app, "sub-c", Method::POST, &format!("/v1/events/{two}/checkin")).await.0, 204);

    let (status, view) = post(&app, &format!("/admin/api/events/{one}/start"), &json!({})).await;
    assert_eq!(status, 200, "{view}");
    assert_eq!(view["tags"], json!(["Ava", "Bo"]));
    let (status, _) = post(&app, &format!("/admin/api/events/{one}/start"), &json!({})).await;
    assert_eq!(status, 409);
    let (status, _) = post(&app, &format!("/admin/api/events/{one}/cancel"), &json!({})).await;
    assert_eq!(status, 409, "a started event is not cancelled");

    // A signed-API event without check-in, already "due".
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, created_at, starts_at)
         VALUES (50, 'Old', 'single_elim', '{}', 'signup', 1, ?)",
    )
    .bind(now - 10)
    .execute(&app.state.db)
    .await
    .unwrap();
    series::tick(&app.state, now + 901).await.unwrap();
    let state = |id: i64| {
        let app = &app;
        async move {
            sqlx::query_scalar::<_, String>("SELECT state FROM events WHERE id = ?")
                .bind(id)
                .fetch_one(&app.state.db)
                .await
                .unwrap()
        }
    };
    assert_eq!(state(two).await, "cancelled");
    assert_eq!(state(50).await, "signup");
    let (status, _) = post(&app, "/admin/api/events/999/start", &json!({})).await;
    assert_eq!(status, 404);
}

/// With the ladder's webhook configured, "signups open" and "check-in open" are queued as
/// Discord posts once each; without one nothing is queued.
#[tokio::test]
async fn signups_and_check_in_are_announced_when_a_channel_is_configured() {
    let dir = tempfile::tempdir().unwrap();
    let hook = dir.path().join("webhook");
    // Nothing listens there: the posts stay queued, which is what is checked.
    std::fs::write(&hook, "http://127.0.0.1:9/api/webhooks/1/x").unwrap();
    let app = TestApp::spawn_identity(|cfg| {
        cfg.allow_test_data = true;
        cfg.ladder = Some(LadderConfig {
            site: "https://melee.test".into(),
            webhook_url_file: Some(hook),
            webhook_url_prefix: "http://127.0.0.1:9/api/webhooks/".into(),
            members_only: false,
            ..LadderConfig::default()
        })
    })
    .await;
    let now = now_unix();
    let (_, ev) = post(&app, "/admin/api/events", &json!({"name": "Cup", "starts_at": now + 3600, "checkin_mins": 30})).await;
    let id = ev["id"].as_i64().unwrap();
    for t in [now, now + 10] {
        series::tick(&app.state, t).await.unwrap();
    }
    series::tick(&app.state, now + 1800).await.unwrap();
    series::tick(&app.state, now + 1810).await.unwrap();
    let posts: Vec<String> = sqlx::query_scalar("SELECT body FROM ladder_posts ORDER BY id")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        posts,
        vec![
            format!("Cup · Signups open · https://melee.test/events/{id}"),
            format!("Cup · Check-in open · https://melee.test/events/{id}"),
        ]
    );

    let quiet = TestApp::spawn_identity(|_| {}).await;
    post(&quiet, "/admin/api/events", &json!({"name": "Cup", "starts_at": now + 3600})).await;
    series::tick(&quiet.state, now + 1800).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(&quiet.state.db).await.unwrap();
    assert_eq!(n, 0);
}

// ---- disputes and game review -------------------------------------------------------------

fn ladder_cfg() -> LadderConfig {
    LadderConfig { members_only: false, ..LadderConfig::default() }
}

/// A ladder set between two new accounts in state `st`, with one game whose two uploaded copies
/// disagree (each stored as a replay file). Returns `(set, a, b)`.
async fn disputed_set(app: &TestApp, st: &str, a_sub: &str, b_sub: &str) -> (i64, i64, i64) {
    let a = player(app, a_sub, &format!("P{a_sub}")).await;
    let b = player(app, b_sub, &format!("P{b_sub}")).await;
    let db = &app.state.db;
    sqlx::query("INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)")
        .execute(db).await.unwrap();
    let set: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b, reason,
                                  created_at, last_activity_at)
         VALUES (1, ?, ?, 'AAAA#1', 'BBBB#2', 3, ?, 1, 0, 'the opponent disputes this upload', 10, 20) RETURNING id",
    )
    .bind(a).bind(b).bind(st)
    .fetch_one(db).await.unwrap();
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let game: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, reason, first_seen_at, stage, char_a,
                                   char_b, winner_side, last_frame, client, replay_sha256, uploaded_a, uploaded_b)
         VALUES (?, 'k1', 2, 'disputed', 'copies disagree', 1, 31, 2, 20, 0, 100, 'gd-rust', ?, 1, 1) RETURNING id",
    )
    .bind(set).bind(&sha_a)
    .fetch_one(db).await.unwrap();
    for (side, acc, sha) in [(0, a, &sha_a), (1, b, &sha_b)] {
        sqlx::query(
            "INSERT INTO ladder_uploads (game_id, set_id, side, account_id, key_id, client_game_no, replay_sha256,
                                         own_uid, opp_uid, opp_code, end_kind, created_at)
             VALUES (?, ?, ?, ?, 1, 2, ?, 'uid', 'uid2', 'CODE#9', 'game', 30)",
        )
        .bind(game).bind(set).bind(side).bind(acc).bind(sha)
        .execute(db).await.unwrap();
        let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{sha}.slp")), format!("replay {side}")).unwrap();
    }
    (set, a, b)
}

/// The replay route serves a copy stored as `.slpz` (compressed on upload, or by `admin replays
/// compress`) as the `.slp` it was, under the same link.
#[tokio::test]
async fn ladder_replay_route_serves_a_slpz_as_the_slp() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (one, _, _) = disputed_set(&app, "disputed", "sub-a", "sub-b").await;
    let slp = replay::testkit::SlpBuilder::new()
        .player(1, 2, replay::PlayerKind::Human)
        .player(2, 20, replay::PlayerKind::Human)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(600, 1, 2, 40.0)
        .frame(600, 2, 0, 0.0)
        .end(2, None)
        .build();
    let path = app.state.cfg.replay_dir.join("ladder").join(one.to_string()).join(format!("{}.slp", "b".repeat(64)));
    std::fs::write(&path, &slp).unwrap();
    autobracket_server::replay_store::compress(&path).unwrap();
    assert!(!path.exists());
    let link = format!("/admin/api/ladder/replays/{one}/{}.slp", "b".repeat(64));
    let res = app.web(&admin()).get(&link).await;
    assert_eq!(res.status(), 200);
    assert!(res.headers()["content-disposition"].to_str().unwrap().ends_with(".slp\""));
    assert_eq!(res.bytes().await.unwrap().to_vec(), slp);
    // The `.slpz` name itself is not a route.
    let z = format!("/admin/api/ladder/replays/{one}/{}.slpz", "b".repeat(64));
    assert_eq!(app.web(&admin()).get(&z).await.status(), 404);
}

/// The disputes list shows both copies of the disputed game with links to each replay and the
/// set's page; an organiser resolves one set to a player and voids another; each is audited.
/// The replay route serves only a stored SHA-256 name.
#[tokio::test]
async fn ladder_disputes_list_both_copies_and_resolve() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (one, _, _) = disputed_set(&app, "disputed", "sub-a", "sub-b").await;
    let (two, _, _) = disputed_set(&app, "disputed", "sub-c", "sub-d").await;
    let (_done, _, _) = disputed_set(&app, "done", "sub-e", "sub-f").await;

    let list = get(&app, "/admin/api/ladder/disputes").await;
    let sets = list["sets"].as_array().unwrap();
    assert_eq!(sets.iter().map(|s| s["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![one, two]);
    let s = &sets[0];
    assert_eq!(s["a"]["name"], "Psub-a");
    assert_eq!(s["b"]["code"], "BBBB#2");
    assert_eq!(s["page"], format!("/ladder/sets/{one}"));
    let g = &s["games"][0];
    assert_eq!(g["state"], "disputed");
    let copies = g["copies"].as_array().unwrap();
    assert_eq!(copies.len(), 2, "{g}");
    assert_eq!((copies[0]["side"].as_str(), copies[1]["side"].as_str()), (Some("a"), Some("b")));
    assert_ne!(copies[0]["sha256"], copies[1]["sha256"]);
    let link = copies[1]["replay"].as_str().unwrap().to_owned();
    assert_eq!(link, format!("/admin/api/ladder/replays/{one}/{}.slp", "b".repeat(64)));
    let res = app.web(&admin()).get(&link).await;
    assert_eq!(res.status(), 200);
    assert!(res.headers()["content-disposition"].to_str().unwrap().starts_with("attachment"));
    assert_eq!(res.text().await.unwrap(), "replay 1");
    for bad in [format!("/admin/api/ladder/replays/{one}/..%2F..%2Fx.slp"), format!("/admin/api/ladder/replays/{one}/{}.slp", "c".repeat(64))] {
        assert_eq!(app.web(&admin()).get(&bad).await.status(), 404, "{bad}");
    }
    assert_eq!(app.web(&admin_no_mfa()).get(&link).await.status(), 403);
    assert_eq!(app.web(&TestWeb::player("sub-a")).get(&link).await.status(), 403);

    for (who, path, body) in [
        (TestWeb::player("sub-a"), format!("/admin/api/ladder/sets/{one}/resolve"), json!({"outcome": "a"})),
        (admin_no_mfa(), format!("/admin/api/ladder/sets/{one}/resolve"), json!({"outcome": "a"})),
        (admin_stale(), "/admin/api/ladder/disputes".to_owned(), Value::Null),
    ] {
        let method = if body.is_null() { Method::GET } else { Method::POST };
        assert_eq!(send(&app, &who, method, &path, Some(&body)).await.0, 403, "{path}");
    }
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{one}/resolve"), &json!({"outcome": "x"})).await.0, 400);
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{one}/resolve"), &json!({"outcome": "a"})).await.0, 204);
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{two}/resolve"), &json!({"outcome": "void"})).await.0, 204);
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{two}/resolve"), &json!({"outcome": "void"})).await.0, 409);
    assert_eq!(post(&app, "/admin/api/ladder/sets/999/resolve", &json!({"outcome": "void"})).await.0, 404);
    let states: Vec<(String, Option<i64>)> = sqlx::query_as("SELECT state, winner FROM ladder_sets WHERE id IN (?, ?) ORDER BY id")
        .bind(one).bind(two).fetch_all(&app.state.db).await.unwrap();
    assert_eq!(states[0].0, "done");
    assert!(states[0].1.is_some());
    assert_eq!(states[1], ("void".to_owned(), None));
    assert!(get(&app, "/admin/api/ladder/disputes").await["sets"].as_array().unwrap().is_empty());
    let resolved = audit_actions(&app).await.into_iter().filter(|(a, k, _)| a == "ladder.set.resolve" && k == "account").count();
    assert_eq!(resolved, 2);
}

/// The bracket review queue on the page: listed, resolved (an award), audited; resolving again
/// is a conflict. Without the ladder the disputes list is empty, not an error.
#[tokio::test]
async fn bracket_review_queue_is_listed_and_resolved() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let p1 = app.player("Ann").await;
    let p2 = app.player("Ben").await;
    let event = app.started_event(bracket::Format::SingleElim, &[&p1, &p2]).await;
    sqlx::query("INSERT INTO queue (event_id, set_id, game_id, reason, state, created_at) VALUES (?, 0, NULL, 'NoShow', 'open', 1)")
        .bind(event).execute(&app.state.db).await.unwrap();
    let items = get(&app, "/admin/api/queue").await;
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["tags"], json!(["Ann", "Ben"]));
    let id = items[0]["id"].as_i64().unwrap();
    for who in [TestWeb::player("sub-p"), admin_no_mfa()] {
        assert_eq!(send(&app, &who, Method::GET, "/admin/api/queue", None).await.0, 403);
        assert_eq!(send(&app, &who, Method::POST, &format!("/admin/api/queue/{id}/resolve"), Some(&json!({"Award": {"slot": 0}}))).await.0, 403);
    }
    assert_eq!(post(&app, &format!("/admin/api/queue/{id}/resolve"), &json!({"Award": {"slot": 2}})).await.0, 400);
    assert_eq!(post(&app, &format!("/admin/api/queue/{id}/resolve"), &json!({"Award": {"slot": 0}})).await.0, 204);
    assert_eq!(post(&app, &format!("/admin/api/queue/{id}/resolve"), &json!({"Award": {"slot": 0}})).await.0, 409);
    assert!(get(&app, "/admin/api/queue").await.as_array().unwrap().is_empty());
    let view: Value = reqwest::get(format!("{}/v1/events/{event}", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(view["summary"]["state"], "complete", "{view}");
    assert!(audit_actions(&app).await.iter().any(|(a, k, t)| a == "queue.resolve" && k == "account" && t.as_deref() == Some(&id.to_string())));
    assert_eq!(get(&app, "/admin/api/ladder/disputes").await, json!({"sets": []}));
}

// ---- seasons, reports, players ------------------------------------------------------------

/// Seasons: listed, a new one started (the old one ends), a bad name refused; audited. Reports:
/// listed with the set's page and closed. Everything refuses a player and an organiser without
/// a second factor.
#[tokio::test]
async fn seasons_and_reports() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let (set, a, _) = disputed_set(&app, "done", "sub-a", "sub-b").await;
    let game: i64 = sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ?").bind(set).fetch_one(&app.state.db).await.unwrap();
    let report: i64 = sqlx::query_scalar("INSERT INTO game_reports (game_id, account_id, created_at) VALUES (?, ?, 5) RETURNING id")
        .bind(game).bind(a).fetch_one(&app.state.db).await.unwrap();
    for (method, path, body) in [
        (Method::GET, "/admin/api/ladder/seasons".to_owned(), Value::Null),
        (Method::POST, "/admin/api/ladder/seasons".to_owned(), json!({"name": "Season 2", "confirm": "Season 2"})),
        (Method::GET, "/admin/api/ladder/reports".to_owned(), Value::Null),
        (Method::POST, format!("/admin/api/ladder/reports/{report}/close"), json!({})),
    ] {
        for who in [TestWeb::player("sub-a"), admin_no_mfa()] {
            assert_eq!(send(&app, &who, method.clone(), &path, Some(&body)).await.0, 403, "{path}");
        }
    }
    let s = get(&app, "/admin/api/ladder/seasons").await;
    assert_eq!(s["seasons"].as_array().unwrap().len(), 1);
    assert_eq!(post(&app, "/admin/api/ladder/seasons", &json!({"name": " ", "confirm": " "})).await.0, 400);
    // Typed confirm: the name must be typed again; a stray click starts nothing.
    for body in [json!({"name": "Season 2"}), json!({"name": "Season 2", "confirm": ""}), json!({"name": "Season 2", "confirm": "Season"})] {
        let (status, v) = post(&app, "/admin/api/ladder/seasons", &body).await;
        assert_eq!(status, 400, "{v}");
        assert!(v.to_string().contains("confirm"), "{v}");
    }
    assert_eq!(get(&app, "/admin/api/ladder/seasons").await["seasons"].as_array().unwrap().len(), 1);
    let (status, made) = post(&app, "/admin/api/ladder/seasons", &json!({"name": "Season 2", "confirm": "Season 2"})).await;
    assert_eq!(status, 201, "{made}");
    let s = get(&app, "/admin/api/ladder/seasons").await;
    assert_eq!(s["seasons"][0]["name"], "Season 2");
    assert!(s["seasons"][0]["ended_at"].is_null());
    assert!(s["seasons"][1]["ended_at"].is_i64());

    let r = get(&app, "/admin/api/ladder/reports").await;
    assert_eq!(r["reports"][0]["id"], report);
    assert_eq!(r["reports"][0]["page"], format!("/ladder/sets/{set}"));
    assert_eq!(post(&app, &format!("/admin/api/ladder/reports/{report}/close"), &json!({})).await.0, 204);
    assert!(get(&app, "/admin/api/ladder/reports").await["reports"].as_array().unwrap().is_empty());
    assert_eq!(post(&app, "/admin/api/ladder/reports/999/close", &json!({})).await.0, 404);
    let actions: Vec<String> = audit_actions(&app).await.into_iter().map(|(a, _, _)| a).collect();
    assert!(actions.contains(&"ladder.season.start".to_owned()) && actions.contains(&"ladder.report.close".to_owned()), "{actions:?}");
}

/// Players: found by tag; an account disabled (then refused everywhere) and enabled again; an
/// organiser cannot disable themself; install keys listed and revoked; a player rekeyed onto a
/// new key, with validation. Each change is audited; a player or an organiser without a second
/// factor is refused.
#[tokio::test]
async fn players_disable_keys_and_rekey() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    let ava = player(&app, "sub-a", "Ava").await;
    player(&app, "sub-b", "Bo").await;
    for (k, pk) in [(1, "1".repeat(64)), (2, "2".repeat(64))] {
        sqlx::query("INSERT INTO ladder_client_keys (id, account_id, public_key, label, created_at) VALUES (?, ?, ?, 'PC', 1)")
            .bind(k).bind(ava).bind(pk).execute(&app.state.db).await.unwrap();
    }
    let paths: Vec<(Method, String, Value)> = vec![
        (Method::GET, "/admin/api/players?q=Ava".into(), Value::Null),
        (Method::POST, format!("/admin/api/accounts/{ava}/disable"), json!({"disabled": true})),
        (Method::GET, format!("/admin/api/accounts/{ava}/keys"), Value::Null),
        (Method::DELETE, format!("/admin/api/accounts/{ava}/keys/1"), Value::Null),
        (Method::POST, "/admin/api/players/key-sub-a/rekey".into(), json!({"new_key": "f".repeat(64), "confirm": "Ava"})),
    ];
    for (method, path, body) in &paths {
        for who in [TestWeb::player("sub-b"), admin_no_mfa(), admin_stale()] {
            assert_eq!(send(&app, &who, method.clone(), path, Some(body)).await.0, 403, "{path}");
        }
    }

    let found = get(&app, "/admin/api/players?q=av").await;
    let accounts = found["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 1, "{found}");
    assert_eq!((accounts[0]["tag"].as_str(), accounts[0]["keys"].as_i64()), (Some("Ava"), Some(2)));
    assert_eq!(get(&app, "/admin/api/players?q=%25").await["accounts"].as_array().unwrap().len(), 0, "% is literal");

    // Disable: the account is refused; enable: back.
    assert_eq!(post(&app, &format!("/admin/api/accounts/{ava}/disable"), &json!({"disabled": true})).await.0, 204);
    assert_eq!(app.web(&TestWeb::player("sub-a")).get("/account/api/ping").await.status(), 403);
    assert_eq!(get(&app, "/admin/api/players?q=Ava").await["accounts"][0]["disabled"], true);
    assert_eq!(post(&app, &format!("/admin/api/accounts/{ava}/disable"), &json!({"disabled": false})).await.0, 204);
    assert_eq!(app.web(&TestWeb::player("sub-a")).get("/account/api/ping").await.status(), 204);
    let me: i64 = sqlx::query_scalar("SELECT id FROM accounts WHERE sub = 'sub-admin'").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(post(&app, &format!("/admin/api/accounts/{me}/disable"), &json!({"disabled": true})).await.0, 409);
    assert_eq!(post(&app, "/admin/api/accounts/9999/disable", &json!({"disabled": true})).await.0, 404);

    // Keys: listed, one revoked, an unknown one is 404.
    let keys = get(&app, &format!("/admin/api/accounts/{ava}/keys")).await;
    assert_eq!(keys["keys"].as_array().unwrap().len(), 2);
    assert_eq!(send(&app, &admin(), Method::DELETE, &format!("/admin/api/accounts/{ava}/keys/1"), None).await.0, 204);
    assert_eq!(send(&app, &admin(), Method::DELETE, &format!("/admin/api/accounts/{ava}/keys/99"), None).await.0, 404);
    let keys = get(&app, &format!("/admin/api/accounts/{ava}/keys")).await;
    assert!(keys["keys"].as_array().unwrap().iter().any(|k| k["id"] == 1 && k["revoked_at"].is_i64()));

    // Rekey: validation, then the move.
    assert_eq!(post(&app, "/admin/api/players/key-sub-a/rekey", &json!({"new_key": "xyz", "confirm": "ava"})).await.0, 400);
    assert_eq!(post(&app, "/admin/api/players/nobody/rekey", &json!({"new_key": "f".repeat(64)})).await.0, 404);
    assert_eq!(post(&app, "/admin/api/players/key-sub-a/rekey", &json!({"new_key": "key-sub-b", "confirm": "Ava"})).await.0, 400);
    // Typed confirm: without the player's tag, or with another, nothing moves.
    for body in [json!({"new_key": "f".repeat(64)}), json!({"new_key": "f".repeat(64), "confirm": ""}), json!({"new_key": "f".repeat(64), "confirm": "Bo"})] {
        let (status, v) = post(&app, "/admin/api/players/key-sub-a/rekey", &body).await;
        assert_eq!(status, 400, "{v}");
        assert!(v.to_string().contains("confirm"), "{v}");
    }
    assert_eq!(post(&app, "/admin/api/players/key-sub-a/rekey", &json!({"new_key": "f".repeat(64), "confirm": "Ava"})).await.0, 204);
    let tag: String = sqlx::query_scalar("SELECT tag FROM players WHERE key = ?").bind("f".repeat(64)).fetch_one(&app.state.db).await.unwrap();
    assert_eq!(tag, "Ava");

    let actions: Vec<(String, String)> = audit_actions(&app).await.into_iter().map(|(a, k, _)| (a, k)).collect();
    for a in ["account.disable", "account.enable", "account.key_revoke", "player.rekey"] {
        assert!(actions.contains(&(a.to_owned(), "account".to_owned())), "{a}: {actions:?}");
    }
}

// ---- ruleset --------------------------------------------------------------------------------

/// The site ruleset: the config's until an organiser sets one; a bad one is refused with the
/// field named; a set one applies to the next event made (one-off and series) without a
/// restart, events already made keep theirs; reset goes back to the config's. Audited; a player
/// and an organiser without a second factor are refused.
#[tokio::test]
async fn ruleset_is_edited_and_applies_to_new_events() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let set = json!({"stocks": 3, "timer_secs": 420, "best_of": 5, "best_of_finals": 5,
        "legal_stages": [31, 32, 3], "banned_characters": [], "allowed_gecko": []});
    for (method, body) in [(Method::GET, None), (Method::POST, Some(&set)), (Method::DELETE, None)] {
        for who in [TestWeb::player("sub-p"), admin_no_mfa(), admin_stale()] {
            assert_eq!(send(&app, &who, method.clone(), "/admin/api/ruleset", body).await.0, 403);
        }
    }
    let r = get(&app, "/admin/api/ruleset").await;
    assert_eq!(r["custom"], false);
    assert_eq!(r["ruleset"], r["default"]);

    let before = post(&app, "/admin/api/events", &json!({"name": "Old", "starts_at": 4_000_000_000i64})).await.1["id"].as_i64().unwrap();
    for (bad, field) in [
        (json!({"best_of": 4}), "best_of"),
        (json!({"stocks": 0}), "stocks"),
        (json!({"legal_stages": []}), "legal_stages"),
        (json!({"stokcs": 3}), "stokcs"),
    ] {
        let (status, v) = post(&app, "/admin/api/ruleset", &bad).await;
        assert_eq!(status, 400, "{bad}");
        assert!(v.to_string().contains(field), "{field}: {v}");
    }
    assert_eq!(post(&app, "/admin/api/ruleset", &set).await.0, 204);
    let r = get(&app, "/admin/api/ruleset").await;
    assert_eq!((r["custom"].as_bool(), r["ruleset"]["best_of"].as_i64()), (Some(true), Some(5)));

    // A new one-off event and a new series event get it; the old event keeps its own.
    let after = post(&app, "/admin/api/events", &json!({"name": "New", "starts_at": 4_000_000_000i64})).await.1["id"].as_i64().unwrap();
    let rules = |id: i64| {
        let db = app.state.db.clone();
        async move {
            let j: String = sqlx::query_scalar("SELECT ruleset_json FROM events WHERE id = ?").bind(id).fetch_one(&db).await.unwrap();
            serde_json::from_str::<Value>(&j).unwrap()
        }
    };
    assert_eq!(rules(after).await["best_of"], 5);
    assert_eq!(rules(after).await["legal_stages"], json!([31, 32, 3]));
    assert_ne!(rules(before).await["best_of"], 5);
    let mut s = weekly();
    s["best_of"] = Value::Null;
    let (status, made) = post(&app, "/admin/api/series", &s).await;
    assert_eq!(status, 201, "{made}");
    let ev: i64 = sqlx::query_scalar("SELECT id FROM events WHERE series_id IS NOT NULL").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(rules(ev).await["best_of"], 5);

    assert_eq!(send(&app, &admin(), Method::DELETE, "/admin/api/ruleset", None).await.0, 204);
    let r = get(&app, "/admin/api/ruleset").await;
    assert_eq!(r["custom"], false);
    let actions: Vec<String> = audit_actions(&app).await.into_iter().map(|(a, _, _)| a).collect();
    assert!(actions.contains(&"ruleset.set".to_owned()) && actions.contains(&"ruleset.reset".to_owned()), "{actions:?}");
}

// ---- deleting series and events -------------------------------------------------------------

/// Deleting a series: its upcoming events nobody entered go; a past event, a live one and an
/// upcoming one with an entrant stay, as one-off events. Audited; refused to a player and an
/// organiser without a second factor.
#[tokio::test]
async fn series_delete_keeps_past_live_and_entered_events() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let (status, made) = post(&app, "/admin/api/series", &weekly()).await;
    assert_eq!(status, 201, "{made}");
    let id = made["id"].as_i64().unwrap();
    let next: i64 = sqlx::query_scalar("SELECT id FROM events WHERE series_id = ?").bind(id).fetch_one(&app.state.db).await.unwrap();
    // Older events of the series: one done, one live, one upcoming with an entrant.
    let db = &app.state.db;
    let mut kept = Vec::new();
    for st in ["complete", "running", "signup"] {
        let ev: i64 = sqlx::query_scalar(
            "INSERT INTO events (name, format, ruleset_json, state, created_at, starts_at, series_id, checkin_mins)
             SELECT name || ' old', format, ruleset_json, ?, created_at, starts_at, series_id, checkin_mins FROM events WHERE id = ?
             RETURNING id",
        )
        .bind(st)
        .bind(next)
        .fetch_one(db)
        .await
        .unwrap();
        kept.push(ev);
    }
    player(&app, "sub-p", "Pat").await;
    sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, 'key-sub-p', 0, 'x')")
        .bind(kept[2])
        .execute(db)
        .await
        .unwrap();

    let path = format!("/admin/api/series/{id}");
    for who in [TestWeb::player("sub-p"), admin_no_mfa(), admin_stale()] {
        assert_eq!(send(&app, &who, Method::DELETE, &path, None).await.0, 403);
    }
    let (status, v) = send(&app, &admin(), Method::DELETE, &path, None).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["events_removed"], 1);
    let left: Vec<(i64, Option<i64>)> = sqlx::query_as("SELECT id, series_id FROM events ORDER BY id").fetch_all(db).await.unwrap();
    assert_eq!(left, kept.iter().map(|k| (*k, None)).collect::<Vec<_>>());
    assert_eq!(get(&app, "/admin/api/series").await["series"].as_array().unwrap().len(), 0);
    assert_eq!(send(&app, &admin(), Method::DELETE, &path, None).await.0, 404);
    // The tick makes nothing more for it.
    series::tick(&app.state, now_unix()).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events").fetch_one(db).await.unwrap();
    assert_eq!(n, 3);
    let actions: Vec<String> = audit_actions(&app).await.into_iter().map(|(a, _, _)| a).collect();
    assert!(actions.contains(&"series.delete".to_owned()), "{actions:?}");
}

/// Deleting an event: a one-off nobody entered, open or cancelled, goes; one with an entrant,
/// one that started and one of a series are refused.
#[tokio::test]
async fn one_off_event_delete() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let now = now_unix();
    let make = |name: &'static str| {
        let app = &app;
        async move {
            let (status, v) = post(app, "/admin/api/events", &json!({"name": name, "starts_at": now + 86_400})).await;
            assert_eq!(status, 201, "{v}");
            v["id"].as_i64().unwrap()
        }
    };
    let empty = make("Empty").await;
    let entered = make("Entered").await;
    let cancelled = make("Cancelled").await;
    let started = make("Started").await;
    player(&app, "sub-p", "Pat").await;
    player(&app, "sub-q", "Quin").await;
    for (ev, key) in [(entered, "key-sub-p"), (started, "key-sub-p"), (started, "key-sub-q")] {
        sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, ?, (SELECT COUNT(*) FROM entrants WHERE event_id = ?), 'x')")
            .bind(ev).bind(key).bind(ev).execute(&app.state.db).await.unwrap();
    }
    assert_eq!(post(&app, &format!("/admin/api/events/{cancelled}/cancel"), &json!({})).await.0, 204);
    assert_eq!(post(&app, &format!("/admin/api/events/{started}/start"), &json!({})).await.0, 200);
    post(&app, "/admin/api/series", &weekly()).await;
    let of_series: i64 = sqlx::query_scalar("SELECT id FROM events WHERE series_id IS NOT NULL").fetch_one(&app.state.db).await.unwrap();

    let del = |id: i64| {
        let app = &app;
        async move { send(app, &admin(), Method::DELETE, &format!("/admin/api/events/{id}"), None).await.0 }
    };
    assert_eq!(send(&app, &TestWeb::player("sub-p"), Method::DELETE, &format!("/admin/api/events/{empty}"), None).await.0, 403);
    assert_eq!(del(entered).await, 409);
    assert_eq!(del(started).await, 409);
    assert_eq!(del(of_series).await, 409);
    assert_eq!(del(empty).await, 204);
    assert_eq!(del(cancelled).await, 204);
    assert_eq!(del(empty).await, 404);
    let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM events ORDER BY id").fetch_all(&app.state.db).await.unwrap();
    assert_eq!(left, vec![entered, started, of_series]);
    let deletes = audit_actions(&app).await.into_iter().filter(|(a, _, _)| a == "event.delete").count();
    assert_eq!(deletes, 2);
}

// ---- staging test data ------------------------------------------------------------------------

/// Row counts of the tables test data touches.
async fn table_counts(app: &TestApp) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    for t in ["accounts", "players", "events", "entrants", "sets", "queue", "event_series", "ladder_links",
        "ladder_client_keys", "ladder_seasons", "ladder_sets", "ladder_games", "ladder_uploads", "ladder_ratings",
        "game_reports", "test_data"] {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {t}")))
            .fetch_one(&app.state.db)
            .await
            .unwrap();
        out.push((t, n));
    }
    out
}

/// Seed test data: every permutation asked for is there, marked; the real account, its player,
/// its event, the open season and its ratings are untouched; nothing reaches Discord; a second
/// seed is refused. Remove (typed "remove") deletes exactly the test rows, including events a
/// test series made since. Both refuse a player and an organiser without a second factor.
#[tokio::test]
async fn test_data_seeds_and_removes_exactly_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let hook = dir.path().join("webhook");
    std::fs::write(&hook, "http://127.0.0.1:9/api/webhooks/1/x").unwrap();
    let app = TestApp::spawn_identity(|cfg| {
        cfg.allow_test_data = true;
        cfg.ladder = Some(LadderConfig {
            site: "https://melee.test".into(),
            webhook_url_file: Some(hook),
            webhook_url_prefix: "http://127.0.0.1:9/api/webhooks/".into(),
            members_only: false,
            ..LadderConfig::default()
        })
    })
    .await;
    let db = &app.state.db;
    // The real site: an owner account with a player, a code, a rating in the open season, and an
    // event of their own.
    let owner = player(&app, "sub-owner", "Owner").await;
    sqlx::query("INSERT OR IGNORE INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)").execute(db).await.unwrap();
    let season1: String = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = 1").fetch_one(db).await.unwrap();
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (?, 'OWNR#1', 1)").bind(owner).execute(db).await.unwrap();
    sqlx::query("INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, rated_at) VALUES (?, 1, 1600, 50, 0.06, 1)")
        .bind(owner).execute(db).await.unwrap();
    let (_, real) = post(&app, "/admin/api/events", &json!({"name": "Real Cup", "starts_at": now_unix() + 86_400})).await;
    let real = real["id"].as_i64().unwrap();
    let posts_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_posts").fetch_one(db).await.unwrap();

    for who in [TestWeb::player("sub-owner"), admin_no_mfa(), admin_stale()] {
        assert_eq!(send(&app, &who, Method::POST, "/admin/api/test-data/seed", Some(&json!({"confirm": "seed"}))).await.0, 403);
        assert_eq!(send(&app, &who, Method::POST, "/admin/api/test-data/remove", Some(&json!({"confirm": "remove"}))).await.0, 403);
        assert_eq!(send(&app, &who, Method::GET, "/admin/api/test-data", None).await.0, 403);
    }
    assert_eq!(get(&app, "/admin/api/test-data").await["present"], false);
    assert_eq!(get(&app, "/admin/api/test-data").await["allowed"], true);
    // (After the refusals above: they made the refused organisers' accounts.)
    let before = table_counts(&app).await;
    // Seed takes a typed confirm, as Remove does.
    for body in [json!({}), json!({"confirm": "yes"})] {
        assert_eq!(post(&app, "/admin/api/test-data/seed", &body).await.0, 400);
    }
    let (status, made) = post(&app, "/admin/api/test-data/seed", &json!({"confirm": "seed"})).await;
    assert_eq!(status, 201, "{made}");
    assert_eq!(made, json!({"accounts": 12, "players": 2, "events": 8, "series": 4, "ladder_sets": 5}));
    assert_eq!(get(&app, "/admin/api/test-data").await["present"], true);
    assert_eq!(post(&app, "/admin/api/test-data/seed", &json!({"confirm": "seed"})).await.0, 409);

    // Events: every state, both formats, Bo3 and Bo5, with and without check-in.
    let evs: Vec<(String, String, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT name, state, format, checkin_mins, json_extract(ruleset_json, '$.best_of') FROM events
         WHERE id IN (SELECT id FROM test_data WHERE kind = 'event') ORDER BY id",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert!(evs.iter().all(|e| e.0.starts_with("Test ")), "{evs:?}");
    for st in ["signup", "running", "complete", "cancelled"] {
        assert!(evs.iter().any(|e| e.1 == st), "{st}: {evs:?}");
    }
    for f in ["single_elim", "double_elim"] {
        assert!(evs.iter().any(|e| e.2 == f), "{f}");
    }
    assert!(evs.iter().any(|e| e.4 == 3) && evs.iter().any(|e| e.4 == 5));
    assert!(evs.iter().any(|e| e.3.is_some()) && evs.iter().any(|e| e.3.is_none()));
    let checkin_open = get(&app, "/admin/api/events").await["upcoming"]
        .as_array().unwrap().iter().any(|e| e["name"] == "Test Check-in" && e["checked_in"] == 4);
    assert!(checkin_open);
    // Series: each cadence and a paused one.
    let series: Vec<(String, Option<i64>)> = sqlx::query_as("SELECT cadence, paused_at FROM event_series ORDER BY id").fetch_all(db).await.unwrap();
    for c in ["daily", "weekly", "monthly"] {
        assert!(series.iter().any(|s| s.0 == c), "{c}");
    }
    assert!(series.iter().any(|s| s.1.is_some()));
    // Players: "Test 01" on; client-only ones; install keys; a disabled account.
    let found = get(&app, "/admin/api/players?q=Test").await;
    let accounts = found["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 12, "{found}");
    assert!(accounts.iter().any(|a| a["disabled"] == true));
    assert!(accounts.iter().any(|a| a["keys"].as_i64().unwrap() > 0));
    assert_eq!(found["players"].as_array().unwrap().len(), 2);
    // Disputes (a disputed set, a held one, a desync), review items, a report.
    let d = get(&app, "/admin/api/ladder/disputes").await;
    let sets = d["sets"].as_array().unwrap();
    assert_eq!(sets.len(), 3, "{d}");
    let games: Vec<&Value> = sets.iter().flat_map(|s| s["games"].as_array().unwrap()).collect();
    assert!(games.iter().any(|g| g["held"] == true));
    assert!(games.iter().any(|g| g["end"] == "desync"));
    assert!(games.iter().any(|g| g["copies"].as_array().unwrap().len() == 2 && g["state"] == "disputed"));
    let lone: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE state = 'pending' AND held = 0 AND uploaded_a + uploaded_b = 1")
        .fetch_one(db).await.unwrap();
    assert_eq!(lone, 1);
    assert_eq!(get(&app, "/admin/api/queue").await.as_array().unwrap().len(), 2);
    assert_eq!(get(&app, "/admin/api/ladder/reports").await["reports"].as_array().unwrap().len(), 1);
    // The real season stays the open one, its standings as they were; the test season is over.
    let open: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM ladder_seasons WHERE ended_at IS NULL").fetch_all(db).await.unwrap();
    assert_eq!(open, vec![(1, season1)]);
    let rated: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = 1").fetch_all(db).await.unwrap();
    assert_eq!(rated, vec![owner]);

    // Organisers act on it; the series tick makes the test series' events; nothing is posted.
    let disputed = sets.iter().find(|s| s["state"] == "disputed").unwrap()["id"].as_i64().unwrap();
    assert_eq!(post(&app, &format!("/admin/api/ladder/sets/{disputed}/resolve"), &json!({"outcome": "a"})).await.0, 204);
    let item = get(&app, "/admin/api/queue").await[0]["id"].as_i64().unwrap();
    assert_eq!(post(&app, &format!("/admin/api/queue/{item}/resolve"), &json!({"Award": {"slot": 0}})).await.0, 204);
    for t in [now_unix(), now_unix() + 3600, now_unix() + 40 * 60] {
        series::tick(&app.state, t).await.unwrap();
    }
    let made_by_series: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE series_id IS NOT NULL").fetch_one(db).await.unwrap();
    assert_eq!(made_by_series, 3, "the three running test series each made an event");
    // The only post is the real event's own "Signups open".
    let posts: Vec<String> = sqlx::query_scalar("SELECT body FROM ladder_posts WHERE id > ? ORDER BY id")
        .bind(posts_before)
        .fetch_all(db)
        .await
        .unwrap();
    assert_eq!(posts, vec![format!("Real Cup · Signups open · https://melee.test/events/{real}")], "test data never reaches Discord");
    let rated: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = 1").fetch_all(db).await.unwrap();
    assert_eq!(rated, vec![owner]);

    // Remove: typed confirm, then exactly the test rows go.
    for body in [json!({}), json!({"confirm": ""}), json!({"confirm": "yes"})] {
        assert_eq!(post(&app, "/admin/api/test-data/remove", &body).await.0, 400);
    }
    let (status, gone) = post(&app, "/admin/api/test-data/remove", &json!({"confirm": "remove"})).await;
    assert_eq!(status, 200, "{gone}");
    assert_eq!(gone["accounts"], 12);
    assert_eq!(table_counts(&app).await, before);
    let tag: String = sqlx::query_scalar("SELECT tag FROM players WHERE account_id = ?").bind(owner).fetch_one(db).await.unwrap();
    assert_eq!(tag, "Owner");
    let name: String = sqlx::query_scalar("SELECT name FROM events WHERE id = ?").bind(real).fetch_one(db).await.unwrap();
    assert_eq!(name, "Real Cup");
    assert_eq!(get(&app, "/admin/api/test-data").await["present"], false);
    let actions: Vec<String> = audit_actions(&app).await.into_iter().map(|(a, _, _)| a).collect();
    assert!(actions.contains(&"testdata.seed".to_owned()) && actions.contains(&"testdata.remove".to_owned()));
    // And it can be seeded again.
    assert_eq!(post(&app, "/admin/api/test-data/seed", &json!({"confirm": "seed"})).await.0, 201);
}

/// The signed routes behind `autobracket admin test-data seed|remove`.
#[tokio::test]
async fn test_data_over_the_signed_api() {
    let app = TestApp::spawn(|cfg| {
        cfg.allow_test_data = true;
        cfg.ladder = Some(ladder_cfg());
    })
    .await;
    let to = app.as_to();
    let res = to.post_json("/v1/admin/test-data/seed", &json!({})).await;
    assert_eq!(res.status(), 201);
    assert_eq!(to.post_json("/v1/admin/test-data/seed", &json!({})).await.status(), 409);
    let res = to.post_json("/v1/admin/test-data/remove", &json!({})).await;
    assert_eq!(res.status(), 200);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM test_data").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(left, 0);
    let unsigned = reqwest::Client::new().post(format!("{}/v1/admin/test-data/seed", app.url)).send().await.unwrap();
    assert_eq!(unsigned.status(), 401);
}

/// Security audit M2: a server without `allow_test_data` (the default, production) refuses Seed
/// on both paths, and the organiser page is told so.
#[tokio::test]
async fn test_data_is_refused_unless_the_server_allows_it() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(ladder_cfg())).await;
    assert!(!app.state.cfg.allow_test_data);
    assert_eq!(get(&app, "/admin/api/test-data").await["allowed"], false);
    let (status, body) = post(&app, "/admin/api/test-data/seed", &json!({"confirm": "seed"})).await;
    assert_eq!((status, &body["code"]), (403, &json!("test_data_off")), "{body}");
    let res = app.as_to().post_json("/v1/admin/test-data/seed", &json!({})).await;
    assert_eq!(res.status(), 403);
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM test_data").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(made, 0);
}
