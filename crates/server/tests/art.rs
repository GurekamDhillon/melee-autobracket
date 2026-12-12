//! Character art slots (docs/superpowers/specs/2026-12-04-moonwalk-design.md, "Character art
//! slots"): without `[art]` every page is exactly as before; with a pack, pages carry its
//! manifest and may load pictures from this server only, and `/art/…` serves the pack's files
//! and nothing else. The pack here is generated: solid-colour squares, never real art.

use std::path::{Path, PathBuf};

use autobracket_server::art::{ArtConfig, ART_CACHE};
use autobracket_server::ladder::{self, LadderConfig, MainsOf};
use autobracket_server::testkit::TestApp;
use reqwest::header;
use sqlx::SqlitePool;

/// A solid-colour PNG, `size` square.
fn swatch(rgb: [u8; 3], size: u32) -> Vec<u8> {
    let mut p = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    p.fill(tiny_skia::Color::from_rgba8(rgb[0], rgb[1], rgb[2], 255));
    p.encode_png().expect("png")
}

/// A synthetic pack in `dir`: internal ids 1 (costumes 0, 2) and 18 (costume 0).
fn test_pack(dir: &Path) {
    for (id, costume, rgb) in [(1, 0, [200, 40, 40]), (1, 2, [40, 200, 40]), (18, 0, [40, 40, 200])] {
        let d = dir.join(id.to_string()).join(costume.to_string());
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("css.png"), swatch(rgb, 8)).unwrap();
        std::fs::write(d.join("stock.png"), swatch(rgb, 4)).unwrap();
    }
    std::fs::write(
        dir.join("manifest.json"),
        r#"{"version":1,"source":"test","chars":{"1":{"name":"One","costumes":[0,2]},"18":{"name":"Two","costumes":[0]}}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("secret.txt"), "not served").unwrap();
}

async fn app(art: Option<PathBuf>) -> TestApp {
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = art.map(|dir| ArtConfig { dir });
    })
    .await
}

async fn seed(db: &SqlitePool) {
    for (id, tag) in [(1, "Alder"), (2, "Birch")] {
        sqlx::query("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES (?, ?, 1, 1)")
            .bind(id)
            .bind(format!("s{id}"))
            .execute(db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(format!("k{id}"))
            .bind(tag)
            .bind(id)
            .execute(db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at, verified_at) VALUES (?, ?, 1, 1)")
            .bind(id)
            .bind(format!("TEST#00{id}"))
            .execute(db)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)")
        .execute(db)
        .await
        .ok();
    sqlx::query(
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, created_at, last_activity_at, ended_at)
         VALUES (1, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'done', 2, 1, 1, 1, 1, 1)",
    )
    .execute(db)
    .await
    .unwrap();
    // Side a: Fox (2) twice in costume 2, Marth (9) once; side b: Marth (9), costume unknown.
    for (n, ca, coa, cb, cob) in [(1, 2, Some(2), 9, None::<i64>), (2, 2, Some(2), 9, None), (3, 9, Some(1), 9, None)] {
        sqlx::query(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, last_frame, client, replay_sha256, costume_a, costume_b)
             VALUES (1, ?, ?, 'counted', ?, 31, ?, ?, 100, 'test', 'x', ?, ?)",
        )
        .bind(format!("k{n}"))
        .bind(n)
        .bind(n)
        .bind(ca)
        .bind(cb)
        .bind(coa)
        .bind(cob)
        .execute(db)
        .await
        .unwrap();
    }
}

/// The policy's `img-src` directive.
fn img_src(csp: &str) -> &str {
    csp.split(';').map(str::trim).find(|d| d.starts_with("img-src")).unwrap_or("")
}

const PAGES: [(&str, &str); 4] = [
    ("/ladder", "ladder"),
    ("/ladder/queue", "ladder-queue"),
    ("/ladder/players/1", "ladder-player"),
    ("/ladder/sets/1", "ladder-set"),
];

#[tokio::test]
async fn without_a_pack_every_page_is_as_before() {
    let app = app(None).await;
    seed(&app.state.db).await;
    let pages = autobracket_server::routes::assembled_pages();
    let c = reqwest::Client::new();
    for (path, name) in PAGES {
        let res = c.get(format!("{}{path}", app.url)).send().await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        let csp = res.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
        // Pages that play highlight clips load their posters from this server, pack or not.
        let want = if ["home", "ladder", "ladder-player", "stream", "highlights", "highlight", "admin"].contains(&name) {
            "img-src data: 'self' https://cdn.discordapp.com"
        } else {
            "img-src data: https://cdn.discordapp.com"
        };
        assert_eq!(img_src(&csp), want, "{path}");
        let body = res.text().await.unwrap();
        let want = &pages.iter().find(|(n, _)| *n == name).unwrap().1;
        assert_eq!(&body, want, "{path}: the page as assembled, nothing added");
        assert!(!body.contains("ab-art\">"), "{path}");
    }
    for path in ["/art/manifest.json", "/art/1/0/css.png"] {
        let res = c.get(format!("{}{path}", app.url)).send().await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
    }
}

