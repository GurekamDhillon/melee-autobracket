//! Card faces (`/cards/{account}/{season}.png`): drawn on the server like the site's trading
//! card, cached with an ETag, 404 without an art pack. The pack here is generated: solid-colour
//! squares, never real art.

use std::path::{Path, PathBuf};

use autobracket_server::art::ArtConfig;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use reqwest::header;
use sqlx::SqlitePool;

/// A solid-colour PNG, `size` square.
fn swatch(rgb: [u8; 3], size: u32) -> Vec<u8> {
    let mut p = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    p.fill(tiny_skia::Color::from_rgba8(rgb[0], rgb[1], rgb[2], 255));
    p.encode_png().expect("png")
}

/// A synthetic pack: internal id 1 (Fox's folder), costume 0, a green portrait.
pub fn test_pack(dir: &Path) {
    let d = dir.join("1").join("0");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("css.png"), swatch([40, 220, 60], 64)).unwrap();
    std::fs::write(d.join("stock.png"), swatch([40, 220, 60], 8)).unwrap();
    std::fs::write(dir.join("manifest.json"), r#"{"version":1,"chars":{"1":{"costumes":[0]}}}"#).unwrap();
}

async fn app(art: Option<PathBuf>) -> TestApp {
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = art.map(|dir| ArtConfig { dir });
    })
    .await
}

/// Season 1 with twelve rated accounts (account n rated 2000 − 10n, so account n ranks n once
/// established), each with Fox (external 2) as main.
async fn seed(db: &SqlitePool) {
    // The ladder's tick may have opened season 1 already.
    sqlx::query(
        "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)
         ON CONFLICT (id) DO UPDATE SET name = 'Season 1', started_at = 1",
    )
        .execute(db)
        .await
        .unwrap();
    for id in 1..=12_i64 {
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
         VALUES (1, 1, 1, 12, 'A#1', 'B#2', 3, 'done', 2, 0, 1, 1, 1, 1)",
    )
    .execute(db)
    .await
    .unwrap();
    for (n, side) in [(1, "a"), (2, "b")] {
        let _ = side;
        sqlx::query(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, last_frame, client, replay_sha256, costume_a, costume_b)
             VALUES (1, ?, ?, 'counted', 1, 31, 2, 2, 100, 'test', 'x', 0, 0)",
        )
        .bind(format!("g{n}"))
        .bind(n)
        .execute(db)
        .await
        .unwrap();
    }
}

fn pixel(png: &[u8], x: u32, y: u32) -> [u8; 3] {
    let p = tiny_skia::Pixmap::decode_png(png).unwrap();
    let c = p.pixel(x, y).unwrap().demultiply();
    [c.red(), c.green(), c.blue()]
}

#[tokio::test]
async fn a_card_face_is_drawn_cached_and_404_without_art() {
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let app = app(Some(dir.path().to_owned())).await;
    seed(&app.state.db).await;
    let c = reqwest::Client::new();
    let get = |path: &str| c.get(format!("{}{path}", app.url)).send();

    let res = get("/cards/1/1.png").await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(res.headers()["cross-origin-resource-policy"], "same-origin");
    let tag = res.headers()[header::ETAG].to_str().unwrap().to_owned();
    let gold = res.bytes().await.unwrap();
    let p = tiny_skia::Pixmap::decode_png(&gold).unwrap();
    assert_eq!((p.width(), p.height()), (400, 560));
    if let Some(out) = std::env::var_os("CARD_FACE_OUT") {
        std::fs::write(out, &gold).unwrap();
    }
    // The portrait from the pack sits in the window.
    assert_eq!(pixel(&gold, 200, 200), [40, 220, 60]);

    // The same card again: 304 by its tag.
    let again = c.get(format!("{}/cards/1/1.png", app.url)).header(header::IF_NONE_MATCH, &tag).send().await.unwrap();
    assert_eq!(again.status(), 304);

    // The frame's metal follows the rank: rank 1 is gold, rank 12 copper (a pixel of the frame).
    let copper = get("/cards/12/1.png").await.unwrap().bytes().await.unwrap();
    let (g, k) = (pixel(&gold, 5, 280), pixel(&copper, 5, 280));
    assert_ne!(g, k, "gold and copper frames differ");
    assert!(g[1] > k[1], "gold is yellower than copper: {g:?} vs {k:?}");

    // No card: an unrated account, an unknown season, a bad name.
    for path in ["/cards/99/1.png", "/cards/1/7.png", "/cards/1/x.png", "/cards/1/1.jpg"] {
        assert_eq!(get(path).await.unwrap().status(), 404, "{path}");
    }

    // A removed user's card is gone.
    sqlx::query("INSERT INTO account_tombstones (sub_sha256, removed_at) VALUES (?, 1)")
        .bind(autobracket_server::identity::sha256_hex("s1"))
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(get("/cards/1/1.png").await.unwrap().status(), 404);

    // Without an art pack: 404, never a card with a hole in it.
    let bare = self::app(None).await;
    seed(&bare.state.db).await;
    let res = reqwest::get(format!("{}/cards/2/1.png", bare.url)).await.unwrap();
    assert_eq!(res.status(), 404);
}

