//! The site's structure: the HTML "not found" page for browsers (API paths keep JSON).

use autobracket_server::testkit::TestApp;
use serde_json::{json, Value};

/// A client that does not follow redirects, so a test sees the server's own answer.
fn client() -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

/// `GET path` as a browser asks for a page.
async fn browser(app: &TestApp, path: &str) -> reqwest::Response {
    client()
        .get(format!("{}{path}", app.url))
        .header("accept", "text/html,application/xhtml+xml,*/*;q=0.8")
        .send()
        .await
        .unwrap()
}

/// `GET path` with no `Accept` header.
async fn plain(app: &TestApp, path: &str) -> reqwest::Response {
    client().get(format!("{}{path}", app.url)).send().await.unwrap()
}

#[tokio::test]
async fn unknown_page_path_gets_the_html_404() {
    let app = TestApp::spawn(|_| {}).await;
    for path in ["/nope", "/cards/nope/x/y/z/w", "/players/nobody", "/events/9", "/r/zzzz"] {
        let res = browser(&app, path).await;
        assert_eq!(res.status(), 404, "{path}");
        assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"), "{path}");
        assert_eq!(res.headers()["cache-control"], "no-store", "{path}");
        assert!(res.headers().contains_key("content-security-policy"), "{path}");
        let body = res.text().await.unwrap();
        assert!(body.contains("<title>Not found · melee.rs</title>"), "{path}");
        assert!(body.contains(r#"<body data-page="not-found">"#), "{path}");
        assert!(body.contains(r#"<nav class="nav" aria-label="Site">"#), "{path}: the site layout");
    }
}

#[tokio::test]
async fn api_paths_keep_json_for_browsers() {
    let app = TestApp::spawn(|_| {}).await;
    for path in ["/v1/events/9", "/v1/nope", "/ladder/api/players/999", "/cards/api/view/x",
                 "/account/api/nope", "/admin/api/nope", "/assets/nope.css", "/models/nope", "/art/nope"] {
        let res = browser(&app, path).await;
        assert_eq!(res.status(), 404, "{path}");
        assert_eq!(res.headers()["content-type"], "application/json", "{path}");
    }
}

#[tokio::test]
async fn non_browser_404_stays_json() {
    let app = TestApp::spawn(|_| {}).await;
    let res = plain(&app, "/nope").await;
    assert_eq!(res.headers()["content-type"], "application/json");
    assert_eq!(res.json::<Value>().await.unwrap(), json!({"error": "no such route"}));
    // A POST from a browser is not a page visit.
    let res = client().post(format!("{}/nope", app.url)).header("accept", "text/html").send().await.unwrap();
    assert_eq!(res.headers()["content-type"], "application/json");
}

#[tokio::test]
async fn head_and_the_link_twin_are_unchanged() {
    let app = TestApp::spawn(|_| {}).await;
    let res = client().head(format!("{}/nope", app.url)).header("accept", "text/html").send().await.unwrap();
    assert_eq!(res.status(), 404);
    assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
    // The /l/ twin's own "Unsupported link" page passes through untouched.
    let body = browser(&app, "/l/zzz").await.text().await.unwrap();
    assert!(body.contains(r#"data-page="link""#), "{body}");
}
