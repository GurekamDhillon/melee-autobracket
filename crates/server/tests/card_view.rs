//! One card's page facts (`/cards/api/view/...`): canonical addresses only, each kind's fields,
//! copies owned for a holder alone, and the recap opt-out hiding a moment's source and clip.
//! Synthetic rows, never real games.

use autobracket_server::card_view::{parse_key, view_path};
use autobracket_server::ladder::LadderConfig;
use autobracket_server::packs::CardKind;
use autobracket_server::testkit::{TestApp, TestWeb};
use serde_json::{json, Value};
use sqlx::SqlitePool;

#[path = "common/copy_rule.rs"]
mod copy_rule;

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
    })
    .await
}

/// Season 1 (now) with accounts 1..=4 (`s1`..`s4`, tags `P1`..`P4`), account n rated 2000 − 10n
/// (so account n ranks n); season 2 (not started); a done set 1 of season 1 between 1 and 2 whose
/// game 2 (Falcon vs Fox on stage 31) holds moment `MOMENT` of account 1 (side 0, frame 5, knee),
/// granted, with its clip queued.
async fn seed(db: &SqlitePool) {
    // The ladder's tick may have opened season 1 already.
    sqlx::query(
        "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)
         ON CONFLICT (id) DO UPDATE SET name = 'Season 1', started_at = 1",
    )
    .execute(db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO ladder_seasons (id, name, started_at) VALUES (2, 'Season 2', 4000000000)")
        .execute(db)
        .await
        .unwrap();
    for id in 1..=4_i64 {
        sqlx::query("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES (?, ?, 1, 1)")
            .bind(id)
            .bind(format!("s{id}"))
            .execute(db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(format!("k{id}"))
            .bind(format!("P{id}"))
            .bind(id)
            .execute(db)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
             VALUES (?, 1, ?, 60, 0.06, 20, 10, 10, strftime('%s','now'))",
        )
        .bind(id)
        .bind(2000.0 - 10.0 * id as f64)
        .execute(db)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, created_at, last_activity_at, ended_at)
         VALUES (1, 1, 1, 2, 'A#1', 'B#2', 3, 'done', 2, 0, 1, 1, 1, 1)",
    )
    .execute(db)
    .await
    .unwrap();
    for n in 1..=2_i64 {
        sqlx::query(
            "INSERT INTO ladder_games (id, set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, last_frame, client, replay_sha256) VALUES (?, 1, ?, ?, 'counted', 1, 31, 0, 2, 3600, 'test', 'x')",
        )
        .bind(n)
        .bind(format!("g{n}"))
        .bind(n)
        .execute(db)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO card_moments (id, game_id, side, account_id, season_id, frame, move, value, kill, created_at,
             svg_ready, granted) VALUES (?, 2, 0, 1, 1, 5, 'knee', 120, 1, 1, 1, 1)",
    )
    .bind(MOMENT)
    .execute(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO clip_jobs (id, job_kind, ref_id, prio, card_account, season_id, game_id, side, event_frame, from_frame,
             to_frame, state, created_at, updated_at) VALUES (?, 'card', ?, 2, 1, 1, 2, 0, 5, 0, 100, 'queued', 1, 1)",
    )
    .bind(MOMENT)
    .bind(MOMENT)
    .execute(db)
    .await
    .unwrap();
}

const MOMENT: i64 = 17;

/// `holder` holds `count` copies of the card `(kind, card_account, season 1, card_ref)`.
async fn hold(db: &SqlitePool, holder: i64, kind: &str, account: i64, card_ref: &str, count: i64, rarity: &str, foil: bool) {
    sqlx::query(
        "INSERT INTO card_collection (account_id, card_kind, card_account, season_id, card_ref, count, rarity,
             foil, first_at, last_at) VALUES (?, ?, ?, 1, ?, ?, ?, ?, 1, 1)",
    )
    .bind(holder)
    .bind(kind)
    .bind(account)
    .bind(card_ref)
    .bind(count)
    .bind(rarity)
    .bind(foil)
    .execute(db)
    .await
    .unwrap();
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap()
}