/// A complete four-player single-elimination event `id` (the earlier entrant wins every set)
/// with `keys` (player keys) as entrants in seed order, starting at `at`.
async fn complete_event(db: &SqlitePool, id: i64, keys: &[&str; 4], at: i64) {
    let mut br = bracket::build(bracket::Format::SingleElim, 4).unwrap();
    while let Some(&set) = br.ready_sets().first() {
        let e = |i: usize| match br.sets[set as usize].slots[i] {
            bracket::Slot::Entrant(e) => e,
            _ => u32::MAX,
        };
        br.report(set, u8::from(e(1) < e(0))).unwrap();
    }
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at, starts_at)
         VALUES (?, 'Cup', 'single_elim', '{}', 'complete', ?, ?, ?)",
    )
    .bind(id)
    .bind(serde_json::to_string(&br).unwrap())
    .bind(at)
    .bind(at)
    .execute(db)
    .await
    .unwrap();
    for (seed, key) in keys.iter().enumerate() {
        sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, ?, ?, 'x')")
            .bind(id)
            .bind(key)
            .bind(seed as i64)
            .execute(db)
            .await
            .unwrap();
    }
}

type Grant = (i64, String, i64, Option<i64>, String);

async fn grants(db: &SqlitePool) -> Vec<Grant> {
    sqlx::query_as("SELECT account_id, kind, source_id, opened_at, contents_json FROM pack_grants ORDER BY kind, account_id")
        .fetch_all(db)
        .await
        .unwrap()
}

fn cards_of(g: &Grant) -> Vec<(i64, String, bool)> {
    let v: serde_json::Value = serde_json::from_str(&g.4).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|c| (c["account"].as_i64().unwrap(), c["rarity"].as_str().unwrap().to_owned(), c["foil"].as_bool().unwrap()))
        .collect()
}

