//! The `/l/` twin page of `melee://` links. Synthetic values only (code `ABCD-123`, made-up
//! hashes and ids). Requests go out raw over TCP so the path reaches the server exactly as
//! written (an HTTP client would normalise `..` and `%2e`).

use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "common/copy_rule.rs"]
mod copy_rule;

const SHA: &str = "ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01ab01";
const SHARE: &str = "0123456789abcdef0123456789abcdef";

async fn app() -> TestApp {
    TestApp::spawn(|cfg| cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() })).await
}

struct Got {
    status: u16,
    headers: String,
    body: String,
}

/// `GET <target>` as written, HTTP/1.0 so the answer is not chunked.
async fn get(app: &TestApp, target: &str) -> Got {
    let addr = app.url.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!("GET {target} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
    let status = head.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    Got { status, headers: head.to_ascii_lowercase(), body: body.to_owned() }
}

/// The page's link data block (the typed result as JSON).
fn data(body: &str) -> serde_json::Value {
    let block = body
        .split("<script type=\"application/json\" id=\"link-data\">")
        .nth(1)
        .and_then(|s| s.split("</script>").next())
        .expect("a link-data block");
    serde_json::from_str(block).expect("link data is JSON")
}

fn assert_unsupported(got: &Got, what: &str) {
    assert_eq!(got.status, 404, "{what}: status");
    assert!(got.body.contains("id=\"lk-label\">Unsupported link</span>"), "{what}: label");
    assert!(!got.body.contains("id=\"link-data\""), "{what}: no link data");
    assert!(got.headers.contains("cache-control: no-store"), "{what}: not cached");
    assert!(!got.body.contains("melee://"), "{what}: no melee:// in the body");
    assert!(got.headers.contains("content-type: text/html"), "{what}: an HTML page");
}

#[tokio::test]
async fn twin_page_valid_verbs() {
    let app = app().await;
    let cases: Vec<(String, &str, String)> = vec![
        (
            format!("/l/replay?sha256={}&start=120&end=600", SHA.to_uppercase()),
            "Replay",
            format!("melee://v1/replay?sha256={SHA}&start=120&end=600"),
        ),
        (
            "/l/replay?session=mode.direct-2026-01-01T00:00:00.00-ABCD123&game=2&t=1m23s".into(),
            "Replay",
            "melee://v1/replay?session=mode.direct-2026-01-01T00:00:00.00-ABCD123&game=2&tb=0&start=4980".into(),
        ),
        (
            format!("/l/replay?url=https%3A%2F%2Freplays.example.com%2Fg%2F1.slp&sha256={SHA}"),
            "Replay",
            format!("melee://v1/replay?url=https:%2F%2Freplays.example.com%2Fg%2F1.slp&sha256={SHA}"),
        ),
        ("/l/ladder/set/mrs:42".into(), "Ladder set", "melee://v1/ladder/set/mrs:42".into()),
        (format!("/l/recap/{SHARE}/"), "Recap", format!("melee://v1/recap/{SHARE}")),
        ("/l/spectate?code=abcd-123&x-unknown=1".into(), "Spectate", "melee://v1/spectate?code=ABCD-123".into()),
    ];
    for (path, label, href) in cases {
        let got = get(&app, &path).await;
        assert_eq!(got.status, 200, "{path}");
        assert!(got.body.contains(&format!("<h1 id=\"title\">{label}</h1>")), "{path}: label {label}");
        assert!(got.body.contains(&format!("id=\"lk-label\">{label}</span>")), "{path}: shown label {label}");
        let d = data(&got.body);
        assert_eq!(d["label"], label, "{path}");
        assert_eq!(d["href"], href, "{path}");
        assert!(got.headers.contains("content-security-policy: default-src 'none'; script-src 'sha256-"), "{path}");
        assert!(got.headers.contains("cache-control: public, max-age="), "{path}");
    }
    // the fields, as labels and values
    let d = data(&get(&app, "/l/spectate?code=abcd-123").await.body);
    assert_eq!(d["fields"], serde_json::json!([["Code", "ABCD#123"]]));
    // web fallbacks: recap -> /r/, an mrs set -> the set page, nothing else
    let d = data(&get(&app, &format!("/l/recap/{SHARE}")).await.body);
    assert_eq!(d["web"], serde_json::json!({"label": "View recap", "href": format!("/r/{SHARE}")}));
    let d = data(&get(&app, "/l/ladder/set/mrs:42").await.body);
    assert_eq!(d["web"], serde_json::json!({"label": "View set", "href": "/ladder/sets/42"}));
    let d = data(&get(&app, "/l/ladder/set/mrs:not_a_number").await.body);
    assert!(d["web"].is_null(), "no set page for a non-numeric id");
    let d = data(&get(&app, "/l/spectate?code=ABCD-123").await.body);
    assert!(d["web"].is_null());
}

#[tokio::test]
async fn twin_page_rejects_bad_links() {
    let app = app().await;
    let long = format!("/l/recap/{}?pad={}", SHARE, "a".repeat(2049 - "melee://v1/recap/".len() - SHARE.len() - "?pad=".len()));
    assert_eq!(long.len() - "/l/".len() + "melee://v1/".len(), 2049);
    let cases = [
        format!("/l/v2/recap/{SHARE}"),
        "/l/teleport?to=1".into(),
        "/l/x-vendor/thing".into(),
        long,
        format!("/l/recap/abc%00{SHARE}"),
        "/l/recap/..".into(),
        "/l/recap/%2e%2e".into(),
        "/l/recap/a//b".into(),
        "/l/spectate?code=ABCD-123&code=ABCD-124".into(),
        "/l/spectate?code=ABCD%23123".into(),
        "/l/spectate?code=1BCD-123".into(),
        "/l/spectate?code=ABCDE-123".into(),
        format!("/l/replay?sha256={}", &SHA[..63]),
        "/l/replay?url=http%3A%2F%2Freplays.example.com%2F1.slp".into(),
        "/l/replay?url=https%3A%2F%2Fuser%40replays.example.com%2F1.slp".into(),
        "/l/replay?url=https%3A%2F%2F10.0.0.1%2F1.slp".into(),
        "/l/replay?url=https%3A%2F%2Flocalhost%2F1.slp".into(),
        "/l/replay?url=https%3A%2F%2Freplays.example.com%2F1.slp%3Fsig%3D1".into(),
        format!("/l/replay?sha256={SHA}&start=10&t=5"),
        format!("/l/replay?sha256={SHA}&start=600&end=10"),
        format!("/l/replay?sha256={SHA}&t=25h"),
        "/l/replay?session=a..b&game=1".into(),
        "/l/ladder/set/startgg:42".into(),
        "/l/recap".into(),
        "/l/".into(),
        format!("/l/recap/{SHARE}%C0%AF"),
    ];
    for path in &cases {
        assert_unsupported(&get(&app, path).await, path);
    }
}

#[tokio::test]
async fn twin_page_escapes_values() {
    let app = app().await;
    // injection attempts in id-shaped values are refused and never echoed
    for path in [
        "/l/recap/%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/l/recap/x%22onload%3D1",
        "/l/replay?session=%3Cimg%20src%3Dx%3E&game=1",
        "/l/replay?session=a%27%3B&game=1",
        "/l/ladder/set/mrs:%3C%2Fscript%3E",
    ] {
        let got = get(&app, path).await;
        assert_unsupported(&got, path);
        for bad in ["alert(1)", "onload", "<img", "%3C", "a';"] {
            assert!(!got.body.contains(bad), "{path}: {bad} echoed");
        }
    }
    // a valid value with URL characters stays inside the JSON block, escaped
    let got = get(&app, "/l/replay?url=https%3A%2F%2Freplays.example.com%2Fa%27b%26c%3B%2F1.slp").await;
    assert_eq!(got.status, 200);
    let block = got.body.split("id=\"link-data\">").nth(1).unwrap().split("</script>").next().unwrap();
    assert!(!block.contains('<') && !block.contains('>') && !block.contains('&'), "{block}");
    assert_eq!(data(&got.body)["href"], "melee://v1/replay?url=https:%2F%2Freplays.example.com%2Fa%27b%26c%3B%2F1.slp");
}

#[tokio::test]
async fn twin_page_auto_open_only_for_view_links() {
    let app = app().await;
    let view = [format!("/l/replay?sha256={SHA}"), "/l/replay?session=abc&game=1".into(), format!("/l/recap/{SHARE}")];
    let held = [
        "/l/ladder/set/mrs:42".to_owned(),
        "/l/spectate?code=ABCD-123".into(),
        "/l/replay?url=https%3A%2F%2Fmelee.rs%2F1.slp".into(),
        format!("/l/replay?url=https%3A%2F%2Freplays.example.com%2F1.slp&sha256={SHA}"),
    ];
    for p in &view {
        assert_eq!(data(&get(&app, p).await.body)["auto"], true, "{p}");
    }
    for p in &held {
        assert_eq!(data(&get(&app, p).await.body)["auto"], false, "{p}");
    }
}

#[tokio::test]
async fn twin_page_copy_is_labels() {
    let app = app().await;
    for p in [format!("/l/recap/{SHARE}"), "/l/spectate?code=ABCD-123".into(), "/l/nope".into()] {
        let body = get(&app, &p).await.body;
        assert_eq!(copy_rule::prose_in(&body), Vec::<String>::new(), "{p}");
    }
    let pages = autobracket_server::routes::assembled_pages();
    assert!(pages.iter().any(|(name, _)| *name == "link"), "the link page is assembled");
}