async fn view(app: &TestApp, path: &str) -> Value {
    let res = get(app, path).await;
    assert_eq!(res.status(), 200, "{path}");
    res.json().await.unwrap()
}

fn hdr<'a>(res: &'a reqwest::Response, name: &str) -> &'a str {
    res.headers().get(name).map_or("", |v| v.to_str().unwrap())
}

#[test]
fn view_paths_and_keys_round_trip() {
    assert_eq!(view_path(CardKind::Move, 3, 2, "fox/shine/fx"), "/cards/view/move/3/2/fox/shine/fx");
    assert_eq!(view_path(CardKind::Move, 3, 2, "any/laser"), "/cards/view/move/3/2/any/laser");
    assert_eq!(view_path(CardKind::Whiff, 3, 2, "fox/laser"), "/cards/view/whiff/3/2/fox/laser");
    assert_eq!(view_path(CardKind::Player, 3, 2, ""), "/cards/view/player/3/2");
    assert_eq!(view_path(CardKind::Moment, 3, 2, "17"), "/cards/view/moment/3/2/17");
    assert_eq!(view_path(CardKind::Move, 3, 2, "a b/c?#%"), "/cards/view/move/3/2/a%20b/c%3F%23%25");

    // [RF 1] Only the one canonical spelling of a key.
    assert_eq!(parse_key("player", ""), Some((CardKind::Player, String::new())));
    assert_eq!(parse_key("move", "fox/shine"), Some((CardKind::Move, "fox/shine".to_owned())));
    assert_eq!(parse_key("move", "fox/shine/fx"), Some((CardKind::Move, "fox/shine/fx".to_owned())));
    assert_eq!(parse_key("move", "fox/shine/bare"), Some((CardKind::Move, "fox/shine/bare".to_owned())));
    assert_eq!(parse_key("whiff", "any/laser").map(|k| k.0), Some(CardKind::Whiff));
    assert_eq!(parse_key("moment", "17"), Some((CardKind::Moment, "17".to_owned())));
    for (kind, r) in [
        ("player", "x"),
        ("player", "17"),
        ("move", ""),
        ("move", "fox/../x"),
        ("move", "../fox/shine"),
        ("move", "fox/shine/fx/x"),
        ("move", "fox/shine/full"),
        ("move", "fox/shine/"),
        ("move", "fox//shine"),
        ("move", "/fox/shine"),
        ("move", "fox"),
        ("move", "fox/nope"),
        ("move", "nobody/shine"),
        ("move", "Fox/shine"),
        ("move", "17"),
        ("whiff", "fox/laser/x/y"),
        ("moment", "017"),
        ("moment", "0"),
        ("moment", "+17"),
        ("moment", "-17"),
        ("moment", "17x"),
        ("moment", "17/x"),
        ("moment", ""),
        ("moment", "fox/shine"),
        ("moment", "1234567890123456789"),
        ("bogus", ""),
        ("Moment", "17"),
    ] {
        assert_eq!(parse_key(kind, r), None, "{kind} {r}");
    }
}