/// Event, collection and season packs: who gets one, what is in it (rarity from the frame,
/// secret for a foil card), and that every grant is idempotent.
#[tokio::test]
async fn packs_are_granted_once_with_the_right_cards() {
    use autobracket_server::packs;
    let app = app(None).await;
    let db = &app.state.db;
    seed(db).await;
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE ladder_seasons SET started_at = ?").bind(now - 30 * 86_400).execute(db).await.unwrap();
    // An unowned player enters too: no pack for it.
    sqlx::query("INSERT INTO players (key, tag, created_at) VALUES ('k-free', 'Free', 1)").execute(db).await.unwrap();
    // Account 12 (copper) wins over 5 (silver), 2 (gold) and the unowned player.
    complete_event(db, 1, &["k12", "k5", "k2", "k-free"], now - 3600).await;

    assert_eq!(packs::grant_event(&app.state, 1, now).await.unwrap(), 3);
    assert_eq!(packs::grant_event(&app.state, 1, now).await.unwrap(), 0, "idempotent");
    let g = grants(db).await;
    assert_eq!(g.iter().map(|g| (g.0, g.1.as_str(), g.2)).collect::<Vec<_>>(), [(2, "event", 1), (5, "event", 1), (12, "event", 1)]);
    // The podium (12 first with the event win's foil, 5 second, 2 third), then the entrant's own.
    let podium = [(12, "secret".to_owned(), true), (5, "rare".to_owned(), false), (2, "ultra".to_owned(), false)];
    for (i, own) in [(0, 2), (1, 5), (2, 12)] {
        let got = cards_of(&g[i]);
        assert_eq!(got[..3], podium, "{got:?}");
        assert_eq!(got[3].0, own);
    }

    // The week: set 1 (1 beat 12) ended in this week; nobody else played.
    sqlx::query("UPDATE ladder_sets SET ended_at = ? WHERE id = 1").bind(now - 60).execute(db).await.unwrap();
    let week = packs::week_start(now);
    assert_eq!(packs::grant_week(&app.state, week, now).await.unwrap(), 2);
    assert_eq!(packs::grant_week(&app.state, now, now).await.unwrap(), 0, "idempotent, any time in the week");
    assert_eq!(packs::grant_week(&app.state, week - 7 * 86_400, now).await.unwrap(), 0, "nobody played the week before");
    let g = grants(db).await;
    let col: Vec<_> = g.iter().filter(|g| g.1 == "collection").collect();
    assert_eq!(col.iter().map(|g| (g.0, g.2)).collect::<Vec<_>>(), [(1, week), (12, week)]);
    assert_eq!(cards_of(col[0]).iter().map(|c| c.0).collect::<Vec<_>>(), [12]);
    assert_eq!(cards_of(col[1]).iter().map(|c| c.0).collect::<Vec<_>>(), [1]);

    // The season: nothing while open; at its end, everyone rated: their card, then those beaten.
    assert_eq!(packs::grant_season(&app.state, 1, now).await.unwrap(), 0);
    sqlx::query("UPDATE ladder_seasons SET ended_at = ?").bind(now).execute(db).await.unwrap();
    assert_eq!(packs::grant_season(&app.state, 1, now).await.unwrap(), 12);
    assert_eq!(packs::grant_season(&app.state, 1, now).await.unwrap(), 0, "idempotent");
    let g = grants(db).await;
    let one = g.iter().find(|g| g.1 == "season" && g.0 == 1).unwrap();
    assert_eq!(cards_of(one).iter().map(|c| c.0).collect::<Vec<_>>(), [1, 12]);
    assert_eq!(cards_of(one)[0].1, "ultra", "rank 1 at the season's end, no event win: gold");

    // The job runs them all again: nothing new.
    assert_eq!(packs::tick(&app.state, now).await.unwrap(), 0);

    // Pity is counted at the grant: 5's season pack is its own silver card alone (after an event
    // pack with a secret card: one pack without an ultra), 1's holds its gold card. No move stats: no move cards anywhere.
    let pity = |a: i64| {
        sqlx::query_scalar::<_, i64>("SELECT since_ultra FROM pack_pity WHERE account_id = ?").bind(a).fetch_one(db)
    };
    assert_eq!((pity(5).await.unwrap(), pity(1).await.unwrap()), (1, 0));
    assert!(grants(db).await.iter().all(|g| !g.4.contains("\"move\"") && !g.4.contains("\"whiff\"")));
}

/// Opening a pack marks it opened and adds its cards to the collection once; another account's
/// pack is not theirs to open.
#[tokio::test]
async fn opening_a_pack_fills_the_collection_once() {
    use autobracket_server::packs;
    let app = app(None).await;
    let db = &app.state.db;
    seed(db).await;
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE ladder_seasons SET started_at = ?").bind(now - 30 * 86_400).execute(db).await.unwrap();
    complete_event(db, 1, &["k12", "k5", "k2", "k3"], now - 3600).await;
    packs::grant_event(&app.state, 1, now).await.unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = 12").fetch_one(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert_eq!(packs::unopened(&mut conn, 12).await.unwrap().len(), 1);
    assert!(packs::open(&app.state, 5, id, now).await.unwrap().is_none(), "not 5's pack");
    let p = packs::open(&app.state, 12, id, now).await.unwrap().unwrap();
    assert_eq!(p.cards.len(), 4);
    packs::open(&app.state, 12, id, now + 5).await.unwrap().unwrap();
    assert!(packs::unopened(&mut conn, 12).await.unwrap().is_empty());
    let owned = packs::collection(&mut conn, 12).await.unwrap();
    // 12 holds its own card twice (on the podium and as its own), the others once.
    let counts: Vec<(i64, i64)> = {
        let mut v: Vec<_> = owned.iter().map(|o| (o.account, o.count)).collect();
        v.sort();
        v
    };
    assert_eq!(counts, [(2, 1), (5, 1), (12, 2)]);
    assert!(owned.iter().find(|o| o.account == 12).unwrap().foil);
}

