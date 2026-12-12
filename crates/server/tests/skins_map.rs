//! The render map, the approved list and the rule's effect on them.

#[path = "common/skins_kit.rs"]
mod kit;

use kit::*;
use serde_json::{json, Value};

async fn get_json(app: &autobracket_server::testkit::TestApp, path: &str) -> (reqwest::header::HeaderMap, Value) {
    let r = reqwest::get(format!("{}{path}", app.url)).await.unwrap();
    assert_eq!(r.status(), 200, "{path}");
    let h = r.headers().clone();
    (h, r.json().await.unwrap())
}

async fn map(app: &autobracket_server::testkit::TestApp, set: i64, n: i64) -> Value {
    get_json(app, &format!("/ladder/api/skins/map?set={set}&game={n}")).await.1
}

/// Account a (port 1, Falco) wore SHA and account b (port 2, Fox) wore SHA2, both reported and
/// ingested; returns (set, a, b, game id).
async fn played(app: &autobracket_server::testkit::TestApp) -> (i64, i64, i64, i64) {
    let (set, a, b) = active_set(app).await;
    let mut ra = body(set, 1, 1, SHA);
    ra["character"] = json!(20);
    ra["skin"]["nucleus_file"] = json!(1);
    assert_eq!(report(app, "sub-1", ra).await.status(), 204);
    let mut rb = body(set, 1, 2, SHA2);
    rb["skin"]["nucleus_file"] = json!(2);
    assert_eq!(report(app, "sub-2", rb).await.status(), 204);
    // The skins' own character and colour (a client reports the colour it shows).
    sqlx::query("UPDATE skins SET character = 20 WHERE sha256 = ?").bind(SHA).execute(&app.state.db).await.unwrap();
    sqlx::query("UPDATE skins SET character = 2 WHERE sha256 = ?").bind(SHA2).execute(&app.state.db).await.unwrap();
    let game = ingest_game(app, 1).await;
    (set, a, b, game)
}

#[tokio::test]
async fn map_shape_matches_overview() {
    let app = app().await;
    let (set, a, _b, game) = played(&app).await;
    approve(&app, SHA).await;
    skin_public(&app, a, true).await;
    let (h, m) = get_json(&app, &format!("/ladder/api/skins/map?game_id={game}")).await;
    assert_eq!(h["cache-control"], "public, max-age=30");
    assert_eq!(
        m,
        json!({"v": 1, "ports": [{
            "port": 1, "character": 20, "colour": 0, "nucleus_mod": 12816, "nucleus_file": 1,
            "sha256": SHA, "partner_file": null, "partner_sha256": null, "why": "player"
        }]}),
        "the pending skin of the other port and a retail port are absent"
    );
    // By set and game number: the same document.
    assert_eq!(map(&app, set, 1).await, m);
    // The shape holds no account data.
    let text = m.to_string();
    assert!(!text.contains("account") && !text.contains("TEST#") && !text.contains("sub-"), "{text}");
}

