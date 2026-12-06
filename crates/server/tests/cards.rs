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
    sqlx::query("INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)")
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