/// The pack routes: the prompt offers a pack only on the page it belongs to (and nothing to a
/// visitor signed out); the pack page alone may compile wasm; opening is the owner's, needs the
/// CSRF header and is idempotent; the collection lists what was opened.
#[tokio::test]
async fn pack_routes_prompt_open_and_collect() {
    use autobracket_server::testkit::TestWeb;
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let art = dir.path().to_owned();
    let app = TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir: art });
    })
    .await;
    let db = &app.state.db;
    seed(db).await;
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE ladder_seasons SET started_at = ?").bind(now - 30 * 86_400).execute(db).await.unwrap();
    complete_event(db, 1, &["k12", "k5", "k2", "k3"], now - 3600).await;
    autobracket_server::packs::grant_event(&app.state, 1, now).await.unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = 12").fetch_one(db).await.unwrap();
    let me = app.web(&TestWeb::player("s12"));
    let other = app.web(&TestWeb::player("s5"));
    let json = |res: reqwest::Response| async move { res.json::<serde_json::Value>().await.unwrap() };

    // The prompt: on the event's page and the landing; not elsewhere; nothing signed out.
    let prompt = |path: &str| format!("/ladder/api/packs/prompt?path={}", path.replace('/', "%2F"));
    assert_eq!(json(me.get(&prompt("/events/1")).await).await["id"], id);
    assert_eq!(json(me.get(&prompt("/")).await).await["id"], id);
    assert_eq!(json(me.get(&prompt("/ladder")).await).await["id"], serde_json::Value::Null);
    assert_eq!(json(me.get(&prompt("/events/2")).await).await["id"], serde_json::Value::Null);
    let anon = reqwest::get(format!("{}{}", app.url, prompt("/events/1"))).await.unwrap();
    assert_eq!(anon.status(), 200);
    let anon = json(anon).await;
    assert_eq!(anon["id"], serde_json::Value::Null);
    // The top bar's badge: the unopened count on any page, 0 signed out.
    assert_eq!(anon["unopened"], 0);
    assert_eq!(json(me.get(&prompt("/ladder")).await).await["unopened"], 1);
    let listed = json(me.get("/ladder/api/packs").await).await;
    assert_eq!(listed["packs"][0]["kind"], "event");
    assert_eq!(listed["packs"][0]["event"]["name"], "Cup");
    assert_eq!(listed["packs"][0]["count"], 4);

    // Policies: the pack page alone compiles wasm and runs scripts from this server; it may be
    // framed by this site only. Every other page keeps the strict policy and may frame it.
    let c = reqwest::Client::new();
    let csp = |path: &'static str| {
        let c = c.clone();
        let url = format!("{}{path}", app.url);
        async move {
            let res = c.get(url).send().await.unwrap();
            assert_eq!(res.status(), 200, "{path}");
            res.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned()
        }
    };
    let packs = csp("/packs").await;
    assert!(packs.contains("script-src 'self' 'wasm-unsafe-eval' 'sha256-"), "{packs}");
    assert!(packs.contains("frame-ancestors 'self'"), "{packs}");
    assert!(csp("/packs/open/1").await.contains("'wasm-unsafe-eval'"));
    for path in ["/", "/ladder", "/players", "/events/1", "/schedule"] {
        let p = csp(path).await;
        assert!(!p.contains("wasm-unsafe-eval"), "{path}: {p}");
        assert!(!p.contains("script-src 'self'"), "{path}: {p}");
        assert!(p.contains("frame-ancestors 'none'") && p.ends_with("; frame-src 'self'"), "{path}: {p}");
    }
    // The opener's files, same-origin.
    let res = c.get(format!("{}/pack/b/open-pack.js", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/javascript"));
    let res = c.get(format!("{}/pack/b/pkg/pack_bridge_bg.wasm", app.url)).send().await.unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "application/wasm");
    assert_eq!(c.get(format!("{}/pack/vendor/three/LICENSE", app.url)).send().await.unwrap().status(), 404);

    // Opening: the CSRF header, the owner only, then idempotent.
    let path = format!("/ladder/api/packs/{id}/open");
    let res = me.request(reqwest::Method::POST, &path, &["x-ab-csrf"]).send().await.unwrap();
    assert!(res.status().is_client_error(), "{}", res.status());
    let res = other.request(reqwest::Method::POST, &path, &[]).send().await.unwrap();
    assert_eq!(res.status(), 404);
    let first = json(me.request(reqwest::Method::POST, &path, &[]).send().await.unwrap()).await;
    let cards = first["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 4);
    assert_eq!(cards[0]["face"], "/cards/12/1.png");
    assert_eq!((&cards[0]["rarity"], &cards[0]["foil"]), (&serde_json::json!("secret"), &serde_json::json!(true)));
    let again = json(me.request(reqwest::Method::POST, &path, &[]).send().await.unwrap()).await;
    assert_eq!(again["cards"], first["cards"]);
    assert_eq!(json(me.get(&prompt("/events/1")).await).await["id"], serde_json::Value::Null, "opened: no prompt");
    let col = json(me.get("/ladder/api/collection").await).await;
    let mine = col["cards"].as_array().unwrap();
    assert_eq!(mine.len(), 3);
    assert_eq!(mine.iter().map(|c| c["count"].as_i64().unwrap()).sum::<i64>(), 4);
    assert_eq!(col["unopened"], 0);
    assert_eq!(other.get("/ladder/api/collection").await.json::<serde_json::Value>().await.unwrap()["cards"], serde_json::json!([]));
}

/// Move cards in packs: a collection pack adds move slots after its player cards, drawn from the
/// moves of the players in it and of the receiver (held moves; a whiff run of 3 for a whiff card;
/// the effect-only silhouette when the art pack has one), with rarity from the badge's tier
/// (the season's #1 holder: ultra). Opening the pack puts them in the collection by kind, and
/// both answers name each card's kind and face.
#[tokio::test]
async fn move_cards_join_packs_and_the_collection() {
    use autobracket_server::testkit::TestWeb;
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    std::fs::create_dir_all(dir.path().join("badges/fox")).unwrap();
    std::fs::write(
        dir.path().join("badges/fox/shine-fx.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><path d="M300 960 L500 300 L780 420 Z"/></svg>"##,
    )
    .unwrap();
    let art = dir.path().to_owned();
    let app = TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir: art });
    })
    .await;
    let db = &app.state.db;
    seed(db).await;
    let now = autobracket_server::db::now_unix();
    sqlx::query("UPDATE ladder_sets SET ended_at = ? WHERE id = 1").bind(now - 60).execute(db).await.unwrap();
    // Set 1 is 1 (side 0) against 12 (side 1), both Fox: 1 lands ten shines, 12 whiffs four.
    let games: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM ladder_games ORDER BY game_no").fetch_all(db).await.unwrap();
    let hits =
        serde_json::to_string(&(0..10).map(|i| (i * 60, 1, 0, 10.0 * i as f32, None::<f32>)).collect::<Vec<_>>())
            .unwrap();
    let whiffs = serde_json::to_string(&(0..4).map(|i| (i * 60, 0, 0, 5.0, None::<f32>)).collect::<Vec<_>>()).unwrap();
    for (side, events, h, w) in [(0, &hits, 10, 0), (1, &whiffs, 0, 4)] {
        sqlx::query(
            "INSERT INTO game_moves (game_id, side, character, move, hits, whiffs, kills, events_json)
             VALUES (?, ?, 'fox', 'shine', ?, ?, 0, ?)",
        )
        .bind(games[0])
        .bind(side)
        .bind(h)
        .bind(w)
        .bind(events)
        .execute(db)
        .await
        .unwrap();
    }

    let week = autobracket_server::packs::week_start(now);
    assert_eq!(autobracket_server::packs::grant_week(&app.state, week, now).await.unwrap(), 2);
    let g = grants(db).await;
    let contents = |a: i64| -> Vec<(String, i64, String, String)> {
        let row = g.iter().find(|g| g.0 == a).unwrap();
        let v: serde_json::Value = serde_json::from_str(&row.4).unwrap();
        let mut out: Vec<_> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                let s = |k: &str| c[k].as_str().unwrap().to_owned();
                (s("kind"), c["account"].as_i64().unwrap(), s("card_ref"), s("rarity"))
            })
            .collect();
        out[1..].sort();
        out
    };
    // 1's pack: 12's card, then the pool's three cards (a pool of three for three slots): 1's
    // shine (the season's #1: ultra), its effect-only silhouette (a step rarer), 12's whiff card.
    let moves = |player: i64| {
        vec![
            ("player".to_owned(), player, String::new(), "common".to_owned()),
            ("move".to_owned(), 1, "fox/shine".to_owned(), "ultra".to_owned()),
            ("move".to_owned(), 1, "fox/shine/fx".to_owned(), "secret".to_owned()),
            ("whiff".to_owned(), 12, "fox/shine".to_owned(), "common".to_owned()),
        ]
    };
    let mut want = moves(12);
    let mine = contents(1);
    want[0].3.clone_from(&mine[0].3);
    assert_eq!(mine, want);
    let theirs = contents(12);
    let mut want = moves(1);
    want[0].3.clone_from(&theirs[0].3);
    assert_eq!(theirs, want);

    // Opening: each card's kind, ref and face; the collection keeps them apart by kind.
    let id: i64 = sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = 1").fetch_one(db).await.unwrap();
    let me = app.web(&TestWeb::player("s1"));
    let opened: serde_json::Value = me
        .request(reqwest::Method::POST, &format!("/ladder/api/packs/{id}/open"), &[])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cards = opened["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 4);
    assert_eq!(
        (&cards[0]["kind"], &cards[0]["face"]),
        (&serde_json::json!("player"), &serde_json::json!("/cards/12/1.png"))
    );
    let faces: Vec<(&str, &str, &str)> = cards[1..]
        .iter()
        .map(|c| (c["kind"].as_str().unwrap(), c["face"].as_str().unwrap(), c["rarity"].as_str().unwrap()))
        .collect();
    for want in [
        ("move", "/cards/move/1/1/fox/shine.png", "ultra"),
        ("move", "/cards/move/1/1/fox/shine.png?variant=fx", "secret"),
        ("whiff", "/cards/whiff/12/1/fox/shine.png", "common"),
    ] {
        assert!(faces.contains(&want), "{want:?} in {faces:?}");
    }
    let shine = cards.iter().find(|c| c["ref"] == "fox/shine" && c["kind"] == "move").unwrap();
    assert_eq!(
        (&shine["character"], &shine["move"], &shine["title"]),
        (&serde_json::json!("fox"), &serde_json::json!("shine"), &serde_json::json!("Shine Squire"))
    );
    // The faces are drawn.
    for (_, face, _) in &faces {
        let res = reqwest::get(format!("{}{face}", app.url)).await.unwrap();
        assert_eq!(res.status(), 200, "{face}");
    }
    let col: serde_json::Value = me.get("/ladder/api/collection").await.json().await.unwrap();
    let mut kinds: Vec<(String, String)> = col["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["kind"].as_str().unwrap().to_owned(), c["ref"].as_str().unwrap().to_owned()))
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [("move", "fox/shine"), ("move", "fox/shine/fx"), ("player", ""), ("whiff", "fox/shine")]
            .map(|(k, r)| (k.to_owned(), r.to_owned()))
    );
    // A pack with an ultra resets pity.
    let pity: i64 =
        sqlx::query_scalar("SELECT since_ultra FROM pack_pity WHERE account_id = 1").fetch_one(db).await.unwrap();
    assert_eq!(pity, 0);
}

