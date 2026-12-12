//! Moment cards in packs: a moment whose figure is ready goes once, as a secret slot, into its
//! own player's next pack; it counts toward pity and the pack's card limit; opening the pack puts
//! it in the collection. Synthetic replays (copied from `tests/moments.rs`) and a plain polygon
//! for the figure, never real art.

use std::path::Path;

use autobracket_server::art::ArtConfig;
use autobracket_server::cards::Rarity;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::packs::{self, Kind, Slot, MAX_CARDS};
use autobracket_server::testkit::{TestApp, TestWeb};
use autobracket_server::{moments, moves};
use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use reqwest::StatusCode;
use serde_json::Value;
use sqlx::SqlitePool;

const FALCON_EXT: i64 = 0;
const FOX_EXT: i64 = 2;
const FALCON: u8 = 2;
const FOX: u8 = 1;
const WAIT: u16 = 0x0E;
const KNEE: u16 = 66;
const WEEK: i64 = 7 * 86_400;

const SHAPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><path fill="#000" d="M300 960 L500 300 L780 420 L620 960 Z"/><circle id="impact" cx="760" cy="430" r="12"/></svg>"##;

async fn app(art: &Path) -> TestApp {
    std::fs::write(art.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    let dir = art.to_owned();
    TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir });
    })
    .await
}

async fn account(db: &SqlitePool, sub: &str) -> i64 {
    sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id")
        .bind(sub)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn season(db: &SqlitePool) -> i64 {
    sqlx::query_scalar("INSERT INTO ladder_seasons (name, started_at) VALUES ('Season 1', 1) RETURNING id")
        .fetch_one(db)
        .await
        .unwrap()
}

/// A rating for `account` in `season`, so it has a card.
async fn rate(db: &SqlitePool, account: i64, season: i64) {
    sqlx::query(
        "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
         VALUES (?, ?, 1500, 60, 0.06, 20, 10, 10, 1)",
    )
    .bind(account)
    .bind(season)
    .execute(db)
    .await
    .unwrap();
}

async fn done_set(db: &SqlitePool, season: i64, a: i64, b: i64, ended_at: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (?, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', 1, 0, ?, 'played', 1, 1, ?) RETURNING id",
    )
    .bind(season)
    .bind(a)
    .bind(b)
    .bind(a)
    .bind(ended_at)
    .fetch_one(db)
    .await
    .unwrap()
}

/// A counted game of `set`: side a Falcon on port 1, side b Fox on port 2, with replay `slp`
/// stored where the ladder keeps it.
async fn game(app: &TestApp, set: i64, no: i64, slp: &[u8]) -> i64 {
    let sha = format!("{set:032x}{no:032x}");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
             char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256, port_a, port_b)
         VALUES (?, ?, ?, 'counted', 1, 31, ?, ?, 0, 1, 0, 3600, 'test', ?, 1, 2) RETURNING id",
    )
    .bind(set)
    .bind(format!("k{set}-{no}"))
    .bind(no)
    .bind(FALCON_EXT)
    .bind(FOX_EXT)
    .bind(&sha)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let dir = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{sha}.slp")), slp).unwrap();
    id
}

fn pf(ch: u8, action: u16, percent: f32, stocks: u8, facing: f32) -> PlayerFrame {
    PlayerFrame { char_id: ch, action, stocks, percent, facing, ..PlayerFrame::default() }
}

