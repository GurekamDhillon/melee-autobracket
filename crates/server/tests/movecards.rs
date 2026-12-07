//! Move card faces (`/cards/move/…`, `/cards/whiff/…`, `/cards/moment/…`, `/badges/…`): until the
//! season's move stats are wired in, every face is a 404; the art pack serves the move
//! silhouettes under `/art/badges/…` and moment shapes under `/art/moments/…`. The pack here is
//! generated: a plain polygon, never real art.

use std::path::{Path, PathBuf};

use autobracket_server::art::ArtConfig;
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use reqwest::header;

const SHAPE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024"><path fill="#000" d="M300 960 L500 300 L780 420 L620 960 Z"/><circle id="impact" cx="760" cy="430" r="12"/></svg>"##;

fn test_pack(dir: &Path) {
    std::fs::write(dir.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    for f in [
        "badges/fox/shine.svg",
        "badges/fox/shine-fx.svg",
        "badges/any/tech-whiff.svg",
        "moments/7.svg",
    ] {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, SHAPE).unwrap();
    }
    std::fs::write(dir.join("badges/fox/notes.txt"), "not served").unwrap();
}

async fn app(art: Option<PathBuf>) -> TestApp {
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: false,
            ..LadderConfig::default()
        });
        cfg.art = art.map(|dir| ArtConfig { dir });
    })
    .await
}

#[tokio::test]
async fn a_missing_face_is_a_404_and_the_silhouettes_are_served() {
    let dir = tempfile::tempdir().unwrap();
    test_pack(dir.path());
    let app = app(Some(dir.path().to_owned())).await;
    let get = |path: &str| reqwest::get(format!("{}{path}", app.url));

    for path in [
        "/cards/move/1/1/fox/shine.png",
        "/cards/move/1/1/fox/shine.png?variant=fx",
        "/cards/whiff/1/1/fox/shine.png",
        "/badges/1/1/fox/shine.png",
        "/cards/moment/7.png",
        "/cards/move/1/1/samus/missile.png",
        // not a move the character can earn, not a catalog name, a bad file name
        "/cards/move/1/1/fox/knee.png",
        "/cards/move/1/1/wolf/shine.png",
        "/cards/move/1/1/fox/shine.jpg",
        "/cards/moment/x.png",
    ] {
        assert_eq!(get(path).await.unwrap().status(), 404, "{path}");
    }
    // the player card route still answers next to them
    assert_eq!(get("/cards/1/1.png").await.unwrap().status(), 404);

    for path in [
        "/art/badges/fox/shine.svg",
        "/art/badges/fox/shine-fx.svg",
        "/art/badges/any/tech-whiff.svg",
        "/art/moments/7.svg",
    ] {
        let res = get(path).await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "image/svg+xml",
            "{path}"
        );
        assert!(
            res.headers().contains_key(header::CONTENT_SECURITY_POLICY),
            "{path}"
        );
    }
    for path in [
        "/art/badges/fox/notes.txt",
        "/art/badges/fox/knee.svg",
        "/art/badges/fox/idle.svg",
    ] {
        assert_eq!(get(path).await.unwrap().status(), 404, "{path}");
    }

    // Without an art pack: 404 too.
    let bare = self::app(None).await;
    assert_eq!(
        reqwest::get(format!("{}/badges/1/1/fox/shine.png", bare.url))
            .await
            .unwrap()
            .status(),
        404
    );
}