#[tokio::test]
async fn a_moment_page_answers_only_under_its_own_key() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "move", 1, "fox/shine", 1, "rare", false).await;
    let m = MOMENT;
    assert_eq!(view(&app, &format!("/cards/api/view/moment/1/1/{m}")).await["ref"], m.to_string());
    assert_eq!(view(&app, "/cards/api/view/move/1/1/fox/shine").await["name"], "P1");
    // [RF 1] Never moment 17 or a move card under another player's or season's key, nor at any
    // other spelling of the address.
    for p in [
        format!("/cards/api/view/moment/2/1/{m}"),
        format!("/cards/api/view/moment/3/1/{m}"),
        format!("/cards/api/view/moment/1/2/{m}"),
        format!("/cards/api/view/moment/1/1/{m}/x"),
        format!("/cards/api/view/moment/1/1/0{m}"),
        format!("/cards/api/view/moment/1/1/+{m}"),
        format!("/cards/api/view/moment/1/1/{m}x"),
        format!("/cards/api/view/moment/01/1/{m}"),
        format!("/cards/api/view/moment/1/01/{m}"),
        format!("/cards/api/view/moment/x/1/{m}"),
        "/cards/api/view/moment/1/1/99999999999999999999".to_owned(),
        "/cards/api/view/moment/1/1".to_owned(),
        format!("/cards/api/view/move/1/1/{m}"),
        format!("/cards/api/view/player/1/1/{m}"),
        format!("/cards/api/view/bogus/1/1/{m}"),
        "/cards/api/view/bogus/1/1".to_owned(),
        "/cards/api/view/move/2/1/fox/shine".to_owned(),
        "/cards/api/view/move/1/2/fox/shine".to_owned(),
        "/cards/api/view/whiff/1/1/fox/shine".to_owned(),
        "/cards/api/view/move/1/1/fox/shine/fx/x".to_owned(),
        "/cards/api/view/move/1/1/fox/shine/full".to_owned(),
        "/cards/api/view/move/1/1/fox/shine/".to_owned(),
        // (A bare `..` is resolved by the client before it is sent; encoded, it reaches the server.)
        "/cards/api/view/move/1/1/fox/%2E%2E/shine".to_owned(),
        "/cards/api/view/move/1/1/fox/%2e%2e/%2e%2e/1/1/fox/shine".to_owned(),
    ] {
        let res = get(&app, &p).await;
        assert_eq!(res.status(), 404, "{p}");
        assert!(!hdr(&res, "cache-control").contains("public"), "{p}");
    }
}

