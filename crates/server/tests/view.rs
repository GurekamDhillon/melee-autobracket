use std::path::Path;

use autobracket_server::config::VerifierMode;
use autobracket_server::testkit::TestApp;
use autobracket_server::Config;
use axum::http::StatusCode;
use bracket::Format;

async fn fetch(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(format!("{}{path}", app.url))
        .send()
        .await
        .unwrap()
}

/// Every public page, on a server with one event and one registered player.
async fn all_pages(app: &TestApp) -> Vec<String> {
    let event = app.create_event(Format::SingleElim).await;
    app.player("Maple").await;
    vec![
        "/".to_owned(),
        "/stream".to_owned(),
        "/live/1/1".to_owned(),
        "/schedule".to_owned(),
        "/history".to_owned(),
        "/players".to_owned(),
        "/players/Maple".to_owned(),
        "/privacy".to_owned(),
        "/terms".to_owned(),
        format!("/events/{event}"),
    ]
}

#[tokio::test]
async fn schedule_and_history_pages_fetch_their_data() {
    let app = TestApp::spawn(|_| {}).await;
    let schedule = fetch(&app, "/schedule").await.text().await.unwrap();
    for needle in [
        "/v1/events",
        ">Schedule<",
        ">Next<",
        "nextUp(events)",
    ] {
        assert!(schedule.contains(needle), "/schedule has {needle:?}");
    }
    let history = fetch(&app, "/history").await.text().await.unwrap();
    for needle in [
        "/v1/history",
        ">History<",
        ">Champion<",
        "\"Titles\"",
    ] {
        assert!(history.contains(needle), "/history has {needle:?}");
    }
}

