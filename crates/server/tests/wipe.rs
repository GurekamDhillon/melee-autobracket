//! The page-transition wipe (`src/wipe.rs`): pages carry its style block only when the art
//! pack has a wipe; the block is pinned by hash next to the page's own style; overlays never
//! get it; the copy rule still holds; and no wipe art is ever in the repository. The wipe here
//! is generated: two grey rectangles, never real art.

use std::path::{Path, PathBuf};

use autobracket_server::art::{ArtConfig, SVG_CSP};
use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use autobracket_server::wipe::STYLE_ID;
use reqwest::header;
use sha2::{Digest, Sha256};

#[path = "common/copy_rule.rs"]
mod copy_rule;

/// A synthetic two-frame wipe.
const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 100"><style>g{visibility:hidden;animation:f .1s step-end infinite}@keyframes f{0%{visibility:visible}50%{visibility:hidden}}.f1{animation-delay:-.05s}</style><g class="f0"><rect x="10" y="10" width="30" height="80" fill="grey"/></g><g class="f1"><rect x="40" y="10" width="30" height="80" fill="grey"/></g></svg>"#;
const JSON: &str = r#"{"frames":2,"fps":20,"aspect":0.8}"#;

fn pack(dir: &Path, wipe: Option<(&str, &str)>) {
    std::fs::write(dir.join("manifest.json"), r#"{"version":1,"chars":{}}"#).unwrap();
    if let Some((svg, json)) = wipe {
        std::fs::create_dir_all(dir.join("wipe")).unwrap();
        std::fs::write(dir.join("wipe/wipe.svg"), svg).unwrap();
        std::fs::write(dir.join("wipe/wipe.json"), json).unwrap();
    }
}

async fn app(art: Option<PathBuf>) -> TestApp {
    TestApp::spawn(move |cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
        cfg.art = art.map(|dir| ArtConfig { dir });
    })
    .await
}

const PAGES: [&str; 6] = ["/", "/schedule", "/players", "/ladder", "/ladder/queue", "/moonwalk"];

fn directive<'a>(csp: &'a str, name: &str) -> &'a str {
    csp.split(';').map(str::trim).find(|d| d.starts_with(name)).unwrap_or("")
}

/// The text of the `<style id="ab-wipe">` block, if the page has one.
fn wipe_block(body: &str) -> Option<&str> {
    let open = format!("<style id=\"{STYLE_ID}\">");
    let start = body.find(&open)? + open.len();
    Some(&body[start..start + body[start..].find("</style>")?])
}

fn sha(text: &str) -> String {
    use base64::Engine;
    format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(text.as_bytes())))
}

async fn get(url: &str) -> (String, String) {
    let res = reqwest::get(url).await.unwrap();
    assert_eq!(res.status(), 200, "{url}");
    let csp = res.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_owned();
    (csp, res.text().await.unwrap())
}