/// Falcon (port 1, facing left) knees Fox (port 2) once at `pct` %, which takes Fox's stock.
fn kill_replay(pct: f32) -> Vec<u8> {
    let mut steps: Vec<(PlayerFrame, PlayerFrame)> = Vec::new();
    let mut push = |a: u16, o: (f32, u8), n: usize| {
        for _ in 0..n {
            steps.push((pf(FALCON, a, 0.0, 4, -1.0), pf(FOX, WAIT, o.0, o.1, 1.0)));
        }
    };
    push(WAIT, (pct, 4), 5);
    push(KNEE, (pct, 4), 3);
    push(KNEE, (pct + 10.0, 4), 3);
    push(WAIT, (pct + 10.0, 4), 10);
    push(WAIT, (0.0, 3), 20);
    let mut b = SlpBuilder::new().player(1, FALCON, PlayerKind::Human).player(2, FOX, PlayerKind::Human);
    for (t, (a, o)) in steps.iter().enumerate() {
        let f = t as i32;
        b = b.pre_frame(f, 1).frame_state(f, 1, *a).pre_frame(f, 2).frame_state(f, 2, *o);
    }
    b.end(7, None).build()
}

struct Fixture {
    season: i64,
    a: i64,
    b: i64,
    moment: i64,
    games: Vec<i64>,
}

/// a (Falcon) kills b (Fox) with a knee at 100 % and then at 120 % (one moment, a's), in a set
/// ended in the week starting at 0's week; both are rated. The moment's figure is not in yet.
async fn fixture(app: &TestApp) -> Fixture {
    let db = &app.state.db;
    let s = season(db).await;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    rate(db, a, s).await;
    rate(db, b, s).await;
    let set = done_set(db, s, a, b, 1).await;
    let mut games = Vec::new();
    for (i, pct) in [100.0, 120.0].into_iter().enumerate() {
        games.push(game(app, set, i as i64 + 1, &kill_replay(pct)).await);
    }
    while moves::tick(&app.state, 10).await.unwrap() > 0 {}
    assert_eq!(moments::select(db, 20).await.unwrap(), 1);
    let moment: i64 = sqlx::query_scalar("SELECT id FROM card_moments").fetch_one(db).await.unwrap();
    let owner: i64 =
        sqlx::query_scalar("SELECT account_id FROM card_moments WHERE id = ?").bind(moment).fetch_one(db).await.unwrap();
    assert_eq!(owner, a);
    Fixture { season: s, a, b, moment, games }
}

/// Imports the moment's figure through the organiser's route (svg_ready = 1).
async fn import_svg(app: &TestApp, id: i64) {
    let res = app
        .as_to()
        .post_bytes(
            &format!("/v1/admin/moments/{id}/svg"),
            SHAPE.as_bytes().to_vec(),
            &[("content-type", "image/svg+xml")],
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}

async fn granted_flag(db: &SqlitePool, id: i64) -> i64 {
    sqlx::query_scalar("SELECT granted FROM card_moments WHERE id = ?").bind(id).fetch_one(db).await.unwrap()
}

/// The cards of `account`'s pack of `kind` from `source`.
async fn pack(db: &SqlitePool, account: i64, kind: &str, source: i64) -> Vec<Value> {
    let json: String =
        sqlx::query_scalar("SELECT contents_json FROM pack_grants WHERE account_id = ? AND kind = ? AND source_id = ?")
            .bind(account)
            .bind(kind)
            .bind(source)
            .fetch_one(db)
            .await
            .unwrap();
    serde_json::from_str::<Value>(&json).unwrap().as_array().unwrap().clone()
}

fn moments_in(cards: &[Value]) -> Vec<&Value> {
    cards.iter().filter(|c| c["kind"] == "moment").collect()
}

/// Ends another set of a and b in the week starting at `week`.
async fn play_in_week(db: &SqlitePool, f: &Fixture, week: i64) {
    done_set(db, f.season, f.a, f.b, week + 60).await;
}

#[tokio::test]
async fn a_ready_moment_goes_once_into_its_players_next_pack() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;

    let week = packs::week_start(1);
    assert_eq!(packs::grant_week(&app.state, week, 100).await.unwrap(), 2);
    let mine = pack(db, f.a, "collection", week).await;
    let got = moments_in(&mine);
    assert_eq!(got.len(), 1, "{mine:?}");
    let m = got[0];
    assert_eq!(
        (m["account"].as_i64(), m["season"].as_i64(), m["card_ref"].as_str(), m["rarity"].as_str(), m["foil"].as_bool()),
        (Some(f.a), Some(f.season), Some(f.moment.to_string().as_str()), Some("secret"), Some(false))
    );
    // Stored after the player cards, before the move cards.
    assert_eq!(mine[0]["kind"], "player");
    assert_eq!(mine[1]["kind"], "moment");
    assert!(mine[2..].iter().all(|c| c["kind"] == "move" || c["kind"] == "whiff"), "{mine:?}");
    assert_eq!(granted_flag(db, f.moment).await, 1);
    // The other player's pack has none.
    assert!(moments_in(&pack(db, f.b, "collection", week).await).is_empty());
    // Running the job again changes nothing.
    assert_eq!(packs::grant_week(&app.state, week, 100).await.unwrap(), 0);
    assert_eq!(moments_in(&pack(db, f.a, "collection", week).await).len(), 1);

    // The next week's pack: no moment again.
    play_in_week(db, &f, week + WEEK).await;
    assert_eq!(packs::grant_week(&app.state, week + WEEK, 100).await.unwrap(), 2);
    assert!(moments_in(&pack(db, f.a, "collection", week + WEEK).await).is_empty());
    assert!(moments_in(&pack(db, f.b, "collection", week + WEEK).await).is_empty());
}