#[tokio::test]
async fn pages_serve_html() {
    let app = TestApp::spawn(|_| {}).await;
    for path in all_pages(&app).await {
        let res = fetch(&app, &path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let ctype = res.headers()["content-type"].to_str().unwrap().to_string();
        assert!(
            ctype.starts_with("text/html"),
            "{path}: content-type {ctype:?}"
        );
        let body = res.text().await.unwrap();
        assert!(body.contains("<title>"), "{path}");
        assert_eq!(body.matches("<script>").count(), 1, "{path}: one <script>");
        assert_eq!(body.matches("<style>").count(), 1, "{path}: one <style>");
    }
}

#[tokio::test]
async fn player_page_matches_tag_in_any_case_and_rejects_unknown() {
    let app = TestApp::spawn(|_| {}).await;
    app.player("Maple").await;
    for path in ["/players/MAPLE", "/players/Ma%70le"] {
        let res = fetch(&app, path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let ctype = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert!(ctype.starts_with("text/html"), "{path}: {ctype}");
    }
    for path in ["/players/nobody", "/players/..%2Fetc"] {
        let res = fetch(&app, path).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{path}");
        let ctype = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert!(ctype.starts_with("application/json"), "{path}: {ctype}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert_eq!(body["error"], "no such player", "{path}");
    }
}

#[tokio::test]
async fn players_pages_fetch_their_data() {
    let app = TestApp::spawn(|_| {}).await;
    app.player("Maple").await;
    let body = fetch(&app, "/players").await.text().await.unwrap();
    assert!(body.contains("/ladder/api/leaderboard"));
    assert!(body.contains(r#"type="search""#));
    assert!(body.contains(">Players<"));
    let body = fetch(&app, "/players/Maple").await.text().await.unwrap();
    assert!(body.contains("/v1/players/"));
    assert!(body.contains("Head to head"));
    assert!(body.contains("\"Player · since \""));
    // The tag comes from the path, decoded.
    assert!(body.contains("decodeURIComponent(location.pathname"));
}

#[tokio::test]
async fn event_page_is_the_bracket_viewer() {
    let app = TestApp::spawn(|_| {}).await;
    let path = all_pages(&app).await.pop().unwrap();
    assert!(path.starts_with("/events/"), "{path}");
    let body = fetch(&app, &path).await.text().await.unwrap();
    assert!(body.contains("/v1/events/"));
    // Sets decided without play are labelled rather than shown as 0-0.
    assert!(body.contains("decided_by"));
    assert!(body.contains("Awarded"));
    // Games counted while the verifier was unavailable are counted under the title row.
    assert!(body.contains("view.unverified_games"));
    assert!(body.contains("\"Unverified games · \""));
    // The event id comes from the path, not a hash.
    assert!(body.contains("location.pathname"));
}

#[tokio::test]
async fn bracket_page_has_a_vertical_layout() {
    let app = TestApp::spawn(|_| {}).await;
    let id = app.create_event(Format::SingleElim).await;
    let page = fetch(&app, &format!("/events/{id}"))
        .await
        .text()
        .await
        .unwrap();
    for s in [
        "(orientation: portrait)",
        r#"[data-layout="vertical"]"#,
        ">Horizontal<",
        ">Vertical<",
        ">Live set ▸<",
        "aria-pressed",
        r#"try { return localStorage.getItem(LAYOUT_KEY); } catch"#,
        r#"try { localStorage.setItem(LAYOUT_KEY, value); } catch"#,
        r#"behavior: "auto""#,
        // A click wins for the visit even where storage refused to remember it.
        "chosen || storedLayout() ||",
    ] {
        assert!(page.contains(s), "{s} in the bracket page");
    }
    // Storage is touched only inside the two guarded functions.
    assert_eq!(page.matches("localStorage").count(), 2);
    // Everything the vertical layout shows is as wide as the page, never wider.
    assert!(page
        .contains(r#".board[data-layout="vertical"] .bracket { display: block; width: auto; }"#));
}

/// `page` without the vendored library's own code and stylesheet (between
/// `/*! vendor: … */` and `/*! end vendor */`, `view::VENDOR_BEGIN`): its error links and XML
/// namespaces are strings it never fetches.
fn own_part(page: &str) -> String {
    let mut out = String::new();
    let mut rest = page;
    while let Some(a) = rest.find("/*! vendor: ") {
        out.push_str(&rest[..a]);
        let Some(b) = rest[a..].find("/*! end vendor */") else {
            return out + &rest[a..];
        };
        rest = &rest[a + b..];
    }
    out + rest
}

#[tokio::test]
async fn pages_have_no_external_urls() {
    let app = TestApp::spawn(|_| {}).await;
    for path in all_pages(&app).await {
        let res = fetch(&app, &path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let body = own_part(&res.text().await.unwrap());
        assert!(!body.contains("http://"), "{path} references http://");
        assert!(!body.contains("https://"), "{path} references https://");
    }
}

#[test]
fn example_config_parses() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/autobracket.example.toml");
    let cfg = Config::load(&path).unwrap();
    let defaults = Config::new(cfg.to_keys.clone());
    assert_eq!(
        cfg.db_path,
        Path::new("/var/lib/autobracket/autobracket.sqlite")
    );
    assert_eq!(cfg.replay_dir, Path::new("/var/lib/autobracket/replays"));
    assert_eq!(cfg.bind, defaults.bind);
    assert_eq!(cfg.relay, defaults.relay);
    assert_eq!(cfg.rate_per_sec, defaults.rate_per_sec);
    assert_eq!(cfg.rate_burst, defaults.rate_burst);
    assert_eq!(cfg.set_stall_secs, defaults.set_stall_secs);
    assert_eq!(cfg.verifier.mode, VerifierMode::Off);
    assert_eq!(cfg.ruleset, defaults.ruleset);
    assert_eq!(cfg.max_connections, defaults.max_connections);
    assert_eq!(cfg.trusted_proxies, defaults.trusted_proxies);
    assert_eq!(cfg.no_show_grace_secs, defaults.no_show_grace_secs);
    assert_eq!(cfg.allow_direct_connect, defaults.allow_direct_connect);
    assert_eq!(cfg.stream_url, None);
}

/// The players page asks the API for a fixed few things, never one request per player: the
/// per-tag route belongs to the profile page, and the page's own fetches stay at three.
#[test]
fn players_page_makes_a_few_api_requests() {
    let js = include_str!("../assets/pages/players.js");
    assert!(!js.contains("/v1/players/"), "no request per player");
    let calls = js.matches("getJson(").count();
    // The leaderboard, the event count and the signed-in collection.
    assert!(calls <= 3, "{calls} getJson calls");
}

/// Standard base64 (with padding), as CSP hash sources use.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 (with padding) back to bytes.
fn base64_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        let v = ALPHABET.iter().position(|&a| a == c).expect("base64") as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// The text between the page's `<tag>` and `</tag>`.
fn inline_block<'a>(page: &'a str, tag: &str) -> &'a str {
    let open = format!("<{tag}>");
    let start = page.find(&open).unwrap() + open.len();
    let end = page[start..].find(&format!("</{tag}>")).unwrap() + start;
    assert_eq!(page.matches(&open).count(), 1, "one inline <{tag}>");
    &page[start..end]
}

#[tokio::test]
async fn pages_have_security_headers() {
    use sha2::{Digest, Sha256};
    let app = TestApp::spawn(|_| {}).await;
    for path in all_pages(&app).await {
        let res = fetch(&app, &path).await;
        let header = |name: &str| res.headers()[name].to_str().unwrap().to_owned();
        assert_eq!(header("x-content-type-options"), "nosniff", "{path}");
        let csp = header("content-security-policy");
        for directive in [
            "default-src 'none'",
            "connect-src 'self'",
            "https://cdn.discordapp.com;",
            "base-uri 'none'",
            "form-action 'none'",
            "frame-ancestors 'none'",
        ] {
            assert!(csp.contains(directive), "{path}: {directive} in {csp}");
        }
        // Fonts come from this server and nowhere else.
        assert!(csp.contains("font-src 'self';"), "{path}: {csp}");
        assert!(!csp.contains('*'), "{path}: no wildcard: {csp}");
        assert!(!csp.contains("unsafe"), "{path}: {csp}");
        // Discord's CDN (the account menu's avatar) is the one outside origin, and only an image.
        assert_eq!(csp.matches("https://cdn.discordapp.com").count(), 1, "{path}: {csp}");
        assert!(
            !csp.replace("https://cdn.discordapp.com", "").contains("http"),
            "{path}: no other external origins: {csp}"
        );
        let page = res.text().await.unwrap();
        for (tag, directive) in [("script", "script-src"), ("style", "style-src")] {
            let hash = base64(&Sha256::digest(inline_block(&page, tag).as_bytes()));
            let expected = format!("{directive} 'sha256-{hash}'");
            assert!(csp.contains(&expected), "{path}: {expected} in {csp}");
        }
    }
}

#[tokio::test]
async fn stream_page_without_a_stream() {
    let app = TestApp::spawn(|_| {}).await;
    let info: serde_json::Value = fetch(&app, "/v1/stream").await.json().await.unwrap();
    assert_eq!(info, serde_json::json!({ "url": null }));

    let res = fetch(&app, "/stream").await;
    assert_eq!(res.status(), StatusCode::OK);
    let csp = res.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    // No stream to frame: only this site (the pack overlay's frame, `site.js`).
    assert!(csp.ends_with("; frame-src 'self'"), "{csp}");
    let body = res.text().await.unwrap();
    for needle in [
        "/v1/stream",
        "\"No stream\"",
        "Now playing",
        "Up next",
        r#"allow="autoplay; fullscreen""#,
        r#"referrerpolicy="no-referrer""#,
        r#"title="Stream""#,
        r#"rel="noopener""#,
        ">Off air<",
    ] {
        assert!(body.contains(needle), "{needle:?} in the stream page");
    }
}

#[tokio::test]
async fn stream_page_frames_only_the_configured_origin() {
    let app = TestApp::spawn(|c| {
        c.stream_url = Some("https://live.example.org:8889/melee/".into());
    })
    .await;
    let info: serde_json::Value = fetch(&app, "/v1/stream").await.json().await.unwrap();
    assert_eq!(
        info,
        serde_json::json!({ "url": "https://live.example.org:8889/melee/" })
    );

    let res = fetch(&app, "/stream").await;
    assert_eq!(res.status(), StatusCode::OK);
    let csp = res.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        csp.contains("; frame-src 'self' https://live.example.org:8889"),
        "{csp}"
    );
    assert!(!csp.contains("/melee"), "the origin only: {csp}");
    assert_eq!(csp.matches("frame-src").count(), 1, "{csp}");
    // The rest of the policy is the one every page gets.
    for directive in [
        "default-src 'none'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(csp.contains(directive), "{directive} in {csp}");
    }
    let body = res.text().await.unwrap();
    assert!(
        !body.contains("http"),
        "the URL reaches the page as JSON only"
    );

    for path in all_pages(&app).await {
        if path == "/stream" {
            continue;
        }
        let res = fetch(&app, &path).await;
        let csp = res.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        // Only this site (the pack overlay's frame), never the stream's origin.
        assert!(csp.ends_with("; frame-src 'self'"), "{path}: {csp}");
        assert!(!csp.contains("live.example.org"), "{path}: {csp}");
        assert!(!csp.replace("https://cdn.discordapp.com", "").contains("http"), "{path}: {csp}");
    }
}

#[tokio::test]
async fn event_page_unknown_or_bad_id_is_json() {
    let app = TestApp::spawn(|_| {}).await;
    // The id is decimal digits as written, which is what the page script reads from the
    // address bar; a sign, an escape or anything else is a 400, not a page with a dead script.
    for (path, status) in [
        ("/events/99999", StatusCode::NOT_FOUND),
        ("/events/0", StatusCode::NOT_FOUND),
        ("/events/-1", StatusCode::BAD_REQUEST),
        ("/events/+1", StatusCode::BAD_REQUEST),
        ("/events/%31", StatusCode::BAD_REQUEST),
        ("/events/1%20", StatusCode::BAD_REQUEST),
        ("/events/abc", StatusCode::BAD_REQUEST),
        ("/events/99999999999999999999", StatusCode::BAD_REQUEST),
    ] {
        let res = fetch(&app, path).await;
        assert_eq!(res.status(), status, "{path}");
        let ctype = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert!(ctype.starts_with("application/json"), "{path}: {ctype}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert!(body["error"].is_string(), "{path}: {body}");
        if status == StatusCode::NOT_FOUND {
            assert_eq!(body["error"], "no such event", "{path}");
        }
    }
}

/// The landing page sends `#N` bookmarks to `/events/N`; with something live it is match day (the
/// live sets, the doors, the next bracket on the split-flap board, the latest set and result, the
/// top three as cards, the movers), with nothing live the poster (the latest result as the cover,
/// then the doors, the next bracket, the ladder and the movers). No empty-state sentence: a label
/// and a dash.
#[tokio::test]
async fn home_page_has_its_sections() {
    let app = TestApp::spawn(|_| {}).await;
    let body = fetch(&app, "/").await.text().await.unwrap();
    for needle in [
        r#"location.replace("/events/" +"#,
        r#"id="hm-a""#,
        r#"id="hm-b""#,
        "/ladder/api/me",
        "/ladder/api/leaderboard",
        "/v1/home?since=",
        ">Live now<",
        ">Next<",
        ">Latest<",
        ">Top of the ladder<",
        ">Movers<",
        "\"Join queue\"",
        "\"Sign up\"",
        "\"Champion\"",
        "\"Grand final\"",
        "AB.bracketLive(",
        "AB.ladderLive(",
        "AB.flapBoard(",
        "AB.countdown(",
        "AB.tradingCard(",
    ] {
        assert!(body.contains(needle), "the landing page has {needle:?}");
    }
    assert!(!body.contains("No events yet"), "no empty-state sentence");
}

/// `/v1/home`: the sets finished since the page's midnight, the day's movers with their places
/// now and before, and each event's format.
#[tokio::test]
async fn home_json_has_its_numbers() {
    let app = TestApp::spawn(|_| {}).await;
    let event = app.create_event(Format::SingleElim).await;
    let body: serde_json::Value = fetch(&app, "/v1/home").await.json().await.unwrap();
    assert!(body["movers"].as_array().unwrap().is_empty(), "{body}");
    assert_eq!(body["formats"][event.to_string()], "single_elim", "{body}");
    assert!(body["sets_since"].is_null(), "no ladder: {body}");
}

/// The "A vs B · round · score" line comes from one shared helper: both pages that list live
/// sets call `AB.liveSetLines`, and the line's format appears once per page (in the shared
/// script), never again in the page's own.
#[tokio::test]
async fn live_set_lines_are_built_once() {
    let app = TestApp::spawn(|_| {}).await;
    for path in ["/", "/stream"] {
        let body = fetch(&app, path).await.text().await.unwrap();
        assert!(body.contains("liveSetLines(view)"), "{path}");
        assert_eq!(
            body.matches(r#"" vs ""#).count(),
            1,
            "{path}: one line builder"
        );
        assert_eq!(body.matches("function liveSetLines").count(), 1, "{path}");
    }
}

/// A `/#N` visit leaves the page before it polls anything.
#[tokio::test]
async fn home_hash_redirect_returns_early() {
    let app = TestApp::spawn(|_| {}).await;
    let body = fetch(&app, "/").await.text().await.unwrap();
    assert!(body.contains("location.replace(\"/events/\" + m[1]);\n    return;\n  }"));
}

/// Every hover lift added by the public pages is neutralised under reduced motion.
#[tokio::test]
async fn reduced_motion_removes_every_hover_lift() {
    let app = TestApp::spawn(|_| {}).await;
    let css = fetch(&app, "/").await.text().await.unwrap();
    let reduced = css.split("prefers-reduced-motion: reduce").nth(1).unwrap();
    for selector in [
        ".set:hover",
        ".nav a:hover",
        ".layout button:hover",
        ".jump:hover",
        "option:hover",
        ".pill:hover, .pill:focus-visible { translate: none; }",
    ] {
        assert!(
            reduced.contains(selector),
            "{selector} under reduced motion"
        );
    }
}

/// A start time of 0 is "not set", like a `created_at` of 0: every page that shows an
/// event's time goes through the shared `knownTime` / `eventDate` helpers and never
/// tests `starts_at` for null or number alone.
#[tokio::test]
async fn zero_start_time_is_unknown_everywhere() {
    let app = TestApp::spawn(|_| {}).await;
    let event = app.create_event(Format::SingleElim).await;
    app.player("Maple").await;
    let site = fetch(&app, "/").await.text().await.unwrap();
    assert!(
        site.contains("function knownTime(t) {\n    return typeof t === \"number\" && t > 0;\n  }")
    );
    assert!(site.contains("function eventDate(sum) {"));
    for path in [
        "/".to_owned(),
        "/schedule".to_owned(),
        "/history".to_owned(),
        "/players/Maple".to_owned(),
        format!("/events/{event}"),
    ] {
        let body = fetch(&app, &path).await.text().await.unwrap();
        for bad in [
            "starts_at ??",
            "starts_at === null",
            "typeof ev.starts_at",
            "typeof sum.starts_at",
            "typeof summary.starts_at",
            "typeof a.starts_at",
        ] {
            assert!(!body.contains(bad), "{path} has {bad:?}");
        }
        assert!(
            body.contains("knownTime(") || body.contains("eventDate("),
            "{path} uses the shared helpers"
        );
    }
}

/// Wide screens: every page sits on the recap's 90rem column with its own title row; a wide panel
/// beside a 380 px side column (320 px from 1024 to 1279 px), one column under 1024 px.
#[tokio::test]
async fn wide_layouts_use_the_width() {
    let app = TestApp::spawn(|_| {}).await;
    let css = fetch(&app, "/").await.text().await.unwrap();
    assert!(css.contains(".page { flex: 1; max-width: 90rem; padding-block: 1.75rem 1rem; }"));
    assert!(css.contains(".ld-stage { display: grid; grid-template-columns: minmax(0, 1fr) 380px;"));
    let mid = css.split("@media (min-width: 1024px) and (max-width: 1279px)").nth(1).unwrap();
    assert!(mid.contains(".ld-stage { grid-template-columns: minmax(0, 1fr) 320px;"));
    let narrow = css.split("@media (max-width: 1023px)").nth(1).unwrap();
    assert!(narrow.contains(".ld-stage { grid-template-columns: minmax(0, 1fr);"));
}

/// The bracket's facts are title-row labels, never a sentence built from parts.
#[tokio::test]
async fn event_facts_are_labels() {
    let app = TestApp::spawn(|_| {}).await;
    let event = app.create_event(Format::SingleElim).await;
    let body = fetch(&app, &format!("/events/{event}"))
        .await
        .text()
        .await
        .unwrap();
    for label in ["stat(\"Entrants\"", "stat(\"Best of\"", "stat(\"Stocks\"", "stat(\"Timer\"", "stat(\"Champion\""] {
        assert!(body.contains(label), "{label}");
    }
    assert!(!body.contains("\"Champion: \""));
    assert!(!body.contains("text += \". \""));
}

/// Players never run a command line: the event page signs up on the website (Sign up when
/// signed in, Sign in when not, Withdraw once signed up), and no page names the client's
/// commands.
#[tokio::test]
async fn entering_is_a_website_button_not_a_command() {
    let app = TestApp::spawn(|_| {}).await;
    // The event page is 404 unless the event exists.
    let id = app.create_event(Format::SingleElim).await;
    let event_path = format!("/events/{id}");
    let event = fetch(&app, &event_path).await.text().await.unwrap();
    for needle in [
        "\"Sign up ▸\"",
        "\"Sign in ▸\"",
        "\"/signup\"",
        "\"x-ab-csrf\"",
        // signed up: withdraw takes a second click, never a browser dialog
        "\"Withdraw ▸\"",
        "\"Confirm withdraw ▸\"",
        "method: \"DELETE\"",
    ] {
        assert!(event.contains(needle), "{event_path} has {needle:?}");
    }
    assert!(!event.contains("confirm("), "no browser dialog");
    for path in ["/", "/schedule", &event_path, "/ladder", "/ladder/queue", "/players"] {
        let body = fetch(&app, path).await.text().await.unwrap();
        assert!(!body.contains("autobracket-client"), "{path}");
        assert!(!body.contains("howToEnter"), "{path}");
        assert!(!body.contains("For testers"), "{path}");
    }
}

/// The font files the page's stylesheet asks for, as paths.
fn font_paths(page: &str) -> Vec<&str> {
    const PREFIX: &str = "/assets/fonts/";
    page.match_indices(PREFIX)
        .map(|(at, _)| {
            let rest = &page[at..];
            let end = rest.find(['"', '\'', ')', ' ']).unwrap();
            &rest[..end]
        })
        .collect()
}

/// Every `url(/assets/fonts/…)` the assembled stylesheet asks for is served: the five Signal
/// faces (Barlow Condensed 700, Hasklig 400 and 500, Inter 400 and 600), as WOFF2.
#[tokio::test]
async fn every_font_url_is_served() {
    let app = TestApp::spawn(|_| {}).await;
    let page = fetch(&app, "/").await.text().await.unwrap();
    let mut paths = font_paths(&page);
    paths.sort_unstable();
    assert_eq!(
        paths,
        [
            "/assets/fonts/barlow-condensed-700.woff2",
            "/assets/fonts/hasklig-400.woff2",
            "/assets/fonts/hasklig-500.woff2",
            "/assets/fonts/inter-400.woff2",
            "/assets/fonts/inter-600.woff2",
        ],
        "one file per face"
    );
    for path in paths {
        let res = reqwest::get(format!("{}{path}", app.url)).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let header = |name: &str| res.headers()[name].to_str().unwrap().to_owned();
        assert_eq!(header("content-type"), "font/woff2", "{path}");
        assert_eq!(header("x-content-type-options"), "nosniff", "{path}");
        let cache = header("cache-control");
        assert!(cache.contains("immutable"), "{path}: {cache}");
        assert!(cache.contains("max-age=31536000"), "{path}: {cache}");
        let body = res.bytes().await.unwrap();
        assert!(body.starts_with(b"wOF2"), "{path} is a WOFF2 file");
    }
    // The retired faces are gone from the server too.
    for gone in ["bricolage-grotesque-800.woff2", "autobracket-text-700.woff2"] {
        let res = reqwest::get(format!("{}/assets/fonts/{gone}", app.url)).await.unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{gone}");
    }
}

/// The Envoy palette is gone: no page's stylesheet names an `--envoy-*` token, and the Signal
/// tokens are defined once, site-wide.
#[tokio::test]
async fn no_envoy_tokens_left() {
    let app = TestApp::spawn(|_| {}).await;
    for path in all_pages(&app).await {
        let page = fetch(&app, &path).await.text().await.unwrap();
        let css = inline_block(&page, "style");
        assert!(!css.contains("envoy"), "{path}: an Envoy token is left");
        for token in [
            "--c-bg:", "--c-raised:", "--c-rule:", "--c-text:", "--c-text-2:", "--c-muted:",
            "--c-chart:", "--c-accent:",
        ] {
            assert_eq!(css.matches(token).count(), 1, "{path}: {token} defined once");
        }
        for class in [".t-display", ".t-mono", ".badge-w", ".badge-l", ".delta-up", ".delta-down"] {
            assert!(css.contains(class), "{path}: {class}");
        }
        // Hasklig's code ligatures (`->`, `>=`) never fire in numbers and labels.
        assert!(
            css.contains(".t-mono, .t-label, .meta, .foot-credit, .delta-up, .delta-down, code { font-variant-ligatures: none; }"),
            "{path}: mono text without ligatures"
        );
        for retired in ["Bricolage", "Autobracket Text", "Source Sans", "JetBrains"] {
            assert!(!css.contains(retired), "{path}: {retired}");
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    for file in ["site.css", "site.js", "shell.html", "pages/recap.css", "pages/recap.js"] {
        let text = std::fs::read_to_string(root.join(file)).unwrap();
        assert!(!text.contains("envoy"), "{file}");
    }
}

/// The shell: the top bar of the calm pages (the lockup, Ladder · Events · Players · Watch, an
/// orange QUEUE that shows once the ladder answers), and a footer of the wordmark, the links
/// and the credit, with no prose.
#[tokio::test]
async fn shell_is_the_signal_top_bar_and_footer() {
    let app = TestApp::spawn(|_| {}).await;
    for path in all_pages(&app).await {
        let page = fetch(&app, &path).await.text().await.unwrap();
        let header = page.split("<header class=\"site\">").nth(1).unwrap();
        let header = header.split("</header>").next().unwrap();
        assert!(header.contains(r##"<use href="#i-mark"/>"##), "{path}: the bracket mark");
        assert!(
            header.contains(r#"MELEE<span class="wm-dot">.</span>RS"#),
            "{path}: the wordmark"
        );
        let nav = header.split("<nav").nth(1).unwrap().split("</nav>").next().unwrap();
        let labels: Vec<&str> = nav
            .split("</a>")
            .filter_map(|a| a.rsplit('>').next())
            .filter(|t| !t.trim().is_empty())
            .collect();
        assert_eq!(labels, ["Ladder", "Events", "Players", "Watch", "Highlights", "Download", "Moonwalk"], "{path}");
        assert!(
            header.contains(r#"<a class="btn btn-accent q-btn" id="nav-queue" href="/ladder/queue" hidden>QUEUE</a>"#),
            "{path}: the QUEUE button, hidden until the ladder answers"
        );
        assert!(
            header.contains(r#"<a class="live-pill" id="nav-live" href="/stream" hidden>"#),
            "{path}: the LIVE pill, hidden until the stream is on air"
        );
        assert!(header.contains(r#"<div class="acct" id="nav-acct" hidden>"#), "{path}: the account menu, hidden until signed in");
        let footer = page.split("<footer class=\"site\">").nth(1).unwrap();
        let footer = footer.split("</footer>").next().unwrap();
        assert!(footer.contains(r#"MELEE<span class="wm-dot">.</span>RS"#), "{path}: footer wordmark");
        assert!(footer.contains("#i-mark"), "{path}: the footer is the lockup too");
        assert!(footer.contains("Data from Lunar Melee (lunarmelee.com)"), "{path}: credit");
        assert!(!footer.contains("<p class=\"foot-line\""), "{path}: no prose");
        for gone in ["Autobracket", "run themselves", "i-burst\" x=", "#FFD84A", "rotate"] {
            assert!(!header.contains(gone) && !footer.contains(gone), "{path}: {gone}");
        }
        // The favicon: the mark on a #12161b tile, inline (img-src data: allows it).
        let icon = page.split(r#"<link rel="icon" href="data:image/svg+xml;base64,"#).nth(1);
        let icon = icon.and_then(|i| i.split('"').next()).expect("an inline SVG favicon");
        let icon = String::from_utf8(base64_decode(icon)).unwrap();
        assert!(icon.contains(r##"fill="#12161b""##), "{path}: the favicon tile: {icon}");
        assert!(icon.contains(r##"fill="#ff5a36""##), "{path}: the winner dot: {icon}");
        // The tab says where you are on melee.rs.
        assert!(page.contains(" · melee.rs</title>") || page.contains("<title>melee.rs</title>"), "{path}");
    }
    let home = fetch(&app, "/").await.text().await.unwrap();
    assert!(home.contains("<title>melee.rs</title>"));
    // The script shows QUEUE only when the ladder's probe answers.
    assert!(home.contains(r#"fetch("/ladder/api/on""#));
}

/// The top bar's end: the LIVE pill (to /stream, hidden), then QUEUE, Sign in, and the account
/// menu (hidden) with exactly the approved labels, as a menu button with its menu.
#[tokio::test]
async fn shell_bar_end_has_the_account_menu_and_live_pill() {
    let app = TestApp::spawn(|_| {}).await;
    let page = fetch(&app, "/").await.text().await.unwrap();
    let end = page.split(r#"<div class="bar-end" id="bar-end">"#).nth(1).unwrap();
    let end = end.split("</header>").next().unwrap();
    let pill = end.split(r#"id="nav-live""#).nth(1).unwrap().split("</a>").next().unwrap();
    assert!(pill.ends_with("LIVE"), "{pill}");
    assert!(end.find("nav-live") < end.find("nav-queue") && end.find("nav-signin") < end.find("nav-acct"));
    for needle in [
        r#"<button type="button" class="acct-btn" id="acct-btn" aria-haspopup="menu" aria-expanded="false" aria-controls="acct-menu" aria-label="Account">"#,
        r#"<span class="acct-badge num" id="acct-badge" aria-hidden="true" hidden></span>"#,
        r#"<ul class="acct-menu" id="acct-menu" role="menu" aria-labelledby="acct-btn" hidden>"#,
    ] {
        assert!(end.contains(needle), "{needle}");
    }
    let menu = end.split(r#"role="menu""#).nth(1).unwrap().split("</ul>").next().unwrap();
    assert!(menu.contains(r#"<li role="none" id="acct-admin" hidden>"#), "the Admin item starts hidden");
    let items: Vec<(&str, &str)> = menu
        .split(r#"<a role="menuitem""#)
        .skip(1)
        .map(|a| {
            let href = a.split(r#"href=""#).nth(1).unwrap().split('"').next().unwrap();
            let label = a.split('>').nth(1).unwrap().split('<').next().unwrap();
            (label, href)
        })
        .collect();
    assert_eq!(
        items,
        [
            ("My profile", "/me"),
            ("Packs", "/packs"),
            ("Settings", "/account/"),
            ("Moonwalk", "/moonwalk"),
            ("Admin", "/admin/"),
            ("Sign out", "/oauth2/sign_out"),
        ]
    );
    // The script fills in the way back after signing out.
    for needle in [r#""/oauth2/sign_out?rd=" + encodeURIComponent("#, r#"fetch("/v1/stream/live""#, "LIVE_POLL_MS = 60000"] {
        assert!(page.contains(needle), "{needle}");
    }
}

/// `GET /v1/stream/live`: on air only with a stream configured and a running event's set
/// ready; cached briefly.
#[tokio::test]
async fn stream_live_follows_the_stream_page() {
    let off = TestApp::spawn(|_| {}).await;
    let res = fetch(&off, "/v1/stream/live").await;
    assert_eq!(res.headers()["cache-control"], "public, max-age=30");
    assert_eq!(res.json::<serde_json::Value>().await.unwrap(), serde_json::json!({"live": false}));

    let app = TestApp::spawn(|c| c.stream_url = Some("https://live.example.org/melee/".into())).await;
    let live = |app: &TestApp| {
        let url = format!("{}/v1/stream/live", app.url);
        async move { reqwest::get(url).await.unwrap().json::<serde_json::Value>().await.unwrap()["live"].clone() }
    };
    assert_eq!(live(&app).await, false);
    let event = app.create_event(Format::SingleElim).await;
    sqlx::query("UPDATE events SET state = 'running' WHERE id = ?").bind(event).execute(&app.state.db).await.unwrap();
    assert_eq!(live(&app).await, false, "running, nothing ready");
    sqlx::query("INSERT INTO sets (event_id, set_id, state, wins0, wins1) VALUES (?, 1, 'ready', 0, 0)")
        .bind(event)
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(live(&app).await, true);
}

/// `/account` (the account menu's Settings): served with sign-in configured, 404 without.
#[tokio::test]
async fn account_settings_page_is_served_with_sign_in() {
    let off = TestApp::spawn(|_| {}).await;
    assert_eq!(fetch(&off, "/account").await.status(), StatusCode::NOT_FOUND);
    let on = TestApp::spawn_identity(|_| {}).await;
    let page = fetch(&on, "/account").await.text().await.unwrap();
    assert!(page.contains("/account/api/settings"));
    assert!(fetch(&on, "/account/").await.text().await.unwrap().contains("/account/api/settings"), "the slash form nginx redirects to");
}

/// The account page's recap setting is a switch (a button with `role="switch"` and its state in
/// `aria-checked`, named by its label), styled by the page's own sheet; a signed-out visitor
/// gets the Discord sign-in back to the page.
#[tokio::test]
async fn account_page_has_the_recap_switch() {
    let on = TestApp::spawn_identity(|_| {}).await;
    let res = fetch(&on, "/account/").await;
    assert_eq!(res.status(), StatusCode::OK);
    let page = res.text().await.unwrap();
    let switch = page.split("<button").find(|b| b.contains(r#"role="switch""#)).expect("a switch");
    let switch = switch.split('>').next().unwrap();
    assert!(switch.contains(r#"id="ac-recaps""#), "{switch}");
    assert!(switch.contains(r#"aria-checked="false""#), "{switch}");
    assert!(switch.contains(r#"aria-labelledby="ac-recaps-label""#), "{switch}");
    assert!(page.contains(r#"<span class="ac-row-label" id="ac-recaps-label">Public recaps</span>"#));
    // One switch per setting (the Dec 11 table), each saving its own key.
    for (key, label) in [
        ("recaps_public", "Public recaps"),
        ("hl_list", "Highlights page"),
        ("hl_share", "Share links"),
        ("hl_feature", "Featured on site"),
        ("hl_twitch", "On Twitch"),
        ("hl_opp_clip", "Clips by opponents"),
        ("skin_public", "Public skin"),
        ("save_replays", "Save my replays"),
    ] {
        let b = page.split("<button").find(|b| b.contains(&format!(r#"data-key="{key}""#))).expect(key);
        let named = b.split("aria-labelledby=\"").nth(1).unwrap().split('"').next().unwrap();
        assert!(page.contains(&format!(r#"id="{named}">{label}</span>"#)), "{key}: {label}");
    }
    // "Save my replays" carries the owner's line verbatim (Dec 12), read with its switch.
    assert!(page.contains(r#"id="ac-save-line">Saved replays improve rankings and highlights. Names and connect codes are removed first.</span>"#));
    assert!(page.contains(r#"aria-describedby="ac-save-line ac-save-state""#));
    assert!(page.contains(".ac-switch[aria-checked=\"true\"]"), "the page's own styles");
    assert!(page.contains(r#"href="/oauth2/sign_in?rd=/account/""#), "Sign in comes back here");
    assert!(page.contains(r#"href="/oauth2/sign_out?rd=/""#));
    assert!(!page.contains(r#"type="checkbox""#), "no bare checkbox");
}

/// `GET /ladder/api/on`: 204 with a ladder configured, the usual JSON 404 without.
#[tokio::test]
async fn ladder_probe_answers_only_when_configured() {
    let off = TestApp::spawn(|_| {}).await;
    let res = fetch(&off, "/ladder/api/on").await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let on = TestApp::spawn(|c| {
        c.ladder = Some(autobracket_server::ladder::LadderConfig {
            members_only: false,
            one_sided: autobracket_server::ladder::OneSided::Accept,
            ..Default::default()
        });
    })
    .await;
    let res = fetch(&on, "/ladder/api/on").await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}

/// The shared sparkline helper is in every page's script, once.
#[tokio::test]
async fn shared_sparkline_helper() {
    let app = TestApp::spawn(|_| {}).await;
    let page = fetch(&app, "/").await.text().await.unwrap();
    assert_eq!(page.matches("function spark(points, opts)").count(), 1);
    assert!(page.contains("poll, markNav, spark,"));
}

/// Assets stay LF in every checkout, so the CSP hashes computed from them cannot change.
#[test]
fn assets_are_pinned_to_lf() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.gitattributes");
    let text = std::fs::read_to_string(root).unwrap();
    assert!(text.lines().any(|l| l.trim() == "crates/server/assets/** text eol=lf"), "{text}");
}

#[tokio::test]
async fn unknown_font_is_json_404() {
    let app = TestApp::spawn(|_| {}).await;
    for name in ["nope.woff2", "README.md", "..%2Fshell.html"] {
        let res = reqwest::get(format!("{}/assets/fonts/{name}", app.url))
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{name}");
        let ctype = res.headers()["content-type"].to_str().unwrap().to_owned();
        assert!(ctype.starts_with("application/json"), "{name}: {ctype}");
        let body: serde_json::Value = res.json().await.unwrap();
        assert!(body["error"].is_string(), "{name}: {body}");
    }
}

/// The round names in `docs/api.md` ("Round names") are the ones the shared script uses.
///
/// This compares text, it does not run the script: for each side, the names the doc lists
/// counting back from the last round must appear in the script as that side's list, in the
/// same order, and the numbered and grand-final names must appear as written. It proves the
/// two cannot drift apart in wording or order; it does not prove the script picks the right
/// entry for a given round.
#[test]
fn round_names_match_the_doc() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let doc = std::fs::read_to_string(root.join("../../docs/api.md")).unwrap();
    let page = std::fs::read_to_string(root.join("assets/site.js")).unwrap();
    let section = doc.split_once("## 7. Round names").unwrap().1;
    // Up to the next section.
    let section = section.split_once("\n## ").map_or(section, |(s, _)| s);
    let rows: Vec<[&str; 3]> = section
        .lines()
        .filter_map(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            match cells[..] {
                [_, side, round, name, _] if side != "Side" && !side.starts_with('-') => {
                    Some([side, round, name])
                }
                _ => None,
            }
        })
        .collect();
    assert_eq!(rows.len(), 13, "{rows:?}");

    for (side, key) in [
        ("Winners", "Winners"),
        ("Losers", "Losers"),
        ("Single elimination", "Single"),
    ] {
        // "last", "last − 1", … in the order the doc gives them.
        let named: Vec<String> = rows
            .iter()
            .filter(|[s, round, _]| *s == side && round.starts_with("last"))
            .map(|[_, _, name]| format!("\"{name}\""))
            .collect();
        let list = format!("{key}: [{}],", named.join(", "));
        assert!(page.contains(&list), "the script has `{list}`");
        // The numbered rounds: "Winners round N" is built as "Winners round " + round.
        let [_, _, numbered] = rows
            .iter()
            .find(|[s, round, _]| *s == side && *round == "earlier")
            .unwrap();
        let stem = format!("\"{} \"", numbered.strip_suffix(" N").unwrap());
        assert!(page.contains(&stem), "the script has {stem}");
    }
    for [_, _, name] in rows.iter().filter(|[s, _, _]| *s == "Grand final") {
        assert!(
            page.contains(&format!("\"{name}\"")),
            "the script has {name:?}"
        );
    }
}

/// Every route in every route table of `docs/api.md` (section 4 and the section 8.x tables
/// that continue it: every row whose first cell is an HTTP method) exists with its method.
#[tokio::test]
async fn documented_routes_exist() {
    let doc =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api.md"))
            .unwrap();
    let tables = doc
        .lines()
        .filter(|l| l.starts_with("| Method | Path | Who |"))
        .count();
    assert_eq!(
        tables, 8,
        "section 4 and sections 8.1 to 8.7 each have a route table"
    );
    // With sign-in configured, so the web routes (8.x) answer 401 rather than not existing.
    let app = TestApp::spawn_identity(|_| {}).await;
    // Redirects are not followed: a documented redirect (`/account/packs`) exists when it
    // answers, whatever its target needs (`/packs` is 404 without `[ladder]`).
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    // Rows of section 4's table, counted exactly; the section 8.x tables grow with their tasks.
    let mut section_4 = 0;
    let mut in_section_4 = false;
    for line in doc.lines() {
        if line.starts_with("## ") {
            in_section_4 = line.starts_with("## 4. ");
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let [_, method, path, ..] = cells[..] else {
            continue;
        };
        if !["GET", "POST", "DELETE", "PUT", "PATCH"].contains(&method) {
            continue;
        }
        // `{name}` placeholders become 1.
        let mut concrete = String::new();
        let mut rest = path.trim_matches('`');
        while let Some((before, after)) = rest.split_once('{') {
            concrete.push_str(before);
            concrete.push('1');
            rest = after.split_once('}').unwrap().1;
        }
        concrete.push_str(rest);
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let res = client
            .request(method.clone(), format!("{}{concrete}", app.url))
            .send()
            .await
            .unwrap();
        let status = res.status();
        let body = res.text().await.unwrap();
        assert_ne!(
            status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {concrete}"
        );
        assert!(
            !body.contains("no such route"),
            "{method} {concrete}: {body}"
        );
        if in_section_4 {
            section_4 += 1;
        }
    }
    // Exact: a route added to the section 4 router must be added to its table too.
    assert_eq!(section_4, 41, "routes in the section 4 table");
}

/// The final-review fixes that live in page scripts, pinned as text.
#[tokio::test]
async fn final_review_page_fixes() {
    let app = TestApp::spawn(|_| {}).await;
    let event = app.create_event(Format::SingleElim).await;

    // The landing keeps the shell's title; its live set cards link to the set on the bracket
    // (or to the live view when the game is streamed).
    let home = fetch(&app, "/").await.text().await.unwrap();
    assert!(home.contains("<title>melee.rs</title>"));
    assert!(
        !home.contains("document.title"),
        "the landing keeps the shell's title"
    );
    let live_card = home.split("function bracketLive").nth(1).unwrap();
    let live_card = live_card.split("function ratingDelta").next().unwrap();
    assert!(live_card.contains(r##"eventHref(ev.id) + "#set-" + line.id"##));
    assert!(live_card.contains(r#""/live/" + key"#));

    // The Players nav item is current on a profile page.
    assert!(home.contains(
        r#"else if (href !== "/" && here.startsWith(href + "/")) a.setAttribute("aria-current", "true");"#
    ));
    assert!(home.contains(".nav a[aria-current] {"));

    // Tags on the bracket page link to the player's profile; the id comes from the path as
    // the server accepts it: decimal digits only.
    let bracket = fetch(&app, &format!("/events/{event}"))
        .await
        .text()
        .await
        .unwrap();
    assert!(bracket.contains("function tagLink(tag)"));
    assert!(bracket.contains("a.href = AB.playerHref(tag);"));
    assert_eq!(
        bracket.matches("tagLink(").count(),
        5,
        "defined once; set rows, entrants, champion box, title-row champion"
    );
    assert!(bracket.contains(r#"/^\/events\/(\d+)$/.exec(location.pathname)"#));

    // The stream page drops a running event that vanished and keeps the rest.
    let stream = fetch(&app, "/stream").await.text().await.unwrap();
    assert!(stream.contains("if (err && err.status === 404) return null;"));

    // A tie lists every player at that place.
    let history = fetch(&app, "/history").await.text().await.unwrap();
    assert!(history.contains("placings.filter((p) => p.place === place"));
}

/// Classes Task 8 took out of the stylesheet (the sticker tilts, the old footer lines, the
/// violet scene, the old wordmark): no page may still ask for them.
const REMOVED_CLASSES: &[&str] = &["foot-id", "foot-line", "scene", "tl1", "tl2", "tr1", "tr2", "word"];

/// The class names a page asks for: its `class="…"` attributes and every whitespace-separated
/// token of its script's string literals (where `el(tag, "a b")` and `classList.add` put them).
fn class_tokens(page: &str) -> Vec<String> {
    let mut out = Vec::new();
    for attr in page.split("class=\"").skip(1) {
        let v = attr.split('"').next().unwrap_or("");
        out.extend(v.split_whitespace().map(str::to_owned));
    }
    let script = page.split("<script>").nth(1).and_then(|s| s.split("</script>").next()).unwrap_or("");
    for lit in script.split('"').skip(1).step_by(2) {
        out.extend(lit.split_whitespace().map(str::to_owned));
    }
    out
}

/// Every page assembles, and asks for no class Task 8 removed. The served pages draw the
/// shared Signal layout: a title row (`ld-head`; the recap's `rd-head`, Moonwalk's `mw-bar`) on
/// the 90rem column.
#[tokio::test]
async fn every_page_assembles_and_uses_new_tokens() {
    let pages = autobracket_server::routes::assembled_pages();
    assert_eq!(pages.len(), 25, "{:?}", pages.iter().map(|p| p.0).collect::<Vec<_>>());
    for (name, page) in &pages {
        assert!(!own_part(page).contains("{{"), "{name}: a placeholder is left");
        let tokens = class_tokens(page);
        for gone in REMOVED_CLASSES {
            assert!(!tokens.iter().any(|t| t == gone), "{name}: asks for the removed class {gone:?}");
        }
        if *name == "account" {
            continue; // a placeholder, unrouted: an empty <main>
        }
        // The recap and Moonwalk draw their own title rows.
        let head = match *name {
            "recap" => "rd-head",
            "moonwalk" => "mw-bar",
            _ => "ld-head",
        };
        assert!(page.contains(head), "{name}: the Signal title row");
        // The calm pages are built from the shared ld-* pieces in site.css, not page sheets.
        assert!(page.contains(".ld-stage {"), "{name}: the shared layout");
    }
    // The bracket keeps its tree.
    let event = &pages.iter().find(|p| p.0 == "event").unwrap().1;
    for kept in ["function renderBracket", "sideRounds(", "\"set-\" + set.id", "data-layout"] {
        assert!(event.contains(kept), "the bracket keeps {kept:?}");
    }
}

/// Melee's ids (characters, stages) are defined once, in site.js, and every page that names
/// them goes through `AB.charName` / `AB.stageName`.
#[test]
fn melee_ids_live_in_site_js_only() {
    for (name, page) in autobracket_server::routes::assembled_pages() {
        assert_eq!(page.matches("const CHARS = [").count(), 1, "{name}: one character table");
        assert_eq!(page.matches("const STAGES = {").count(), 1, "{name}: one stage table");
    }
}

/// The lockup's gap is 0.53 of the wordmark's cap height (the brand kit's GAP_CAPS): about
/// 5.5 px beside the 24 px wordmark, in the top bar and in the footer.
#[test]
fn lockup_gap_matches_the_brand_kit() {
    let (_, home) = autobracket_server::routes::assembled_pages().into_iter().find(|p| p.0 == "home").unwrap();
    let brand = home.split("\n.brand {").nth(1).unwrap().split('}').next().unwrap();
    assert!(brand.contains("gap: 5.5px;"), "{brand}");
    let footer = home.split("<footer class=\"site\">").nth(1).unwrap().split("</footer>").next().unwrap();
    assert!(footer.contains("class=\"brand foot-brand\""), "the footer is a lockup: {footer}");
    assert!(footer.contains(r##"<use href="#i-mark"/>"##), "{footer}");
}

/// A notice ends a page's loading: every error path shows one, and showing one clears the main
/// region's `aria-busy`, so a page whose data never came is not left busy.
#[tokio::test]
async fn a_notice_clears_aria_busy() {
    let app = TestApp::spawn(|_| {}).await;
    let page = fetch(&app, "/schedule").await.text().await.unwrap();
    let notice = page.split("function setNotice").nth(1).unwrap();
    let notice = notice.split("\n  }\n").next().unwrap();
    assert!(notice.contains(r#"if (text && main) main.removeAttribute("aria-busy");"#), "{notice}");
}

/// Moonwalk: the page's policy is every page's plus `'wasm-unsafe-eval'`, and the parser is
/// served as wasm.
#[tokio::test]
async fn moonwalk_page_and_wasm() {
    use sha2::{Digest, Sha256};
    let app = TestApp::spawn(|_| {}).await;
    let res = fetch(&app, "/moonwalk").await;
    assert_eq!(res.status(), StatusCode::OK);
    let csp = res.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    let page = res.text().await.unwrap();
    let hash = base64(&Sha256::digest(inline_block(&page, "script").as_bytes()));
    assert!(
        csp.contains(&format!("script-src 'self' 'wasm-unsafe-eval' 'sha256-{hash}';")),
        "{csp}"
    );
    // Its pack's modules come from this server; its card images are data: (no blob: images).
    assert!(csp.contains("img-src data: https://cdn.discordapp.com;"), "{csp}");
    assert!(!csp.contains("blob: ;") && csp.ends_with("; worker-src blob:; frame-src 'self'"), "{csp}");
    // The cards' script and styles ride in the page's one script and style.
    let script = inline_block(&page, "script");
    let cards = script.find("const MoonwalkCards = ").expect("the cards script");
    assert!(cards < script.find("(function () {
  const { el } = AB;").expect("the page script"));
    assert_eq!(inline_block(&page, "style").matches("/* mwc:begin */").count(), 1);
    for directive in [
        "default-src 'none'",
        "connect-src 'self';",
        "form-action 'none'",
    ] {
        assert!(csp.contains(directive), "{directive} in {csp}");
    }
    assert!(!csp.replace("https://cdn.discordapp.com", "").contains("http") && !csp.contains('*'), "{csp}");
    assert_eq!(csp.matches("unsafe").count(), 1, "{csp}");
    assert!(page.contains("id=\"mw-dir\" webkitdirectory"));
    let other = fetch(&app, "/schedule").await;
    let other_csp = other.headers()["content-security-policy"].to_str().unwrap();
    assert!(!other_csp.contains("wasm"), "{other_csp}");

    // Moonwalk runs on the shared engine: its one script carries engine.js.
    assert_eq!(inline_block(&page, "script").matches("const Engine = ").count(), 1);

    // The old wasm address stays, for open tabs and cached pages: the engine's bytes.
    let res = fetch(&app, "/assets/moonwalk.wasm").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/wasm");
    let old = res.bytes().await.unwrap();
    assert_eq!(&old[..4], b"\0asm");
    let engine = fetch(&app, "/assets/stats_engine.wasm").await.bytes().await.unwrap();
    assert_eq!(old, engine);
}

/// A ladder server with one finished, recapped set; returns it and the recap's share id.
async fn recap_app() -> (TestApp, String) {
    use autobracket_server::ladder::{LadderConfig, OneSided};
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: false,
            one_sided: OneSided::Accept,
            ..LadderConfig::default()
        })
    })
    .await;
    let db = &app.state.db;
    let mut ids = Vec::new();
    for sub in ["a", "b"] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id",
        )
        .bind(sub)
        .fetch_one(db)
        .await
        .unwrap();
        ids.push(id);
    }
    let set: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', 2, 0, ?, 'played', 1, 1, 1) RETURNING id",
    )
    .bind(ids[0])
    .bind(ids[1])
    .bind(ids[0])
    .fetch_one(db)
    .await
    .unwrap();
    for (acc, before, after) in [(ids[0], 1500.0, 1520.0), (ids[1], 1500.0, 1480.0)] {
        sqlx::query(
            "INSERT INTO ladder_rating_history
                 (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
             VALUES (?, 1, ?, ?, 300, ?, 290, 1)",
        )
        .bind(acc)
        .bind(set)
        .bind(before)
        .bind(after)
        .execute(db)
        .await
        .unwrap();
    }
    for no in 1..=2 {
        sqlx::query(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 damage_a, damage_b, port_a, port_b)
             VALUES (?, ?, ?, 'counted', 1, 31, 20, 2, 0, 1, 0, 3600, 'test', 'x', 40, 90, 1, 2)",
        )
        .bind(set)
        .bind(format!("k{no}"))
        .bind(no)
        .execute(db)
        .await
        .unwrap();
    }
    let mut c = db.acquire().await.unwrap();
    autobracket_server::recap::build_set_recaps(&mut c, set, 100).await.unwrap();
    let share: String = sqlx::query_scalar(
        "SELECT share_id FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?",
    )
    .bind(set)
    .bind(ids[0])
    .fetch_one(db)
    .await
    .unwrap();
    (app, share)
}

/// The shared engine glue (`Engine`) is in the recap page's one script, after the site
/// script, and in no other page.
#[tokio::test]
async fn engine_js_only_on_engine_pages() {
    use sha2::{Digest, Sha256};
    let (app, share) = recap_app().await;
    let res = fetch(&app, &format!("/r/{share}")).await;
    let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
    let page = res.text().await.unwrap();
    assert_eq!(page.matches("<script>").count(), 1);
    let script = inline_block(&page, "script");
    // Still one script, pinned by its hash.
    let hash = base64(&Sha256::digest(script.as_bytes()));
    assert!(csp.contains(&format!("'sha256-{hash}'")), "{hash} in {csp}");
    let engine = script.find("const Engine = ").expect("Engine in the recap script");
    let site = script.find("poll, markNav, spark, showQueue,").expect("site script");
    assert!(site < engine, "the site script comes first");
    assert_eq!(script.matches("const Engine = ").count(), 1);
    for path in all_pages(&app).await {
        let page = fetch(&app, &path).await.text().await.unwrap();
        assert!(!page.contains("const Engine = "), "{path}");
    }
}

/// Only the engine pages may compile wasm and start blob: workers; every other page keeps the
/// base policy.
#[tokio::test]
async fn wasm_csp_only_on_engine_pages() {
    let (app, share) = recap_app().await;
    let res = fetch(&app, &format!("/r/{share}")).await;
    let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
    assert!(
        csp.starts_with("default-src 'none'; script-src 'wasm-unsafe-eval' 'sha256-"),
        "{csp}"
    );
    assert!(csp.contains("; worker-src blob:"), "{csp}");
    assert_eq!(csp.matches("unsafe").count(), 1, "{csp}");
    for path in all_pages(&app).await {
        let res = fetch(&app, &path).await;
        let csp = res.headers()["content-security-policy"].to_str().unwrap();
        assert!(!csp.contains("wasm"), "{path}: {csp}");
        assert!(!csp.contains("worker-src"), "{path}: {csp}");
    }
}

#[tokio::test]
async fn stats_engine_wasm_served() {
    let app = TestApp::spawn(|_| {}).await;
    let res = fetch(&app, "/assets/stats_engine.wasm").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/wasm");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    let body = res.bytes().await.unwrap();
    let file = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/stats_engine/stats_engine.wasm"),
    )
    .unwrap();
    assert_eq!(&body[..], &file[..]);
    assert_eq!(&body[..4], b"\0asm");
}

/// The wasm's version: the first 16 hex digits of its SHA-256, as the committed stamp records it.
fn wasm_version() -> String {
    let stamp = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/stats_engine/stats_engine.wasm.stamp"),
    )
    .unwrap();
    let sha = stamp.lines().find_map(|l| l.strip_prefix("wasm ")).expect("stamp has wasm");
    sha.trim()[..16].to_owned()
}

/// The engine pages load the wasm at its versioned address (the current stamp's hash), so a
/// deploy never pairs a new page with an old cached wasm: that address is cached for good, and
/// the bare addresses (old pages, open tabs) revalidate every time.
#[tokio::test]
async fn engine_wasm_is_versioned_by_its_stamp() {
    let (app, share) = recap_app().await;
    let versioned = format!("/assets/stats_engine.wasm?v={}", wasm_version());
    for path in ["/moonwalk".to_owned(), format!("/r/{share}")] {
        let page = fetch(&app, &path).await.text().await.unwrap();
        let script = inline_block(&page, "script");
        assert!(script.contains(&format!("const WASM_URL = \"{versioned}\";")), "{path}");
        assert!(!script.contains("\"/assets/stats_engine.wasm\""), "{path}: a bare wasm address");
    }

    let res = fetch(&app, &versioned).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "public, max-age=31536000, immutable");
    assert_eq!(res.headers()["content-type"], "application/wasm");

    let client = reqwest::Client::new();
    for bare in ["/assets/stats_engine.wasm", "/assets/moonwalk.wasm", "/assets/stats_engine.wasm?v=0000000000000000"] {
        let res = fetch(&app, bare).await;
        assert_eq!(res.status(), StatusCode::OK, "{bare}");
        assert_eq!(res.headers()["cache-control"], "no-cache", "{bare}");
        let etag = res.headers()["etag"].to_str().unwrap().to_owned();
        assert_eq!(etag, format!("\"{}\"", wasm_version()), "{bare}");
        let again = client
            .get(format!("{}{bare}", app.url))
            .header("if-none-match", &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED, "{bare}");
        assert!(again.bytes().await.unwrap().is_empty());
    }
}

/// The wasm routes, and only they, answer gzip and brotli to a browser that asks.
#[tokio::test]
async fn engine_wasm_is_compressed_on_request() {
    let app = TestApp::spawn(|_| {}).await;
    let client = reqwest::Client::new();
    let plain = fetch(&app, "/assets/stats_engine.wasm").await.bytes().await.unwrap();
    for path in ["/assets/stats_engine.wasm", "/assets/moonwalk.wasm"] {
        for (enc, magic) in [("gzip", Some(&[0x1f_u8, 0x8b][..])), ("br", None)] {
            let res = client
                .get(format!("{}{path}", app.url))
                .header("accept-encoding", enc)
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()["content-encoding"], enc, "{path}");
            let body = res.bytes().await.unwrap();
            assert!(body.len() * 2 < plain.len(), "{path} {enc}: {} of {}", body.len(), plain.len());
            if let Some(m) = magic {
                assert_eq!(&body[..2], m);
            }
            println!("{path} {enc}: {} bytes (plain {})", body.len(), plain.len());
        }
    }
    // A page is not compressed by this layer.
    let res = client
        .get(format!("{}/moonwalk", app.url))
        .header("accept-encoding", "gzip, br")
        .send()
        .await
        .unwrap();
    assert!(res.headers().get("content-encoding").is_none());
}

// ---- the recap's model tabs (Danger, Openings, Habits) -------------------------------------

/// Runs `tests/recap_models.mjs` case `case` (the model tabs' logic, recap-models.js, under
/// Node). Without Node it fails on CI (`CI` set) and is skipped, with a note, elsewhere.
fn recap_models_js(case: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match std::process::Command::new("node")
        .arg(dir.join("tests/recap_models.mjs"))
        .arg(dir)
        .arg(case)
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "recap_models.mjs needs node on CI: {e}");
            eprintln!("recap_models.mjs skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&format!("recap models ok: {case}")), "{text}");
}

/// The recap API as the page gets it.
async fn recap_api(app: &TestApp, share: &str) -> serde_json::Value {
    fetch(app, &format!("/ladder/api/recaps/{share}")).await.json().await.unwrap()
}

/// Without model ids the Danger and Openings tabs are absent; Habits (no weights) stays. The
/// API says which models there are: none on a server without any.
#[tokio::test]
async fn recap_without_models_has_no_model_tabs() {
    let (app, share) = recap_app().await;
    let r = recap_api(&app, &share).await;
    assert_eq!(r["models"], serde_json::json!({"danger": null, "punish": null, "habits": null}));
    // The page's tab list, on the shared logic.
    recap_models_js("noModels");
    // The page takes its tabs from that logic, and only starts the engine for frames.
    let page = fetch(&app, &format!("/r/{share}")).await.text().await.unwrap();
    let script = inline_block(&page, "script");
    assert_eq!(script.matches("const RecapModels = ").count(), 1);
    assert!(script.contains("RecapModels.tabs(R, M)"));
    assert!(script.contains("Engine.pool(1, "));
    recap_models_js("numbers");
}

/// A game whose replay the server cannot give as frames has `frames: null`, and the page leaves
/// it out of the worker's jobs and the model tabs. `ports` are the viewer's, per game.
#[tokio::test]
async fn recap_tabs_hide_game_without_frames() {
    let (app, share) = recap_app().await;
    let db = &app.state.db;
    let set: i64 = sqlx::query_scalar("SELECT id FROM ladder_sets").fetch_one(db).await.unwrap();
    // Game 1's replay is on disk; game 2's is not.
    sqlx::query("UPDATE ladder_games SET replay_sha256 = 'a0' || game_no").execute(db).await.unwrap();
    let path = app.state.cfg.replay_dir.join("ladder").join(set.to_string());
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("a01.slp"), b"synthetic").unwrap();
    let r = recap_api(&app, &share).await;
    assert_eq!(
        r["frames"],
        serde_json::json!([format!("/ladder/api/sets/{set}/frames/1"), null])
    );
    assert_eq!(r["ports"], serde_json::json!([1, 1]));
    // A stored name that is not a hash is never made into a path.
    sqlx::query("UPDATE ladder_games SET replay_sha256 = 'zz01' WHERE game_no = 1").execute(db).await.unwrap();
    std::fs::write(path.join("zz01.slp"), b"synthetic").unwrap();
    assert_eq!(recap_api(&app, &share).await["frames"], serde_json::json!([null, null]));
    // A set that is no longer finished gives no frames at all.
    sqlx::query("UPDATE ladder_sets SET state = 'disputed'").execute(db).await.unwrap();
    let r = recap_api(&app, &share).await;
    assert_eq!(r["frames"], serde_json::json!([null, null]));
    recap_models_js("framesGate");
}

/// The Population column is the viewer's own matchup and rating band, or a dash: never the
/// all-ratings cell the shrinkage falls back to. Without the table there is no column.
#[test]
fn recap_population_is_the_exact_cell() {
    recap_models_js("population");
    let (_, page) = autobracket_server::routes::assembled_pages()
        .into_iter()
        .find(|(name, _)| *name == "recap")
        .expect("the recap page");
    // The page takes the population from that lookup, and no longer from sm_shrink.
    assert!(page.contains("RecapModels.popShares(M.pop, h.pair, R.band)"));
    assert!(page.contains("const withPop = RecapModels.hasPop(M);"));
}

/// `band` is the viewer's rating quartile among the season's rated players (0..3), `null`
/// while the viewer is unrated.
#[tokio::test]
async fn recap_band_is_the_viewers_quartile() {
    let (app, share) = recap_app().await;
    let db = &app.state.db;
    assert_eq!(recap_api(&app, &share).await["band"], serde_json::Value::Null);
    let viewer: i64 = recap_api(&app, &share).await["viewer"].as_i64().unwrap();
    let mut others = Vec::new();
    for sub in ["c", "d", "e", "f", "g", "h"] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id",
        )
        .bind(sub)
        .fetch_one(db)
        .await
        .unwrap();
        others.push(id);
    }
    // Five rated players below the viewer, and one above who never played a set (not rated).
    let rate = |id: i64, rating: f64, sets: i64| {
        sqlx::query(
            "INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
             VALUES (?, 1, ?, 60, 0.06, ?, 0, 0, 1)",
        )
        .bind(id)
        .bind(rating)
        .bind(sets)
    };
    rate(viewer, 1600.0, 3).execute(db).await.unwrap();
    for (i, &id) in others[..5].iter().enumerate() {
        rate(id, 1400.0 + i as f64, 2).execute(db).await.unwrap();
    }
    rate(others[5], 1900.0, 0).execute(db).await.unwrap();
    assert_eq!(recap_api(&app, &share).await["band"], 3);
    sqlx::query("UPDATE ladder_ratings SET rating = 1000 WHERE account_id = ?").bind(viewer).execute(db).await.unwrap();
    assert_eq!(recap_api(&app, &share).await["band"], 0);
}

/// The organiser page carries labels and numbers only.
#[test]
fn admin_page_has_no_prose() {
    #[path = "common/copy_rule.rs"]
    mod copy_rule;
    let (_, page) = autobracket_server::routes::assembled_pages()
        .into_iter()
        .find(|(name, _)| *name == "admin")
        .expect("the admin page");
    assert_eq!(copy_rule::prose_in(&page), Vec::<String>::new());
}

/// The structural prose guard covers the model tabs' strings: the recap page still carries
/// labels and numbers only, and the new labels are in it.
#[test]
fn prose_guard_passes() {
    #[path = "common/copy_rule.rs"]
    mod copy_rule;
    let (_, page) = autobracket_server::routes::assembled_pages()
        .into_iter()
        .find(|(name, _)| *name == "recap")
        .expect("the recap page");
    for label in ["\"Danger\"", "\"Openings\"", "\"Habits\"", "\"Time in danger\"", "\"Peak\"", "\"Actual\"",
        "\"Expected\"", "\"vs expected\"", "\"Best\"", "\"Worst\"", "\"Out of shield\"", "\"Ledge\"", "\"Getup\""] {
        assert!(page.contains(label), "{label}");
    }
    assert_eq!(copy_rule::prose_in(&page), Vec::<String>::new());
}