#[tokio::test]
async fn with_a_pack_pages_carry_its_manifest_and_load_art_from_self_only() {
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let plain = app(None).await;
    let app = app(Some(dir.path().to_owned())).await;
    seed(&app.state.db).await;
    seed(&plain.state.db).await;
    let c = reqwest::Client::new();
    for (path, _) in PAGES {
        let res = c.get(format!("{}{path}", app.url)).send().await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        let csp = res.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
        assert_eq!(img_src(&csp), "img-src data: 'self' https://cdn.discordapp.com", "{path}");
        let before = c.get(format!("{}{path}", plain.url)).send().await.unwrap();
        let old = before.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
        let strip = |c: &str| c.replacen("img-src data: 'self'", "img-src data:", 1);
        assert_eq!(strip(&csp), strip(&old), "{path}: only img-src changes");
        let body = res.text().await.unwrap();
        assert!(
            body.contains(r#"<script type="application/json" id="ab-art">{"#),
            "{path}: the manifest block"
        );
        // The page with art is the page without it plus the manifest block: no inline pictures.
        let old_body = before.text().await.unwrap();
        let block_start = body.find(r#"<script type="application/json" id="ab-art">"#).unwrap();
        let block_end = block_start + body[block_start..].find("</script>\n").unwrap() + "</script>\n".len();
        assert_eq!(format!("{}{}", &body[..block_start], &body[block_end..]), old_body, "{path}");
        assert!(!body[block_start..block_end].contains("data:"), "{path}: no inline pictures");
        assert!(body[block_start..block_end].contains(autobracket_server::art::CREDIT_URL), "{path}: the credit's link");
    }
}

#[tokio::test]
async fn the_art_route_serves_pack_files_only() {
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let app = app(Some(dir.path().to_owned())).await;
    let c = reqwest::Client::new();
    let res = c.get(format!("{}/art/1/2/stock.png", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(res.headers()[header::CACHE_CONTROL], ART_CACHE);
    assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(res.bytes().await.unwrap().as_ref(), swatch([40, 200, 40], 4).as_slice());
    for path in [
        "/art/1/1/css.png",
        "/art/secret.txt",
        "/art/1/0/..%2F..%2Fsecret.txt",
        "/art/../Cargo.toml",
        "/art/1/0/css.jpg",
    ] {
        let res = c.get(format!("{}{path}", app.url)).send().await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
    }
    // A pack folder whose parent is configured (the art pack tool writes `<out>/art/`).
    let parent = tempfile::tempdir().unwrap();
    test_pack(&parent.path().join("art"));
    let app = app_with(parent.path()).await;
    let res = c.get(format!("{}/art/18/0/css.png", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
}

/// A page of cards asks for dozens of pictures at once: under the production rate limits (not the
/// test harness's raised ones), 64 concurrent `/art/` requests all succeed, quickly, and the
/// API still answers while they run. Each answer carries an ETag that revalidates to 304, and
/// a versioned address (`?v=`, as `site.js` asks) is cached for good.
#[tokio::test]
async fn many_pictures_at_once_all_load() {
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let defaults = autobracket_server::Config::new(Vec::new());
    let pack = dir.path().to_owned();
    let app = TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = Some(ArtConfig { dir: pack });
        cfg.rate_per_sec = defaults.rate_per_sec;
        cfg.rate_burst = defaults.rate_burst;
    })
    .await;
    let c = reqwest::Client::new();
    let start = std::time::Instant::now();
    let files = ["1/0/css.png", "1/0/stock.png", "1/2/css.png", "1/2/stock.png", "18/0/css.png", "18/0/stock.png"];
    let mut tasks = tokio::task::JoinSet::new();
    for i in 0..64 {
        let url = format!("{}/art/{}?v=t{i}", app.url, files[i % files.len()]);
        let c = c.clone();
        tasks.spawn(async move { c.get(url).send().await.map(|r| r.status().as_u16()) });
    }
    let api = c.get(format!("{}/v1/events", app.url)).send().await.unwrap();
    assert_eq!(api.status(), 200, "the API answers while the pictures load");
    let mut ok = 0;
    while let Some(r) = tasks.join_next().await {
        assert_eq!(r.unwrap().unwrap(), 200);
        ok += 1;
    }
    assert_eq!(ok, 64);
    assert!(start.elapsed() < std::time::Duration::from_secs(5), "took {:?}", start.elapsed());

    let res = c.get(format!("{}/art/1/0/css.png?v=abc", app.url)).send().await.unwrap();
    assert_eq!(res.headers()[header::CACHE_CONTROL], autobracket_server::art::ART_CACHE_PINNED);
    let tag = res.headers()[header::ETAG].to_str().unwrap().to_owned();
    let res = c.get(format!("{}/art/1/0/css.png", app.url)).header(header::IF_NONE_MATCH, &tag).send().await.unwrap();
    assert_eq!(res.status(), 304);
    assert_eq!(res.headers()[header::ETAG].to_str().unwrap(), tag);
    assert_eq!(res.headers()[header::CACHE_CONTROL], ART_CACHE);
}

/// Stage pictures: `stages/<id>/card.webp` in the pack (or beside it) is listed in the manifest
/// block and served as WebP; without the folder the block lists none and the route has nothing.
#[tokio::test]
async fn stage_pictures_are_listed_and_served() {
    let c = reqwest::Client::new();
    let block = |body: &str| -> serde_json::Value {
        let start = body.find(r#"id="ab-art">"#).unwrap() + r#"id="ab-art">"#.len();
        let end = start + body[start..].find("</script>").unwrap();
        serde_json::from_str(&body[start..end]).unwrap()
    };
    // no stages folder: an empty list, no picture
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let app = app(Some(dir.path().to_owned())).await;
    seed(&app.state.db).await;
    let body = c.get(format!("{}/ladder", app.url)).send().await.unwrap().text().await.unwrap();
    assert_eq!(block(&body)["stages"], serde_json::json!([]));
    let res = c.get(format!("{}/art/stages/32/card.webp", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 404);

    // beside the pack (the pack's parent configured, `<dir>/art/` and `<dir>/stages/`): stage 31
    // has no card picture, so it is not listed
    let parent = tempfile::tempdir().unwrap();
    test_pack(&parent.path().join("art"));
    for (id, files) in [(32, &["card.webp", "full.webp"][..]), (2, &["card.webp"][..]), (31, &["full.webp"][..])] {
        let d = parent.path().join("stages").join(id.to_string());
        std::fs::create_dir_all(&d).unwrap();
        for f in files {
            std::fs::write(d.join(f), format!("RIFF{id}{f}")).unwrap();
        }
    }
    std::fs::write(parent.path().join("stages").join("notes.txt"), "x").unwrap();
    let app = app_with(parent.path()).await;
    seed(&app.state.db).await;
    let body = c.get(format!("{}/ladder", app.url)).send().await.unwrap().text().await.unwrap();
    assert_eq!(block(&body)["stages"], serde_json::json!([2, 32]));
    let res = c.get(format!("{}/art/stages/32/card.webp", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/webp");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"RIFF32card.webp");
    let res = c.get(format!("{}/art/stages/32/full.webp", app.url)).send().await.unwrap();
    assert_eq!(res.status(), 200);
    for path in ["/art/stages/2/full.webp", "/art/stages/notes.txt", "/art/stages/32/card.png", "/art/stages/32/..%2F..%2Fart%2Fmanifest.json"] {
        let res = c.get(format!("{}{path}", app.url)).send().await.unwrap();
        assert_eq!(res.status(), 404, "{path}");
    }
}

async fn app_with(dir: &Path) -> TestApp {
    app(Some(dir.to_owned())).await
}

#[tokio::test]
async fn mains_are_the_most_played_character_in_its_most_played_costume() {
    let app = app(None).await;
    seed(&app.state.db).await;
    let mut conn = app.state.db.acquire().await.unwrap();
    let season = ladder::mains(&mut conn, MainsOf::Season(1)).await.unwrap();
    assert_eq!(season.get(&(0, 1)), Some(&(2, 2)), "Fox, costume 2");
    assert_eq!(season.get(&(0, 2)), Some(&(9, 0)), "an unknown costume is costume 0");
    let sets = ladder::mains(&mut conn, MainsOf::Sets(&[1])).await.unwrap();
    assert_eq!(sets.get(&(1, 1)), Some(&(2, 2)));
    assert!(ladder::mains(&mut conn, MainsOf::Sets(&[])).await.unwrap().is_empty());
    drop(conn);
    let c = reqwest::Client::new();
    let set: serde_json::Value =
        c.get(format!("{}/ladder/api/sets/1", app.url)).send().await.unwrap().json().await.unwrap();
    assert_eq!(set["a"]["main"], serde_json::json!([2, 2]));
    assert_eq!(set["b"]["main"], serde_json::json!([9, 0]));
    assert_eq!(set["games"][0]["costume_a"], 2);
    assert!(set["games"][0]["costume_b"].is_null());
}

/// No art is ever committed: no PNG anywhere under a folder named `art` in the repository.
#[test]
fn no_png_under_an_art_folder_in_the_repo() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    let mut stack = vec![(root.clone(), false)];
    while let Some((dir, under_art)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            if path.is_dir() {
                // Build output and git-ignored scratch are not the repo.
                if ["target", ".git", ".superpowers", "node_modules"].contains(&name.as_str()) {
                    continue;
                }
                stack.push((path, under_art || name == "art"));
            } else if under_art && name.to_ascii_lowercase().ends_with(".png") {
                found.push(path);
            }
        }
    }
    assert!(found.is_empty(), "art in the repo: {found:?}");
}