/// The players binder: signed in with a collection it shows the player's own cards (Mine, move
/// cards after their player's, each opening its card page) beside the season's; other players' pages stay as they were (no collection).
#[test]
fn the_players_binder_reads_the_collection_and_other_pages_do_not() {
    let pages = autobracket_server::routes::assembled_pages();
    let page = |name: &str| pages.iter().find(|p| p.0 == name).unwrap().1.clone();
    let players = page("players");
    // Each owned card opens its own page (no labels on the pictures).
    let needles = ["/ladder/api/collection", "ab:packs-opened", "data-v=\"mine\"", "data-v=\"season\"", "a.href = c.view;"];
    for needle in needles {
        assert!(players.contains(needle), "{needle}");
    }
    for other in ["player", "ladder-player"] {
        assert!(!page(other).contains("/ladder/api/collection"), "{other}");
    }
}

/// Binder cards open their card page (owned slots by `view`, season cards by the player's card
/// address) and the pictures carry no rarity, Moves or count labels.
#[test] fn binder_cards_open_their_page_and_carry_no_labels() {
    let js = include_str!("../assets/pages/players.js");
    assert!(js.contains("a.href = c.view;"));
    assert!(js.contains("\"/cards/view/player/\" + encodeURIComponent(p.account_id) + \"/\" + encodeURIComponent(data.season_id)"));
    for gone in ["pl-rarity", "pl-moves", "pl-count", "\"Moves\"", "\"×\" +", "/ladder/players/\" + encodeURIComponent(c.account)"] {
        assert!(!js.contains(gone), "{gone}");
    }
}