#[tokio::test]
async fn a_moment_without_its_figure_waits() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;

    let week = packs::week_start(1);
    assert_eq!(packs::grant_week(&app.state, week, 100).await.unwrap(), 2);
    assert!(moments_in(&pack(db, f.a, "collection", week).await).is_empty());
    assert_eq!(granted_flag(db, f.moment).await, 0);

    import_svg(&app, f.moment).await;
    play_in_week(db, &f, week + WEEK).await;
    assert_eq!(packs::grant_week(&app.state, week + WEEK, 100).await.unwrap(), 2);
    let got = pack(db, f.a, "collection", week + WEEK).await;
    assert_eq!(moments_in(&got).len(), 1, "{got:?}");
    assert_eq!(moments_in(&got)[0]["card_ref"], f.moment.to_string());
    assert_eq!(granted_flag(db, f.moment).await, 1);
}

#[tokio::test]
async fn a_moment_counts_toward_pity_and_the_cap() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;
    let set_pity = |a: i64, n: i64| {
        sqlx::query(
            "INSERT INTO pack_pity (account_id, since_ultra) VALUES (?1, ?2)
             ON CONFLICT (account_id) DO UPDATE SET since_ultra = ?2",
        )
        .bind(a)
        .bind(n)
        .execute(db)
    };
    let pity = |a: i64| {
        sqlx::query_scalar::<_, i64>("SELECT since_ultra FROM pack_pity WHERE account_id = ?").bind(a).fetch_one(db)
    };

    // b lands ten shines in the first game: the pool has b's shine card.
    let hits =
        serde_json::to_string(&(0..10).map(|i| (i * 60, 1, 0, 10.0 * i as f32, None::<f32>)).collect::<Vec<_>>())
            .unwrap();
    sqlx::query(
        "INSERT INTO game_moves (game_id, side, character, move, hits, whiffs, kills, events_json)
         VALUES (?, 1, 'fox', 'shine', 10, 0, 0, ?)",
    )
    .bind(f.games[0])
    .bind(hits)
    .execute(db)
    .await
    .unwrap();

    // A full season pack: players fill all but one slot. Without a moment (b) the last slot is a
    // move card; with a's moment the moment takes it and no move slot is left.
    let players: Vec<Slot> = (0..MAX_CARDS - 1)
        .map(|i| Slot::player(if i % 2 == 0 { f.a } else { f.b }, f.season, Rarity::Common, false))
        .collect();
    set_pity(f.a, 9).await.unwrap();
    set_pity(f.b, 0).await.unwrap();
    assert!(packs::grant(&app.state, f.b, Kind::Season, f.season, &players, 100).await.unwrap());
    let theirs = pack(db, f.b, "season", f.season).await;
    assert_eq!(theirs.len(), MAX_CARDS, "the pool has a move card for the last slot: {theirs:?}");
    assert!(moments_in(&theirs).is_empty());

    assert!(packs::grant(&app.state, f.a, Kind::Season, f.season, &players, 100).await.unwrap());
    let mine = pack(db, f.a, "season", f.season).await;
    assert_eq!(mine.len(), MAX_CARDS, "{mine:?}");
    assert_eq!(moments_in(&mine).len(), 1);
    assert_eq!(mine[MAX_CARDS - 1]["kind"], "moment", "players, then the moment; no move slot left");
    assert!(mine.iter().all(|c| c["kind"] != "move" && c["kind"] != "whiff"));
    // The secret moment is the pack's ultra-or-better: pity resets.
    assert_eq!(pity(f.a).await.unwrap(), 0);
    // Already granted: the same grant again changes nothing.
    assert!(!packs::grant(&app.state, f.a, Kind::Season, f.season, &players, 100).await.unwrap());
    assert_eq!(granted_flag(db, f.moment).await, 1);

    // With room: a season pack of one player card holds the card, the moment, then all its move
    // slots (min(5, the pool)): the moment takes a slot only when the pack would pass MAX_CARDS.
    let one = [Slot::player(f.b, f.season, Rarity::Common, false)];
    sqlx::query("UPDATE card_moments SET granted = 0").execute(db).await.unwrap();
    assert!(packs::grant(&app.state, f.a, Kind::Season, f.season + 1, &one, 100).await.unwrap());
    let roomy = pack(db, f.a, "season", f.season + 1).await;
    assert_eq!(roomy[0]["kind"], "player");
    assert_eq!(roomy[1]["kind"], "moment");
    let is_move = |c: &Value| c["kind"] == "move" || c["kind"] == "whiff";
    assert!(roomy[2..].iter().all(is_move), "{roomy:?}");
    assert!(roomy.len() > 2, "the pool has b's shine card: {roomy:?}");
    // The same pack with no moment ready has as many move cards.
    assert_eq!(granted_flag(db, f.moment).await, 1);
    assert!(packs::grant(&app.state, f.a, Kind::Season, f.season + 2, &one, 100).await.unwrap());
    let plain = pack(db, f.a, "season", f.season + 2).await;
    assert!(moments_in(&plain).is_empty(), "{plain:?}");
    assert!(plain[1..].iter().all(is_move), "{plain:?}");
    assert_eq!(roomy.len() - 2, plain.len() - 1, "{roomy:?} vs {plain:?}");
    assert!(roomy.len() - 2 <= packs::added_slots(Kind::Season));
}