#[tokio::test]
async fn each_kind_reports_its_fields() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "move", 1, "fox/shine", 1, "rare", false).await;
    hold(db, 4, "move", 1, "fox/shine", 1, "ultra", false).await;
    hold(db, 2, "move", 1, "fox/shine", 1, "common", true).await;
    hold(db, 3, "whiff", 1, "any/laser", 1, "common", false).await;

    let p = view(&app, "/cards/api/view/player/1/1").await;
    assert_eq!((&p["kind"], &p["account"], &p["season"], &p["ref"]), (&json!("player"), &json!(1), &json!(1), &json!("")));
    assert_eq!(p["view"], "/cards/view/player/1/1");
    assert_eq!(p["face"], "/cards/1/1.png");
    assert_eq!(p["name"], "P1");
    assert_eq!(p["player"]["rank"], 1);
    assert!(p["player"]["rating"].is_number(), "{p}");
    assert!(p["rarity"].is_string() && p["foil"].is_boolean(), "{p}");
    assert_eq!((&p["season_no"], &p["season_name"]), (&json!(1), &json!("Season 1")));
    assert_eq!((&p["fighter"], &p["move"], &p["title"]), (&Value::Null, &Value::Null, &Value::Null));
    assert_eq!(p["source"], Value::Null);
    assert_eq!(p["owned"], Value::Null);
    assert_eq!(p["clip"], json!({"state": "none", "url": null}));

    let mv = view(&app, "/cards/api/view/move/1/1/fox/shine").await;
    assert_eq!((&mv["kind"], &mv["ref"]), (&json!("move"), &json!("fox/shine")));
    assert_eq!(mv["rarity"], "ultra", "the best held copy");
    assert_eq!(mv["foil"], true, "any held copy is foil");
    assert_eq!((&mv["fighter"], &mv["move"]), (&json!("fox"), &json!("shine")));
    assert!(mv["title"].is_string(), "{mv}");
    assert_eq!(mv["face"], "/cards/move/1/1/fox/shine.png");
    assert_eq!(mv["view"], "/cards/view/move/1/1/fox/shine");
    assert_eq!((&mv["source"], &mv["player"]), (&Value::Null, &Value::Null));
    assert_eq!(mv["clip"], json!({"state": "none", "url": null}), "move cards get no clip");

    let any = view(&app, "/cards/api/view/whiff/1/1/any/laser").await;
    assert_eq!((&any["kind"], &any["fighter"], &any["move"]), (&json!("whiff"), &Value::Null, &json!("laser")));
    assert_eq!(any["rarity"], "common");

    let mo = view(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!((&mo["kind"], &mo["rarity"], &mo["foil"]), (&json!("moment"), &json!("secret"), &json!(false)));
    assert_eq!((&mo["fighter"], &mo["move"], &mo["title"]), (&json!("falcon"), &json!("knee"), &Value::Null));
    assert_eq!(mo["face"], format!("/cards/moment/{MOMENT}.png"));
    assert_eq!(mo["view"], format!("/cards/view/moment/1/1/{MOMENT}"));
    assert_eq!(mo["clip"], json!({"state": "queued", "url": null}));
    let src = &mo["source"];
    assert_eq!((&src["set"], &src["game_no"], &src["stage"], &src["frame"]), (&json!(1), &json!(2), &json!(31), &json!(5)));
    assert_eq!(src["opponent"], json!({"account": 2, "name": "P2"}));
    assert_eq!(src["recap"], Value::Null, "no recap built");

    // A rendering job is still just queued to a viewer; a built recap is linked.
    sqlx::query("UPDATE clip_jobs SET state = 'rendering', claimed_at = 1").execute(db).await.unwrap();
    sqlx::query(
        "INSERT INTO recaps (share_id, scope, subject_id, account_id, version, cards_json, created_at, updated_at)
         VALUES ('r1', 'set', 1, 1, 1, '[]', 1, 1)",
    )
    .execute(db)
    .await
    .unwrap();
    let mo = view(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!(mo["clip"], json!({"state": "queued", "url": null}));
    assert_eq!(mo["source"]["recap"], "/ladder/sets/1/recap");
    sqlx::query("UPDATE clip_jobs SET state = 'ready', file = '17-x.mp4', sha256 = 'x'").execute(db).await.unwrap();
    let mo = view(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!(mo["clip"], json!({"state": "ready", "url": format!("/cards/clip/{MOMENT}.mp4")}));
    sqlx::query("UPDATE clip_jobs SET state = 'none', file = NULL, reason = 'not_exact'").execute(db).await.unwrap();
    let mo = view(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!(mo["clip"], json!({"state": "none", "url": null}));
    sqlx::query("DELETE FROM clip_jobs").execute(db).await.unwrap();
    let mo = view(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!(mo["clip"], json!({"state": "none", "url": null}), "no job yet");

    // A moment no pack gave out and nobody holds is not a card yet.
    sqlx::query("UPDATE card_moments SET granted = 0").execute(db).await.unwrap();
    assert_eq!(get(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await.status(), 404);
    hold(db, 3, "moment", 1, &MOMENT.to_string(), 1, "secret", false).await;
    assert_eq!(get(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await.status(), 200);
}

#[tokio::test]
async fn owned_shows_only_to_a_holder() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "move", 1, "fox/shine", 2, "rare", false).await;
    hold(db, 3, "player", 1, "", 1, "ultra", false).await;
    let holder = app.web(&TestWeb::player("s3"));
    let other = app.web(&TestWeb::player("s4"));

    for (path, n) in [("/cards/api/view/move/1/1/fox/shine", 2), ("/cards/api/view/player/1/1", 1)] {
        let res = holder.get(path).await;
        assert_eq!(res.status(), 200);
        assert_eq!(hdr(&res, "cache-control"), "no-store");
        assert_eq!(hdr(&res, "vary"), "Cookie");
        assert_eq!(res.json::<Value>().await.unwrap()["owned"], n, "{path}");

        let res = other.get(path).await;
        assert_eq!(hdr(&res, "cache-control"), "no-store");
        assert_eq!(res.json::<Value>().await.unwrap()["owned"], Value::Null, "{path}");

        let res = get(&app, path).await;
        assert_eq!(hdr(&res, "vary"), "Cookie");
        assert!(!hdr(&res, "cache-control").contains("no-store"), "{path}");
        assert_eq!(res.json::<Value>().await.unwrap()["owned"], Value::Null, "{path}");
    }
    // The holder's copies of one card say nothing of another card of the same player.
    let res = holder.get("/cards/api/view/moment/1/1/17").await;
    assert_eq!(res.json::<Value>().await.unwrap()["owned"], Value::Null);
}

#[tokio::test]
async fn an_opt_out_hides_source_and_clip_from_outsiders() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    sqlx::query("UPDATE clip_jobs SET state = 'ready', file = '17-x.mp4', sha256 = 'x'").execute(db).await.unwrap();
    let path = format!("/cards/api/view/moment/1/1/{MOMENT}");
    let ready = json!({"state": "ready", "url": format!("/cards/clip/{MOMENT}.mp4")});
    let (a, b, c) = (app.web(&TestWeb::player("s1")), app.web(&TestWeb::player("s2")), app.web(&TestWeb::player("s3")));

    let before = view(&app, &path).await;
    assert_eq!(before["clip"], ready);
    assert_eq!(before["source"]["set"], 1);

    // [RF 2] b turns public recaps off after the clip is ready.
    sqlx::query("UPDATE accounts SET recaps_public = 0 WHERE id = 2").execute(db).await.unwrap();
    let signed_out = get(&app, &path).await;
    assert!(!hdr(&signed_out, "cache-control").contains("public"));
    let outsiders = [signed_out.json::<Value>().await.unwrap(), c.get(&path).await.json::<Value>().await.unwrap()];
    for v in &outsiders {
        assert_eq!(v["source"], Value::Null, "{v}");
        assert_eq!(v["clip"], json!({"state": "none", "url": null}), "{v}");
        // The card itself stays public.
        assert_eq!((&v["kind"], &v["fighter"]), (&json!("moment"), &json!("falcon")));
    }
    for p in [&a, &b] {
        let res = p.get(&path).await;
        assert_eq!(hdr(&res, "cache-control"), "no-store");
        let v: Value = res.json().await.unwrap();
        assert_eq!(v["clip"], ready);
        assert_eq!(v["source"]["set"], 1);
        assert_eq!(v["source"]["frame"], 5);
    }
}

#[tokio::test]
async fn an_unheld_move_card_and_an_anonymised_player_are_404() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "move", 1, "fox/shine", 1, "rare", false).await;
    assert_eq!(get(&app, "/cards/api/view/move/1/1/fox/shine").await.status(), 200);
    assert_eq!(get(&app, "/cards/api/view/move/1/1/falcon/knee").await.status(), 404, "nobody holds it");
    assert_eq!(get(&app, "/cards/api/view/move/1/1/fox/shine/fx").await.status(), 404, "another variant");
    assert_eq!(get(&app, "/cards/api/view/player/9/1").await.status(), 404, "no such account");
    assert_eq!(get(&app, "/cards/api/view/player/1/2").await.status(), 404, "no rating that season");
    assert_eq!(get(&app, "/cards/api/view/player/1/9").await.status(), 404, "no such season");

    let sha = autobracket_server::identity::sha256_hex("s1");
    sqlx::query("INSERT INTO account_tombstones (sub_sha256, removed_at) VALUES (?, 1)").bind(sha).execute(db).await.unwrap();
    for p in [
        "/cards/api/view/player/1/1".to_owned(),
        "/cards/api/view/move/1/1/fox/shine".to_owned(),
        format!("/cards/api/view/moment/1/1/{MOMENT}"),
    ] {
        assert_eq!(get(&app, &p).await.status(), 404, "{p}");
    }
}

#[tokio::test]
async fn card_view_routes_are_off_without_the_ladder() {
    let app = TestApp::spawn(|_| {}).await;
    for p in ["/cards/api/view/player/1/1", "/cards/api/view/move/1/1/fox/shine"] {
        assert_eq!(get(&app, p).await.status(), 404, "{p}");
    }
}

#[tokio::test]
async fn collection_and_open_carry_the_view_address() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "player", 1, "", 1, "ultra", false).await;
    hold(db, 3, "move", 2, "fox/shine/fx", 1, "rare", false).await;
    hold(db, 3, "moment", 1, &MOMENT.to_string(), 1, "secret", false).await;
    let me = app.web(&TestWeb::player("s3"));
    let col: Value = me.get("/ladder/api/collection").await.json().await.unwrap();
    let mut views: Vec<String> =
        col["cards"].as_array().unwrap().iter().map(|c| c["view"].as_str().unwrap().to_owned()).collect();
    views.sort();
    let mut want = vec![
        view_path(CardKind::Player, 1, 1, ""),
        view_path(CardKind::Move, 2, 1, "fox/shine/fx"),
        view_path(CardKind::Moment, 1, 1, &MOMENT.to_string()),
    ];
    want.sort();
    assert_eq!(views, want);
    // Each address answers through the API.
    for v in &views {
        let api = v.replacen("/cards/view/", "/cards/api/view/", 1);
        assert_eq!(get(&app, &api).await.status(), 200, "{api}");
    }
}

