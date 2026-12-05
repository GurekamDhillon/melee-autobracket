//! Stream overlays (OBS browser sources): the scorebug, the swing pop-up and the recap, each a
//! page addressed by a player's account id, and the small JSON they poll. Synthetic data only.

use autobracket_server::ladder::{LadderConfig, OneSided};
use autobracket_server::recap;
use autobracket_server::testkit::TestApp;
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::SqlitePool;

#[path = "common/copy_rule.rs"]
mod copy_rule;

const KINDS: [&str; 3] = ["scorebug", "swing", "recap"];

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, one_sided: OneSided::Accept, ..LadderConfig::default() })
    })
    .await
}

/// A linked ladder player named `tag`, with a made-up connect code and a rating of `rating`.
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
    let now = autobracket_server::db::now_unix();
    sqlx::query(
        "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
         VALUES (?, 1, ?, 60, 0.06, 5, 3, 2, ?)",
    )
    .bind(id)
    .bind(rating)
    .bind(now)
    .execute(db)
    .await
    .unwrap();
    id
}

/// A set a vs b in `state` with the given score (a's wins first).
async fn set(db: &SqlitePool, a: i64, b: i64, state: &str, wins: (i64, i64)) -> i64 {
    let winner = (state == "done").then_some(if wins.0 > wins.1 { a } else { b });
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, ?, ?, ?, ?, NULL, 1, 1, NULL) RETURNING id",
    )
    .bind(a)
    .bind(b)
    .bind(state)
    .bind(wins.0)
    .bind(wins.1)
    .bind(winner)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game of `set` (a on port 1, b on port 2) won by side `winner_side`.
async fn game(db: &SqlitePool, set: i64, no: i64, winner_side: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
             damage_a, damage_b, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, 20, 2, ?, 1, 0, 3600, 'test', 'x', 40, 90, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{no}"))
    .bind(no)
    .bind(winner_side)
    .fetch_one(db)
    .await
    .unwrap()
}

/// Port 1's win%: 50% until frame 10, 20% from frame 70 (a stock taken by port 2), 90% at the end.
const SERIES: &str = r#"{"lower_port":1,"points":[[0,0.5],[10,0.5],[70,0.2],[120,0.9]]}"#;

fn sw(by_port: u8, kind: &str, delta: f32) -> String {
    format!(r#"{{"from_frame":10,"to_frame":70,"by_port":{by_port},"kind":"{kind}","delta":{delta}}}"#)
}

/// The win% analysis of `game`, finished at `at`, with `swings`.
async fn analysed(db: &SqlitePool, game: i64, swings: &str, at: i64) {
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, series_json, swings_json, at) VALUES (?, 'done', ?, ?, ?)",
    )
    .bind(game)
    .bind(SERIES)
    .bind(swings)
    .bind(at)
    .execute(db)
    .await
    .unwrap();
}