#[tokio::test]
async fn a_full_pack_leaves_the_moment_for_a_later_one() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;

    // Player cards alone fill the pack: no room for the moment (or a move card).
    let players: Vec<Slot> = (0..MAX_CARDS)
        .map(|i| Slot::player(if i % 2 == 0 { f.a } else { f.b }, f.season, Rarity::Common, false))
        .collect();
    assert!(packs::grant(&app.state, f.a, Kind::Season, f.season, &players, 100).await.unwrap());
    let full = pack(db, f.a, "season", f.season).await;
    assert_eq!(full.len(), MAX_CARDS, "{full:?}");
    assert!(moments_in(&full).is_empty(), "{full:?}");
    assert!(full.iter().all(|c| c["kind"] == "player"), "{full:?}");
    assert_eq!(granted_flag(db, f.moment).await, 0, "the moment waits");

    // It goes into the next pack with room.
    let week = packs::week_start(1);
    assert_eq!(packs::grant_week(&app.state, week, 100).await.unwrap(), 2);
    assert_eq!(moments_in(&pack(db, f.a, "collection", week).await).len(), 1);
    assert_eq!(granted_flag(db, f.moment).await, 1);
}

#[tokio::test]
async fn opening_puts_the_moment_in_the_collection() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;
    let week = packs::week_start(1);
    packs::grant_week(&app.state, week, 100).await.unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = ?")
        .bind(f.a)
        .fetch_one(db)
        .await
        .unwrap();
    packs::open(&app.state, f.a, id, 200).await.unwrap().unwrap();
    let row: (i64, String, i64, i64, String, i64, String) = sqlx::query_as(
        "SELECT account_id, card_kind, card_account, season_id, card_ref, count, rarity FROM card_collection
         WHERE card_kind = 'moment'",
    )
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(row, (f.a, "moment".to_owned(), f.a, f.season, f.moment.to_string(), 1, "secret".to_owned()));

    let me = app.web(&TestWeb::player("a"));
    let col: Value = me.get("/ladder/api/collection").await.json().await.unwrap();
    let cards = col["cards"].as_array().unwrap();
    let m = cards.iter().find(|c| c["kind"] == "moment").unwrap();
    assert_eq!(m["face"], format!("/cards/moment/{}.png", f.moment));
}