/// [RF 2] A signed-out answer for a moment card is revalidated every time (`no-cache`), so a late
/// opt-out reaches an outsider at once; other kinds keep their plain answer.
#[tokio::test]
async fn a_signed_out_moment_answer_is_never_served_stale() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    hold(db, 3, "move", 1, "fox/shine", 1, "rare", false).await;
    let res = get(&app, &format!("/cards/api/view/moment/1/1/{MOMENT}")).await;
    assert_eq!(res.status(), 200);
    assert_eq!(hdr(&res, "cache-control"), "no-cache");
    assert_eq!(hdr(&res, "vary"), "Cookie");
    let res = get(&app, "/cards/api/view/move/1/1/fox/shine").await;
    assert_eq!(hdr(&res, "cache-control"), "");
    // Signed in stays no-store.
    let me = app.web(&TestWeb::player("s3"));
    assert_eq!(hdr(&me.get(&format!("/cards/api/view/moment/1/1/{MOMENT}")).await, "cache-control"), "no-store");
}

/// A pack's opening answer carries each card's page address too.
#[tokio::test]
async fn an_opened_pack_carries_the_view_address() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    let contents = json!([
        {"account": 1, "season": 1, "rarity": "secret", "foil": true},
        {"account": 2, "season": 1, "rarity": "rare", "foil": false, "kind": "move", "card_ref": "fox/shine/fx"},
        {"account": 1, "season": 1, "rarity": "secret", "foil": false, "kind": "moment", "card_ref": MOMENT.to_string()},
    ]);
    sqlx::query(
        "INSERT INTO pack_grants (id, account_id, kind, source_id, granted_at, contents_json)
         VALUES (5, 3, 'collection', 1, 1, ?)",
    )
    .bind(contents.to_string())
    .execute(db)
    .await
    .unwrap();
    let me = app.web(&TestWeb::player("s3"));
    let res = me.request(reqwest::Method::POST, "/ladder/api/packs/5/open", &[]).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let opened: Value = res.json().await.unwrap();
    let views: Vec<&Value> = opened["cards"].as_array().unwrap().iter().map(|c| &c["view"]).collect();
    assert_eq!(
        views,
        [
            &json!(view_path(CardKind::Player, 1, 1, "")),
            &json!(view_path(CardKind::Move, 2, 1, "fox/shine/fx")),
            &json!(view_path(CardKind::Moment, 1, 1, &MOMENT.to_string())),
        ]
    );
}