async fn rate(db: &SqlitePool, set: i64, acc: i64, before: f64, after: f64) {
    sqlx::query(
        "INSERT INTO ladder_rating_history
             (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
         VALUES (?, 1, ?, ?, 80, ?, 78, 1)",
    )
    .bind(acc)
    .bind(set)
    .bind(before)
    .bind(after)
    .execute(db)
    .await
    .unwrap();
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new().get(format!("{}{path}", app.url)).send().await.unwrap()
}

async fn json(app: &TestApp, path: &str) -> Value {
    let res = get(app, path).await;
    assert_eq!(res.status(), StatusCode::OK, "{path}");
    res.json().await.unwrap()
}

/// Marks `account` removed the way the identity hooks do: its `sub` tombstoned.
async fn anonymise(db: &SqlitePool, account: i64) {
    let sub: String = sqlx::query_scalar("SELECT sub FROM accounts WHERE id = ?").bind(account).fetch_one(db).await.unwrap();
    sqlx::query("INSERT INTO account_tombstones (sub_sha256, removed_at) VALUES (?, 1)")
        .bind(autobracket_server::identity::sha256_hex(&sub))
        .execute(db)
        .await
        .unwrap();
}

#[tokio::test]
async fn overlay_pages_serve_with_transparent_body_and_csp() {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let app = app().await;
    let a = player(&app.state.db, "a", "Player One", "TEST#001", 1912.0).await;
    for kind in KINDS {
        let path = format!("/overlay/{a}/{kind}");
        let res = get(&app, &path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_eq!(res.headers()["x-content-type-options"], "nosniff");
        let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
        let page = res.text().await.unwrap();
        assert!(!page.contains('\r'), "{kind}: no CR in the page");
        for (tag, directive) in [("script", "script-src"), ("style", "style-src")] {
            let open = format!("<{tag}>");
            assert_eq!(page.matches(&open).count(), 1, "{kind}: one <{tag}>");
            let inner = page.split(&open).nth(1).unwrap().split(&format!("</{tag}>")).next().unwrap();
            let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inner.as_bytes()));
            assert!(csp.contains(&format!("{directive} 'sha256-{hash}'")), "{kind}: {tag} pinned: {csp}");
        }
        for directive in ["default-src 'none'", "img-src data:", "connect-src 'self'", "font-src 'self'"] {
            assert!(csp.contains(directive), "{kind}: {directive} in {csp}");
        }
        assert!(!csp.contains("unsafe"), "{kind}: {csp}");
        // A browser source: OBS frames nothing, but the page must not be framed by anyone else.
        assert!(csp.contains("frame-ancestors 'none'"), "{kind}: {csp}");
        // Transparent, a fixed 1920×1080 design, scalable with ?scale=.
        let style = page.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
        assert!(style.contains("background: transparent"), "{kind}: transparent background");
        assert!(style.contains("width: 1920px") && style.contains("height: 1080px"), "{kind}: 1920×1080");
        assert!(page.contains("data-overlay=\"") && page.contains("scale"), "{kind}");
        // No navigation, no buttons, no links: a browser source is looked at, not used.
        let body = page.split("<body").nth(1).unwrap();
        for gone in ["<nav", "<button", "<a ", "<header", "<footer", "<form"] {
            assert!(!body.contains(gone), "{kind}: {gone} in the overlay");
        }
        assert!(page.contains("/ladder/api/overlay/"), "{kind}: polls the overlay API");
        // The copy rule: labels and numbers only.
        assert_eq!(copy_rule::prose_in(&page), Vec::<String>::new(), "{kind}");
        assert!(!page.to_lowercase().contains("wrapped"), "{kind}");
    }
    // Every overlay as assembled, whether or not a route serves it.
    let overlays = autobracket_server::routes::assembled_overlays();
    assert_eq!(overlays.iter().map(|o| o.0).collect::<Vec<_>>(), ["overlay-recap", "overlay-scorebug", "overlay-swing"]);
    for (name, html) in overlays {
        assert_eq!(copy_rule::prose_in(&html), Vec::<String>::new(), "{name}");
        assert!(!html.to_lowercase().contains("wrapped"), "{name}");
    }
    // Live win% during a game is release 2: no route for it.
    assert_eq!(get(&app, &format!("/overlay/{a}/winprob")).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn overlay_api_reports_current_set_and_latest_swing() {
    let app = app().await;
    let db = &app.state.db;
    let a = player(db, "a", "Player One", "TEST#001", 1912.0).await;
    let b = player(db, "b", "Player Two", "TEST#002", 1874.0).await;

    // Nothing played yet.
    let v = json(&app, &format!("/ladder/api/overlay/{a}")).await;
    assert_eq!(v["account_id"], a);
    assert!(v["set"].is_null() && v["swing"].is_null() && v["recap"].is_null(), "{v}");

    // A set in progress, a 1–0: port 2 (b) took a stock worth 30% in game 1.
    let s = set(db, a, b, "active", (1, 0)).await;
    let g1 = game(db, s, 1, 0).await;
    analysed(db, g1, &format!("[{},{}]", sw(1, "hit", 0.1), sw(2, "stock", 0.3)), 50).await;

    let v = json(&app, &format!("/ladder/api/overlay/{a}")).await;
    let set_ = &v["set"];
    assert_eq!(set_["id"], s);
    assert_eq!(set_["state"], "active");
    assert_eq!(set_["best_of"], 3);
    assert_eq!(set_["wins"], serde_json::json!([1, 0]));
    assert_eq!(set_["me"]["name"], "Player One");
    assert_eq!(set_["me"]["account_id"], a);
    assert_eq!(set_["opponent"]["name"], "Player Two");
    assert_eq!(set_["me"]["rating"].as_f64().unwrap().round(), 1912.0);
    assert_eq!(set_["opponent"]["rating"].as_f64().unwrap().round(), 1874.0);
    let swing = &v["swing"];
    assert_eq!(swing["game_no"], 1);
    assert_eq!(swing["by_me"], false);
    assert_eq!(swing["name"], "Player Two");
    assert_eq!(swing["kind"], "stock");
    assert!((swing["delta"].as_f64().unwrap() - 0.3).abs() < 1e-6, "{swing}");
    // The maker's win% before and after: port 2 went from 50% to 80%.
    assert!((swing["from"].as_f64().unwrap() - 0.5).abs() < 1e-6, "{swing}");
    assert!((swing["to"].as_f64().unwrap() - 0.8).abs() < 1e-6, "{swing}");
    let first_id = swing["id"].as_str().unwrap().to_owned();
    assert!(v["recap"].is_null());

    // The other side sees the same set and swing from their seat.
    let w = json(&app, &format!("/ladder/api/overlay/{b}")).await;
    assert_eq!(w["set"]["wins"], serde_json::json!([0, 1]));
    assert_eq!(w["set"]["me"]["name"], "Player Two");
    assert_eq!(w["swing"]["by_me"], true);
    assert_eq!(w["swing"]["id"], first_id.as_str());

    // Game 2's analysis lands with only small swings (under 0.15): the latest swing stays.
    let g2 = game(db, s, 2, 1).await;
    analysed(db, g2, &format!("[{}]", sw(1, "hit", 0.12)), 60).await;
    let v = json(&app, &format!("/ladder/api/overlay/{a}")).await;
    assert_eq!(v["swing"]["id"], first_id.as_str());
    assert_eq!(v["set"]["wins"], serde_json::json!([1, 0]));

    // Game 3 has a big one by a: a new swing id.
    let g3 = game(db, s, 3, 0).await;
    analysed(db, g3, &format!("[{},{}]", sw(1, "stock", 0.25), sw(2, "hit", 0.2)), 70).await;
    let v = json(&app, &format!("/ladder/api/overlay/{a}")).await;
    assert_eq!(v["swing"]["game_no"], 3);
    assert_eq!(v["swing"]["by_me"], true);
    assert_ne!(v["swing"]["id"], first_id.as_str());

    // The set ends and is rated; the recaps are built: the overlay names the recap by set and
    // version, never by its share id (a recap link is its owner's alone).
    sqlx::query("UPDATE ladder_sets SET state = 'done', wins_a = 2, wins_b = 1, winner = ?, ended_at = 2 WHERE id = ?")
        .bind(a)
        .bind(s)
        .execute(db)
        .await
        .unwrap();
    rate(db, s, a, 1900.0, 1912.0).await;
    rate(db, s, b, 1886.0, 1874.0).await;
    let mut c = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut c, s, 100).await.unwrap();
    drop(c);
    let (share, version): (String, i64) =
        sqlx::query_as("SELECT share_id, version FROM recaps WHERE subject_id = ? AND account_id = ?")
            .bind(s)
            .bind(a)
            .fetch_one(db)
            .await
            .unwrap();
    let res = get(&app, &format!("/ladder/api/overlay/{a}")).await;
    let text = res.text().await.unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["set"]["state"], "done");
    assert_eq!(v["set"]["wins"], serde_json::json!([2, 1]));
    assert_eq!(v["recap"]["set_id"], s);
    assert_eq!(v["recap"]["version"], version);
    assert!(v["recap"]["id"].is_string());
    // Never a connect code or a recap link.
    for secret in [share.as_str(), "TEST#001", "TEST#002", "share_id", "code"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // The recap overlay's data: the panels and cards of a's recap, the names, no share id.
    let res = get(&app, &format!("/ladder/api/overlay/{a}/recap")).await;
    assert_eq!(res.status(), StatusCode::OK);
    let text = res.text().await.unwrap();
    let r: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(r["set_id"], s);
    assert_eq!(r["version"], version);
    assert_eq!(r["viewer"], a);
    assert_eq!(r["names"][b.to_string()], "Player Two");
    assert_eq!(r["panels"][0]["kind"], "result");
    assert_eq!(r["cards"][0]["type"], "result");
    for secret in [share.as_str(), "TEST#001", "share_id"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }

    // A new set starts: the scorebug moves to it and the finished set's recap stays named until
    // the next one finishes (the page hides it on its own).
    let s2 = set(db, b, a, "active", (0, 0)).await;
    let v = json(&app, &format!("/ladder/api/overlay/{a}")).await;
    assert_eq!(v["set"]["id"], s2);
    assert_eq!(v["set"]["wins"], serde_json::json!([0, 0]));
    assert_eq!(v["set"]["opponent"]["name"], "Player Two");
    assert!(v["swing"].is_null(), "a swing belongs to the current set: {v}");
}

#[tokio::test]
async fn overlay_api_404_for_unknown_account() {
    let app = app().await;
    let a = player(&app.state.db, "a", "Player One", "TEST#001", 1500.0).await;
    // An account with no ladder link is not a ladder player.
    let lone: i64 = sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES ('c', 1, 1) RETURNING id")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    for id in [999, lone] {
        for path in [
            format!("/ladder/api/overlay/{id}"),
            format!("/ladder/api/overlay/{id}/recap"),
            format!("/overlay/{id}/scorebug"),
            format!("/overlay/{id}/swing"),
            format!("/overlay/{id}/recap"),
        ] {
            assert_eq!(get(&app, &path).await.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
    // A player with no finished set has no recap to show.
    assert_eq!(get(&app, &format!("/ladder/api/overlay/{a}/recap")).await.status(), StatusCode::NOT_FOUND);
    for path in ["/ladder/api/overlay/x", "/overlay/x/scorebug", "/ladder/api/overlay/-1"] {
        assert!(get(&app, path).await.status().is_client_error(), "{path}");
    }

    // Without a ladder configured, nothing here exists.
    let off = TestApp::spawn(|_| {}).await;
    assert_eq!(get(&off, &format!("/overlay/{a}/scorebug")).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(get(&off, &format!("/ladder/api/overlay/{a}")).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn overlay_api_hides_players_who_are_anonymised() {
    let app = app().await;
    let db = &app.state.db;
    let a = player(db, "a", "Player One", "TEST#001", 1912.0).await;
    let b = player(db, "b", "Player Two", "TEST#002", 1874.0).await;
    let s = set(db, a, b, "done", (2, 0)).await;
    let g1 = game(db, s, 1, 0).await;
    analysed(db, g1, &format!("[{}]", sw(1, "stock", 0.3)), 50).await;
    game(db, s, 2, 0).await;
    rate(db, s, a, 1900.0, 1912.0).await;
    rate(db, s, b, 1886.0, 1874.0).await;
    let mut c = db.acquire().await.unwrap();
    recap::build_set_recaps(&mut c, s, 100).await.unwrap();
    drop(c);
    assert_eq!(json(&app, &format!("/ladder/api/overlay/{b}")).await["set"]["opponent"]["name"], "Player One");

    anonymise(db, a).await;

    // Their own overlays are gone, as if they never played.
    for path in [
        format!("/ladder/api/overlay/{a}"),
        format!("/ladder/api/overlay/{a}/recap"),
        format!("/overlay/{a}/scorebug"),
        format!("/overlay/{a}/swing"),
        format!("/overlay/{a}/recap"),
    ] {
        assert_eq!(get(&app, &path).await.status(), StatusCode::NOT_FOUND, "{path}");
    }
    // On their opponent's overlays they render anonymised, as on a public recap.
    let text = get(&app, &format!("/ladder/api/overlay/{b}")).await.text().await.unwrap();
    assert!(!text.contains("Player One"), "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["set"]["opponent"]["name"], format!("player {a}"));
    assert_eq!(v["swing"]["name"], format!("player {a}"));
    let text = get(&app, &format!("/ladder/api/overlay/{b}/recap")).await.text().await.unwrap();
    assert!(!text.contains("Player One"), "{text}");
    // The public recap follows the same rule.
    let share: String = sqlx::query_scalar("SELECT share_id FROM recaps WHERE subject_id = ? AND account_id = ?")
        .bind(s)
        .bind(b)
        .fetch_one(db)
        .await
        .unwrap();
    let text = get(&app, &format!("/ladder/api/recaps/{share}")).await.text().await.unwrap();
    assert!(!text.contains("Player One"), "{text}");
}