// ---- cards in others' packs (`card_in_packs`, one setting per use, Dec 11) --------------------

async fn set_in_packs(db: &SqlitePool, account: i64, on: bool) {
    sqlx::query("UPDATE accounts SET card_in_packs = ? WHERE id = ?").bind(i64::from(on)).bind(account).execute(db).await.unwrap();
}

/// b keeps their cards out of others' packs: a's weekly pack (b's card and a's moment on b) is
/// not made, while b's own pack (a's card) is; the moment waits, and goes once b allows it again.
#[tokio::test]
async fn an_opponent_who_says_no_keeps_their_card_and_the_moment_out() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;
    set_in_packs(db, f.b, false).await;

    let week = packs::week_start(1);
    assert_eq!(packs::grant_week(&app.state, week, 100).await.unwrap(), 1, "only b's pack");
    let theirs = pack(db, f.b, "collection", week).await;
    assert_eq!(theirs[0]["account"].as_i64(), Some(f.a), "a still allows: a's card is in b's pack");
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pack_grants WHERE account_id = ?").bind(f.a).fetch_one(db).await.unwrap();
    assert_eq!(rows, 0, "a's pack would hold only b's card");
    assert_eq!(granted_flag(db, f.moment).await, 0, "the moment shows b: it waits");

    set_in_packs(db, f.b, true).await;
    play_in_week(db, &f, week + WEEK).await;
    assert_eq!(packs::grant_week(&app.state, week + WEEK, 100).await.unwrap(), 2);
    let mine = pack(db, f.a, "collection", week + WEEK).await;
    assert_eq!(moments_in(&mine).len(), 1, "{mine:?}");
    assert!(mine.iter().any(|c| c["kind"] == "player" && c["account"].as_i64() == Some(f.b)));
}

/// A card that shows two players (a moment: its owner and the opponent) goes into a third
/// account's pack only when both allow it; a one-player card needs its owner alone; a player's
/// own pack needs nobody else's leave for their own card.
#[tokio::test]
async fn a_card_of_two_players_needs_both() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    let c = account(db, "c").await;
    let moment = Slot { account: f.a, season: f.season, rarity: Rarity::Secret, foil: false, kind: packs::CardKind::Moment, card_ref: f.moment.to_string() };
    let card_b = Slot::player(f.b, f.season, Rarity::Common, false);
    let mut conn = db.acquire().await.unwrap();
    assert_eq!(packs::shown(&mut conn, &moment).await.unwrap(), [f.a, f.b]);
    assert!(packs::may_pack(&mut conn, c, &moment).await.unwrap(), "on by default");
    for (a_on, b_on, ok) in [(false, true, false), (true, false, false), (false, false, false), (true, true, true)] {
        set_in_packs(db, f.a, a_on).await;
        set_in_packs(db, f.b, b_on).await;
        assert_eq!(packs::may_pack(&mut conn, c, &moment).await.unwrap(), ok, "a {a_on}, b {b_on}");
        assert_eq!(packs::may_pack(&mut conn, c, &card_b).await.unwrap(), b_on);
        assert_eq!(packs::may_pack(&mut conn, f.a, &moment).await.unwrap(), b_on, "a's own pack: b's leave only");
        assert!(packs::may_pack(&mut conn, f.b, &card_b).await.unwrap(), "b's own card in b's pack");
    }
}