// ---- the page --------------------------------------------------------------------------------

/// The assembled card page (`/cards/view/...`), as `assembled_pages` has it.
fn card_page() -> String {
    autobracket_server::routes::assembled_pages().into_iter().find(|p| p.0 == "card").expect("a card page").1
}

const CARD_JS: &str = include_str!("../assets/pages/card.js");

/// [RF 3] The card page: served for any well-formed key under the pack opener's policy plus
/// `media-src 'self'` (the clip), 404 for a malformed one; no other page may play media.
#[tokio::test]
async fn the_card_page_is_served_with_its_policy() {
    let app = app().await;
    for path in [
        "/cards/view/moment/3/2/17",
        "/cards/view/player/3/2",
        "/cards/view/move/3/2/fox/shine/fx",
        "/cards/view/whiff/3/2/any/laser",
    ] {
        let res = get(&app, path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert!(hdr(&res, "content-type").starts_with("text/html"), "{path}");
        let csp = hdr(&res, "content-security-policy").to_owned();
        for want in [
            "media-src 'self'",
            "script-src 'self' 'wasm-unsafe-eval'",
            "img-src data: https://cdn.discordapp.com 'self' blob:",
            "connect-src 'self'",
            "frame-ancestors 'none'",
        ] {
            assert!(csp.contains(want), "{path}: {want} in {csp}");
        }
        assert!(!csp.contains("frame-ancestors 'self'"), "{path}: never framed: {csp}");
        assert!(res.text().await.unwrap().contains("id=\"cv-stage\""), "{path}");
    }
    for bad in [
        "/cards/view/move/3/2/fox/%2E%2E/x",
        "/cards/view/move/3/2/fox/shine/fx/x",
        "/cards/view/moment/3/2/017",
        "/cards/view/moment/3/2",
        "/cards/view/player/3/2/x",
        "/cards/view/bogus/3/2",
        "/cards/view/player/03/2",
        "/cards/view/player/x/2",
    ] {
        assert_eq!(get(&app, bad).await.status(), 404, "{bad}");
    }
    // (The ladder page plays its featured highlights strip, so it has media-src too: highlights tests.)
    for other in ["/players", "/packs"] {
        let res = get(&app, other).await;
        assert_eq!(res.status(), 200, "{other}");
        assert!(!hdr(&res, "content-security-policy").contains("media-src"), "{other}");
    }
    // Off without the ladder.
    let off = TestApp::spawn(|_| {}).await;
    assert_eq!(get(&off, "/cards/view/player/3/2").await.status(), 404);
}

/// The card page is labels and numbers: no prose, the clip's two states, the empty
/// "what it means" slot, and a clip that plays muted, inline, by itself.
#[tokio::test]
async fn the_card_page_carries_no_prose() {
    let page = card_page();
    assert_eq!(copy_rule::prose_in(&page), Vec::<String>::new());
    let app = app().await;
    let served = get(&app, "/cards/view/moment/1/1/17").await.text().await.unwrap();
    assert_eq!(copy_rule::prose_in(&served), Vec::<String>::new());
    for needle in ["Unmute", "Clip coming", "id=\"cv-means\"", "id=\"cv-stage\"", "/cards/api/view", "/pack/b/card-view.js"] {
        assert!(page.contains(needle), "{needle}");
    }
    for needle in ["muted", "playsinline", "autoplay", "loop", "requireFace: true", ".muted = false", "if (still()) v.setAttribute(\"controls\", \"\");"] {
        assert!(CARD_JS.contains(needle), "{needle}");
    }
}

#[test]
fn the_means_lines_are_empty_stubs() {
    assert!(CARD_JS.contains("const MEANS = {player: \"\", move: \"\", whiff: \"\", moment: \"\"};"));
}

/// The page names a fighter by the catalog's key (`falcon`): its table lists the catalog's keys
/// in the catalog's order (the external character ids `AB.charName` takes).
#[test]
fn the_card_page_knows_the_catalog_fighters() {
    let line = CARD_JS.lines().find(|l| l.contains("const FIGHTERS = [")).expect("a fighter table");
    let want: Vec<String> = autobracket_server::movecards::CHARACTERS.iter().map(|c| format!("\"{c}\"")).collect();
    assert!(line.contains(&want.join(", ")), "{line}");
}

#[tokio::test]
async fn a_ready_clip_of_a_changed_moment_is_not_shown() {
    let app = app().await;
    let db = &app.state.db;
    seed(db).await;
    let dir = app.state.cfg.replay_dir.join("ladder-clips");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{MOMENT}-x.mp4")), b"a clip").unwrap();
    sqlx::query("UPDATE clip_jobs SET state = 'ready', file = ?, sha256 = 'x'")
        .bind(format!("{MOMENT}-x.mp4"))
        .execute(db)
        .await
        .unwrap();
    let path = format!("/cards/api/view/moment/1/1/{MOMENT}");
    let clip = format!("/cards/clip/{MOMENT}.mp4");
    assert_eq!(view(&app, &path).await["clip"], json!({"state": "ready", "url": clip}));
    assert_eq!(get(&app, &clip).await.status(), 200);

    // The moment moves before the sweep re-queues its job: the old render is never shown as it.
    sqlx::query("UPDATE card_moments SET frame = frame + 1 WHERE id = ?").bind(MOMENT).execute(db).await.unwrap();
    let res = get(&app, &clip).await;
    assert_eq!(res.status(), 404);
    assert_eq!(hdr(&res, "cache-control"), "no-store");
    assert_eq!(view(&app, &path).await["clip"], json!({"state": "queued", "url": null}));
}