#[tokio::test]
async fn without_a_wipe_pages_are_unchanged() {
    let none = app(None).await;
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path(), None);
    let no_wipe = app(Some(dir.path().to_owned())).await;
    // A wipe whose numbers are out of range is no wipe.
    let bad = tempfile::tempdir().unwrap();
    pack(bad.path(), Some((SVG, r#"{"frames":2,"fps":20,"aspect":0}"#)));
    let bad = app(Some(bad.path().to_owned())).await;
    for path in PAGES {
        let (csp, body) = get(&format!("{}{path}", none.url)).await;
        assert!(wipe_block(&body).is_none() && !body.contains("view-transition"), "{path}");
        for other in [&no_wipe, &bad] {
            let (csp2, body2) = get(&format!("{}{path}", other.url)).await;
            assert!(wipe_block(&body2).is_none() && !body2.contains("view-transition"), "{path}");
            assert_eq!(directive(&csp2, "style-src"), directive(&csp, "style-src"), "{path}");
        }
    }
    for app in [&none, &no_wipe] {
        let res = reqwest::get(format!("{}/art/wipe/wipe.svg", app.url)).await.unwrap();
        assert_eq!(res.status(), 404);
    }
}

#[tokio::test]
async fn with_a_wipe_pages_carry_its_pinned_style_and_nothing_else() {
    let plain = app(None).await;
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path(), Some((SVG, JSON)));
    // Configured as the pack's parent, as the art pack tool writes it (`<out>/art/`), works too.
    let parent = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(parent.path().join("art")).unwrap();
    pack(&parent.path().join("art"), Some((SVG, JSON)));
    for app in [app(Some(dir.path().to_owned())).await, app(Some(parent.path().to_owned())).await] {
        for path in PAGES {
            let (csp, body) = get(&format!("{}{path}", app.url)).await;
            let (old_csp, old_body) = get(&format!("{}{path}", plain.url)).await;
            let css = wipe_block(&body).unwrap_or_else(|| panic!("{path}: no wipe block"));
            // The page is the old page plus the block (and the art manifest the ladder pages carry).
            let block = format!("<style id=\"{STYLE_ID}\">{css}</style>\n");
            let without = body.replacen(&block, "", 1);
            let without = match without.find(r#"<script type="application/json" id="ab-art">"#) {
                Some(i) => {
                    let end = i + without[i..].find("</script>\n").unwrap() + "</script>\n".len();
                    format!("{}{}", &without[..i], &without[end..])
                }
                None => without,
            };
            assert_eq!(without, old_body, "{path}: only the block is added");
            // The CSP: the page's own style hash still, plus the block's; images from self; all
            // other directives as before.
            assert_eq!(
                directive(&csp, "style-src"),
                format!("{} {}", directive(&old_csp, "style-src"), sha(css)),
                "{path}"
            );
            assert_eq!(directive(&csp, "img-src"), "img-src data: 'self' https://cdn.discordapp.com", "{path}");
            let others = |c: &str| {
                c.split(';')
                    .map(str::trim)
                    .filter(|d| !d.starts_with("style-src") && !d.starts_with("img-src"))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            assert_eq!(others(&csp), others(&old_csp), "{path}");
            // Every inline style is pinned: the page's first block and the wipe's.
            let first = body.split("<style>").nth(1).unwrap().split("</style>").next().unwrap();
            assert!(directive(&csp, "style-src").contains(&sha(first)), "{path}");
            assert_eq!(body.matches("<style").count(), 2, "{path}");
            // Motion-gated and View Transitions only.
            assert!(css.trim_start().starts_with("@media (prefers-reduced-motion: no-preference) {"), "{path}");
            assert!(css.contains("@supports selector(:active-view-transition)"), "{path}");
            assert!(css.contains("@view-transition { navigation: auto; }"), "{path}");
            assert!(css.contains("url(\"/art/wipe/wipe.svg?v="), "{path}");
            // The copy rule holds.
            assert_eq!(copy_rule::prose_in(&body), Vec::<String>::new(), "{path}");
        }
        // The silhouette is served as an inert image.
        let res = reqwest::get(format!("{}/art/wipe/wipe.svg?v=1", app.url)).await.unwrap();
        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(res.headers()[header::CONTENT_SECURITY_POLICY], SVG_CSP);
        assert_eq!(res.text().await.unwrap(), SVG);
        for p in ["/art/wipe/other.svg", "/art/wipe/wipe.placeholder.svg"] {
            assert_eq!(reqwest::get(format!("{}{p}", app.url)).await.unwrap().status(), 404, "{p}");
        }
    }
}

#[tokio::test]
async fn overlays_never_get_the_wipe_and_a_new_wipe_shows_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    pack(dir.path(), None);
    let app = app(Some(dir.path().to_owned())).await;
    let (_, body) = get(&format!("{}/", app.url)).await;
    assert!(wipe_block(&body).is_none());
    pack(dir.path(), Some((SVG, JSON)));
    let (_, body) = get(&format!("{}/", app.url)).await;
    assert!(wipe_block(&body).is_some(), "the wipe added to a running server shows");
    // Overlays: assembled pages under /overlay/ are left alone (the test path need not exist:
    // whatever answers there carries no wipe).
    let res = reqwest::get(format!("{}/overlay/nokey/scorebug", app.url)).await.unwrap();
    let body = res.text().await.unwrap();
    assert!(wipe_block(&body).is_none());
}

/// No wipe art is ever committed: no SVG or PNG under a folder named `wipe`, or under an `art`
/// folder, anywhere in the repository.
#[test]
fn no_wipe_art_in_the_repo() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    let mut stack = vec![(root, false)];
    while let Some((dir, under)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            if path.is_dir() {
                if ["target", ".git", ".superpowers", "node_modules"].contains(&name.as_str()) {
                    continue;
                }
                stack.push((path, under || name == "wipe" || name == "art"));
            } else {
                let lower = name.to_ascii_lowercase();
                if (under && (lower.ends_with(".svg") || lower.ends_with(".png"))) || lower.starts_with("wipe.") && lower.ends_with(".svg") {
                    found.push(path);
                }
            }
        }
    }
    assert!(found.is_empty(), "wipe art in the repo: {found:?}");
}