/// The setting is on for a new account, saves alone through the account API, and the API takes
/// only known keys.
#[tokio::test]
async fn the_packs_setting_defaults_on_and_saves_alone() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let a = account(db, "a").await;
    let me = app.web(&TestWeb::player("a"));
    let v: Value = me.get("/account/api/settings").await.json().await.unwrap();
    assert_eq!((v["recaps_public"].as_bool(), v["card_in_packs"].as_bool()), (Some(true), Some(true)));
    let res = me.post_json("/account/api/settings", &serde_json::json!({"card_in_packs": false})).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let v: Value = me.get("/account/api/settings").await.json().await.unwrap();
    assert_eq!((v["recaps_public"].as_bool(), v["card_in_packs"].as_bool()), (Some(true), Some(false)));
    let mut conn = db.acquire().await.unwrap();
    assert!(!packs::in_others_packs(&mut conn, a).await.unwrap());
    drop(conn);
    for bad in [serde_json::json!({}), serde_json::json!({"card_in_pack": true})] {
        assert_eq!(me.post_json("/account/api/settings", &bad).await.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
}

/// b says no after a's pack (b's card, a's moment on b) is granted but before a opens it: the pack
/// opens without b's card or the moment, neither reaches a's collection, and the moment waits.
#[tokio::test]
async fn a_no_after_the_grant_holds_when_the_pack_opens() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let f = fixture(&app).await;
    import_svg(&app, f.moment).await;
    let week = packs::week_start(1);
    packs::grant_week(&app.state, week, 100).await.unwrap();
    let before = pack(db, f.a, "collection", week).await;
    assert!(before.iter().any(|c| c["kind"] == "player" && c["account"].as_i64() == Some(f.b)));
    assert_eq!(moments_in(&before).len(), 1);
    set_in_packs(db, f.b, false).await;

    let id: i64 = sqlx::query_scalar("SELECT id FROM pack_grants WHERE account_id = ?").bind(f.a).fetch_one(db).await.unwrap();
    let opened = packs::open(&app.state, f.a, id, 200).await.unwrap().unwrap();
    assert!(opened.cards.iter().all(|c| c.account != f.b && c.kind != packs::CardKind::Moment), "{:?}", opened.cards);
    let theirs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM card_collection WHERE account_id = ? AND (card_account = ? OR card_kind = 'moment')",
    )
    .bind(f.a)
    .bind(f.b)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!(theirs, 0);
    assert_eq!(granted_flag(db, f.moment).await, 0, "the moment waits");
    let again = packs::open(&app.state, f.a, id, 300).await.unwrap().unwrap();
    assert_eq!(again.cards.len(), opened.cards.len(), "a second open returns the stored, filtered pack");
}

/// An account whose recaps were private before the setting existed starts with its cards out of
/// others' packs (0041); every other account starts with them in.
#[tokio::test]
async fn private_recaps_carry_over_to_the_packs_setting() {
    let art = tempfile::tempdir().unwrap();
    let app = app(art.path()).await;
    let db = &app.state.db;
    let (a, b) = (account(db, "a").await, account(db, "b").await);
    sqlx::query("UPDATE accounts SET recaps_public = 0, card_in_packs = 1 WHERE id = ?").bind(a).execute(db).await.unwrap();
    sqlx::query(include_str!("../migrations/0041_card_in_packs_carry.sql")).execute(db).await.unwrap();
    let mut conn = db.acquire().await.unwrap();
    assert!(!packs::in_others_packs(&mut conn, a).await.unwrap());
    assert!(packs::in_others_packs(&mut conn, b).await.unwrap());
}