#[tokio::test]
async fn skin_public_off_hides_the_players_skin_but_not_the_default() {
    let app = app().await;
    let (set, a, _b, _game) = played(&app).await;
    approve(&app, SHA).await;
    // skin_public defaults Off: nothing is shown.
    assert_eq!(map(&app, set, 1).await["ports"], json!([]));
    skin_public(&app, a, true).await;
    assert_eq!(map(&app, set, 1).await["ports"][0]["why"], "player");
    skin_public(&app, a, false).await;
    // An admin default for Falco colour 0 applies even with the setting Off.
    sqlx::query("INSERT INTO skins (skin_key, sha256, nucleus_mod, nucleus_file, character, colour, title, author, page_url, state, created_at, updated_at)
                 VALUES (?, ?, 5, 6, 20, 0, 'D', 'x', 'https://x.example/', 'approved', 1, 1)")
        .bind(SHA3)
        .bind(SHA3)
        .execute(&app.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO skin_defaults (character, colour, skin_id, set_by, set_at) SELECT 20, 0, id, 0, 1 FROM skins WHERE sha256 = ?")
        .bind(SHA3)
        .execute(&app.state.db)
        .await
        .unwrap();
    let m = map(&app, set, 1).await;
    assert_eq!((m["ports"][0]["why"].as_str(), m["ports"][0]["sha256"].as_str()), (Some("default"), Some(SHA3)));
    assert_eq!(m["ports"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn map_live_stays_retail_until_verified() {
    let app = app().await;
    let (set, a, _) = active_set(&app).await;
    let mut ra = body(set, 1, 1, SHA);
    ra["character"] = json!(20);
    assert_eq!(report(&app, "sub-1", ra).await.status(), 204);
    sqlx::query("UPDATE skins SET character = 20 WHERE sha256 = ?").bind(SHA).execute(&app.state.db).await.unwrap();
    approve(&app, SHA).await;
    skin_public(&app, a, true).await;
    // The game is not ingested: no proven port owner yet.
    let m = map(&app, set, 1).await;
    assert_eq!(m["ports"], json!([]));
    // A game nobody reported for: an empty map.
    assert_eq!(map(&app, set, 2).await, json!({"v": 1, "ports": []}));
    // Once ingested, only the verified report counts: here it was port 1 = TEST#001 = account a.
    ingest_game(&app, 1).await;
    assert_eq!(map(&app, set, 1).await["ports"][0]["port"], 1);
}

#[tokio::test]
async fn a_skin_of_another_character_is_ignored() {
    let app = app().await;
    let (set, a, _b, _game) = played(&app).await;
    approve(&app, SHA).await;
    skin_public(&app, a, true).await;
    sqlx::query("UPDATE skins SET character = 5 WHERE sha256 = ?").bind(SHA).execute(&app.state.db).await.unwrap();
    assert_eq!(map(&app, set, 1).await["ports"], json!([]), "a Bowser skin on a Falco port");
}

#[tokio::test]
async fn rejecting_after_approval_hides_everywhere() {
    let app = app().await;
    let (set, a, _b, game) = played(&app).await;
    approve(&app, SHA).await;
    skin_public(&app, a, true).await;
    let (_, list) = get_json(&app, "/ladder/api/skins/approved").await;
    assert_eq!(list["skins"].as_array().unwrap().len(), 1);
    assert_eq!(map(&app, set, 1).await["ports"].as_array().unwrap().len(), 1);
    let shown = {
        let mut conn = app.state.db.acquire().await.unwrap();
        autobracket_server::skins::rules::for_game_id(&mut conn, game).await.unwrap().unwrap()
    };
    let j = autobracket_server::skins::routes::skin_json(&shown[0].shown, false);
    assert_eq!(j["title"], "Jessie");
    // The admin rejects it.
    sqlx::query("UPDATE skins SET state = 'rejected' WHERE sha256 = ?").bind(SHA).execute(&app.state.db).await.unwrap();
    assert_eq!(map(&app, set, 1).await["ports"], json!([]));
    let (_, list) = get_json(&app, "/ladder/api/skins/approved").await;
    assert_eq!(list["skins"], json!([]));
    let shown = {
        let mut conn = app.state.db.acquire().await.unwrap();
        autobracket_server::skins::rules::for_game_id(&mut conn, game).await.unwrap().unwrap()
    };
    assert_eq!(autobracket_server::skins::routes::skin_json(&shown[0].shown, false), Value::Null);
}

#[tokio::test]
async fn approved_list_has_no_account_data() {
    let app = app().await;
    played(&app).await;
    approve(&app, SHA).await;
    let (h, list) = get_json(&app, "/ladder/api/skins/approved").await;
    assert_eq!(h["cache-control"], "public, max-age=300");
    assert_eq!(list["v"], 1);
    assert_eq!(list["list_version"], 0);
    let mut keys: Vec<&str> = list["skins"][0].as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "author", "character", "colour", "nucleus_file", "nucleus_mod", "page_url", "partner_file",
            "partner_sha256", "seed", "sha256", "title"
        ]
    );
    assert_eq!(list["skins"][0]["seed"], false);
}

#[tokio::test]
async fn map_needs_a_game() {
    let app = app().await;
    let r = reqwest::get(format!("{}/ladder/api/skins/map", app.url)).await.unwrap();
    assert_eq!(r.status(), 400);
    let r = reqwest::get(format!("{}/ladder/api/skins/map?set=999&game=1", app.url)).await.unwrap();
    assert_eq!(r.status(), 404);
    let r = reqwest::get(format!("{}/ladder/api/skins/map?game_id=999", app.url)).await.unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn skin_public_roundtrip() {
    use autobracket_server::testkit::TestWeb;
    let app = app().await;
    let me = app.web(&TestWeb::player("a"));
    let get = || async { me.get("/account/api/settings").await.json::<Value>().await.unwrap() };
    assert_eq!(get().await["skin_public"], false, "Off until the player turns it on");
    assert_eq!(me.post_json("/account/api/settings", &json!({"skin_public": true})).await.status(), 204);
    let v = get().await;
    assert_eq!(v["skin_public"], true);
    assert_eq!(v["recaps_public"], true, "no other setting moved");
    // It is its own setting: turning another one off leaves it alone.
    assert_eq!(me.post_json("/account/api/settings", &json!({"recaps_public": false})).await.status(), 204);
    assert_eq!(get().await["skin_public"], true);
    assert_eq!(me.post_json("/account/api/settings", &json!({"skin_public": false})).await.status(), 204);
    assert_eq!(get().await["skin_public"], false);
    assert_eq!(get().await["recaps_public"], false);
}

#[tokio::test]
async fn skin_public_setting_gates_the_map_end_to_end() {
    use autobracket_server::testkit::TestWeb;
    let app = app().await;
    let (set, _a, _b, _game) = played(&app).await;
    approve(&app, SHA).await;
    assert_eq!(map(&app, set, 1).await["ports"], json!([]));
    // sub-1 is account a; turning the setting on through the API shows the skin.
    let me = app.web(&TestWeb::player("sub-1"));
    assert_eq!(me.post_json("/account/api/settings", &json!({"skin_public": true})).await.status(), 204);
    assert_eq!(map(&app, set, 1).await["ports"][0]["why"], "player");
    assert_eq!(me.post_json("/account/api/settings", &json!({"skin_public": false})).await.status(), 204);
    assert_eq!(map(&app, set, 1).await["ports"], json!([]), "nothing cached per game");
}

#[tokio::test]
async fn live_map_leaves_out_a_port_two_accounts_claim() {
    let app = app().await;
    let (set, a, b) = active_set(&app).await;
    for (sub, sha) in [("sub-1", SHA), ("sub-2", SHA2)] {
        let mut r = body(set, 1, 1, sha);
        r["character"] = json!(20);
        assert_eq!(report(&app, sub, r).await.status(), 204);
    }
    sqlx::query("UPDATE skins SET character = 20").execute(&app.state.db).await.unwrap();
    approve(&app, SHA).await;
    approve(&app, SHA2).await;
    skin_public(&app, a, true).await;
    skin_public(&app, b, true).await;
    assert_eq!(map(&app, set, 1).await["ports"], json!([]), "two claims: nothing shown before ingest");
    // After ingest the owner of port 1 (TEST#001 = account a) wins.
    ingest_game(&app, 1).await;
    let m = map(&app, set, 1).await;
    assert_eq!(m["ports"].as_array().unwrap().len(), 1);
    assert_eq!(m["ports"][0]["sha256"], SHA);
}

#[tokio::test]
async fn opponents_report_never_shows_on_live_map() {
    let app = app().await;
    let (set, a, b) = active_set(&app).await;
    skin_public(&app, a, false).await;
    skin_public(&app, b, true).await;
    assert_eq!(report(&app, "sub-2", body(set, 1, 1, SHA)).await.status(), 204);
    approve(&app, SHA).await;
    assert_eq!(map(&app, set, 1).await["ports"], json!([]));
    ingest_game(&app, 1).await;
    assert_eq!(map(&app, set, 1).await["ports"], json!([]));
}

#[tokio::test]
async fn wrong_game_number_never_selects_another_games_map() {
    let app = app().await;
    let (set, a, _) = active_set(&app).await;
    skin_public(&app, a, true).await;
    let mut wrong = body(set, 1, 1, SHA);
    wrong["game_no"] = json!(2);
    assert_eq!(report(&app, "sub-1", wrong.clone()).await.status(), 204);
    approve(&app, SHA).await;
    let first = ingest_game(&app, 1).await;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0, "ingest rejects the mismatched number");
    // The same lie arriving after ingest is rejected too.
    assert_eq!(report(&app, "sub-1", wrong).await.status(), 204);
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_reports").fetch_one(&app.state.db).await.unwrap();
    assert_eq!(n, 0, "late reports cannot relabel a stored game");
    assert_eq!(report(&app, "sub-1", body(set, 1, 1, SHA)).await.status(), 204);
    ingest_game(&app, 2).await;
    assert_eq!(map(&app, set, 1).await["ports"][0]["sha256"], SHA);
    assert_eq!(map(&app, set, 2).await["ports"], json!([]));
    // Even a legacy bad link cannot override the canonical game-number lookup.
    sqlx::query("INSERT INTO skin_reports (account_id, set_id, game_no, game_key, port, skin_id, game_id, verified, created_at) SELECT account_id, set_id, 2, game_key, port, skin_id, ?, 1, 1 FROM skin_reports WHERE game_id = ?")
        .bind(first).bind(first).execute(&app.state.db).await.unwrap();
    assert_eq!(map(&app, set, 2).await["ports"], json!([]));
}
