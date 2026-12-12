//! The site's structure: the HTML "not found" page for browsers (API paths keep JSON).

use autobracket_server::testkit::TestApp;
use serde_json::{json, Value};

#[path = "common/copy_rule.rs"]
mod copy_rule;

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

fn base_ladder() -> autobracket_server::ladder::LadderConfig {
    autobracket_server::ladder::LadderConfig {
        members_only: false,
        ..autobracket_server::ladder::LadderConfig::default()
    }
}

/// Inserts a set in `state` between two made-up accounts; returns its id.
async fn insert_set(app: &TestApp, state: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, created_at, last_activity_at)
         VALUES (1, 101, 102, 'AAA#1', 'BBB#2', 3, ?, 1, 1) RETURNING id",
    )
    .bind(state)
    .fetch_one(&app.state.db)
    .await
    .unwrap()
}

#[tokio::test]
async fn ladder_player_page_404s_for_unknown() {
    let app = TestApp::spawn(|cfg| cfg.ladder = Some(base_ladder())).await;
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (101, 'AAA#1', 1)")
        .execute(&app.state.db)
        .await
        .unwrap();
    let res = browser(&app, "/ladder/players/101").await;
    assert_eq!(res.status(), 200);
    assert!(res.text().await.unwrap().contains(r#"data-page="ladder-player""#));
    let res = browser(&app, "/ladder/players/999").await;
    assert_eq!(res.status(), 404);
    assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"));
    assert!(res.text().await.unwrap().contains(r#"data-page="not-found""#));
    let res = plain(&app, "/ladder/players/999").await;
    assert_eq!(res.status(), 404);
    assert_eq!(res.headers()["content-type"], "application/json");
}

#[tokio::test]
async fn ladder_set_page_matches_its_api() {
    let app = TestApp::spawn(|cfg| cfg.ladder = Some(base_ladder())).await;
    let done = insert_set(&app, "done").await;
    let live = insert_set(&app, "active").await;
    let pending = insert_set(&app, "pending").await;
    for (id, found) in [(done, true), (live, true), (pending, false), (999, false)] {
        let api = plain(&app, &format!("/ladder/api/sets/{id}")).await.status();
        assert_eq!(api == 404, !found, "api {id}");
        let page = browser(&app, &format!("/ladder/sets/{id}")).await;
        assert_eq!(page.status(), if found { 200 } else { 404 }, "page {id}");
        let body = page.text().await.unwrap();
        assert_eq!(body.contains(r#"data-page="not-found""#), !found, "page {id}");
        let plain_page = plain(&app, &format!("/ladder/sets/{id}")).await;
        assert_eq!(plain_page.status(), if found { 200 } else { 404 }, "plain {id}");
    }
}

#[tokio::test]
async fn guesses_redirect() {
    let app = TestApp::spawn(|_| {}).await;
    for (from, to, status) in [
        ("/events", "/schedule", 302),
        ("/brackets", "/schedule", 302),
        ("/bracket", "/schedule", 302),
        ("/results", "/schedule", 302),
        ("/live", "/stream", 302),
        ("/cards", "/players", 302),
        ("/binder", "/players", 302),
        ("/collection", "/players", 302),
        ("/account/packs", "/packs", 302),
        ("/settings", "/account/", 301),
        ("/login", "/oauth2/sign_in", 302),
        ("/signin", "/oauth2/sign_in", 302),
        ("/login?rd=%2Fladder", "/oauth2/sign_in?rd=%2Fladder", 302),
    ] {
        let res = plain(&app, from).await;
        assert_eq!(res.status().as_u16(), status, "{from}");
        assert_eq!(res.headers()["location"], to, "{from}");
    }
}

#[tokio::test]
async fn account_packs_redirects_with_identity() {
    use autobracket_server::testkit::TestWeb;
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let res = plain(&app, "/account/packs?x=1").await;
    assert_eq!(res.status(), 302);
    assert_eq!(res.headers()["location"], "/packs?x=1");

    let who = TestWeb::player("sub-packs");
    let token = app.id_token(&who).expect("a token");
    let res = client()
        .get(format!("{}/account/packs", app.url))
        .header("x-auth-request-user", "sub-packs")
        .header("x-id-token", format!("Bearer {token}"))
        .header("x-autobracket-proxy", autobracket_server::testkit::TEST_PROXY_SECRET)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 302);
    assert_eq!(res.headers()["location"], "/packs");
}

#[tokio::test]
async fn phase_one_guesses_are_temporary() {
    // Every GUESSES row but /settings is 302: a cached 301 would fight a later phase's move.
    let app = TestApp::spawn(|_| {}).await;
    for path in [
        "/events", "/brackets", "/bracket", "/results", "/live", "/cards", "/binder", "/collection",
        "/account/packs", "/login", "/signin",
    ] {
        assert_eq!(plain(&app, path).await.status().as_u16(), 302, "{path}");
    }
}

#[tokio::test]
async fn me_is_not_found_without_identity() {
    let app = TestApp::spawn(|_| {}).await;
    for path in ["/me", "/profile"] {
        let res = browser(&app, path).await;
        assert_eq!(res.status(), 404, "{path}");
        assert!(res.text().await.unwrap().contains(r#"data-page="not-found""#), "{path}");
    }
}

#[tokio::test]
async fn me_redirects_by_what_the_account_has() {
    use autobracket_server::testkit::TestWeb;
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    for path in ["/me", "/profile"] {
        let res = plain(&app, path).await;
        assert_eq!(res.status(), 302, "{path}");
        assert_eq!(res.headers()["location"], "/oauth2/sign_in?rd=%2Fme", "{path}");
        assert_eq!(res.headers()["cache-control"], "no-store", "{path}");
    }

    async fn account(app: &TestApp, sub: &str) -> i64 {
        let res = app.web(&TestWeb::player(sub)).get("/account/api/ping").await;
        assert_eq!(res.status(), 204);
        sqlx::query_scalar("SELECT id FROM accounts WHERE sub = ?")
            .bind(sub)
            .fetch_one(&app.state.db)
            .await
            .unwrap()
    }
    /// `GET path` as `sub`, behind the auth proxy, without following the redirect.
    async fn signed_in(app: &TestApp, sub: &str, path: &str) -> reqwest::Response {
        let who = TestWeb::player(sub);
        let token = app.id_token(&who).expect("a token");
        client()
            .get(format!("{}{path}", app.url))
            .header("x-auth-request-user", sub)
            .header("x-id-token", format!("Bearer {token}"))
            .header("x-autobracket-proxy", autobracket_server::testkit::TEST_PROXY_SECRET)
            .send()
            .await
            .unwrap()
    }
    async fn expect(app: &TestApp, sub: &str, to: &str) {
        for path in ["/me", "/profile"] {
            let res = signed_in(app, sub, path).await;
            assert_eq!(res.status(), 302, "{sub} {path}");
            assert_eq!(res.headers()["location"], to, "{sub} {path}");
            assert_eq!(res.headers()["cache-control"], "no-store", "{sub} {path}");
        }
    }

    let linked = account(&app, "sub-linked").await;
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (?, 'AAA#1', 1)")
        .bind(linked)
        .execute(&app.state.db)
        .await
        .unwrap();
    expect(&app, "sub-linked", &format!("/ladder/players/{linked}")).await;

    let owner = account(&app, "sub-owner").await;
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k-maple', 'Maple Leaf', 1, ?)")
        .bind(owner)
        .execute(&app.state.db)
        .await
        .unwrap();
    expect(&app, "sub-owner", "/players/Maple%20Leaf").await;

    // Both a linked code and a player row: the ladder profile wins.
    let both = account(&app, "sub-both").await;
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (?, 'BBB#2', 1)")
        .bind(both)
        .execute(&app.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k-both', 'Both', 1, ?)")
        .bind(both)
        .execute(&app.state.db)
        .await
        .unwrap();
    expect(&app, "sub-both", &format!("/ladder/players/{both}")).await;

    account(&app, "sub-bare").await;
    expect(&app, "sub-bare", "/account/").await;

    // A disabled account is refused, not bounced to sign-in (the proxy would send it straight back).
    let off = account(&app, "sub-off").await;
    sqlx::query("UPDATE accounts SET disabled_at = 1 WHERE id = ?")
        .bind(off)
        .execute(&app.state.db)
        .await
        .unwrap();
    for path in ["/me", "/profile"] {
        let res = signed_in(&app, "sub-off", path).await;
        assert_eq!(res.status(), 403, "{path}");
        assert!(res.headers().get("location").is_none(), "{path}");
    }
}

/// The footer's links as (label, href), in order.
fn footer_links(page: &str) -> Vec<(String, String)> {
    let footer = page.split(r#"<footer class="site">"#).nth(1).unwrap().split("</footer>").next().unwrap();
    let nav = footer.split(r#"<nav class="foot-nav""#).nth(1).unwrap().split("</nav>").next().unwrap();
    nav.split("<a ")
        .skip(1)
        .map(|a| {
            let href = a.split(r#"href=""#).nth(1).unwrap().split('"').next().unwrap();
            let label = a.split('>').nth(1).unwrap().split('<').next().unwrap();
            (label.to_owned(), href.to_owned())
        })
        .collect()
}

#[tokio::test]
async fn footer_links_the_sections() {
    let app = TestApp::spawn(|_| {}).await;
    let page = browser(&app, "/").await.text().await.unwrap();
    let links = footer_links(&page);
    let labels: Vec<&str> = links.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(labels, ["Ladder", "Events", "History", "Players", "Watch", "Highlights", "Moonwalk", "Privacy", "Terms"]);
    let links: Vec<(&str, &str)> = links.iter().map(|(l, h)| (l.as_str(), h.as_str())).collect();
    assert_eq!(
        links,
        [
            ("Ladder", "/ladder"),
            ("Events", "/schedule"),
            ("History", "/history"),
            ("Players", "/players"),
            ("Watch", "/stream"),
            ("Highlights", "/highlights"),
            ("Moonwalk", "/moonwalk"),
            ("Privacy", "/privacy"),
            ("Terms", "/terms"),
        ]
    );
}

/// The repo's copy of a legal page's markdown (`assets/legal/`), the one source its page is
/// rendered from.
fn legal_source(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("assets/legal/{name}.md"));
    std::fs::read_to_string(path).unwrap()
}

/// The words a page's `<main>` shows: tags dropped (a block's edge is a space, an inline tag's
/// is not), entities decoded, whitespace collapsed.
fn shown_text(html: &str) -> String {
    let main = html.split(r#"<main id="main""#).nth(1).unwrap().split("</main>").next().unwrap();
    let main = &main[main.find('>').unwrap() + 1..];
    let mut text = String::new();
    let mut tag: Option<String> = None;
    for c in main.chars() {
        match (&mut tag, c) {
            (None, '<') => tag = Some(String::new()),
            (Some(t), '>') => {
                let name = t.trim_start_matches('/').split_whitespace().next().unwrap_or("");
                if !["code", "strong", "em"].contains(&name) {
                    text.push(' ');
                }
                tag = None;
            }
            (Some(t), c) => t.push(c),
            (None, c) => text.push(c),
        }
    }
    let text = text
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Privacy and Terms are on by default: the site layout, the title row, the policy every page
/// has, and every line of the repo's markdown in the page's text, word for word.
#[tokio::test]
async fn legal_pages_serve_by_default() {
    let app = TestApp::spawn(|_| {}).await;
    for (name, title) in [("privacy", "Privacy"), ("terms", "Terms")] {
        let res = browser(&app, &format!("/{name}")).await;
        assert_eq!(res.status(), 200, "{name}");
        assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"), "{name}");
        let csp = res.headers()["content-security-policy"].to_str().unwrap().to_owned();
        assert!(csp.starts_with("default-src 'none'; script-src 'sha256-"), "{name}: {csp}");
        let page = res.text().await.unwrap();
        assert!(page.contains(&format!(r#"<body data-page="{name}">"#)), "{name}");
        assert!(page.contains(&format!("<title>{title} · melee.rs</title>")), "{name}");
        assert!(
            page.contains(&format!(r#"<div class="ld-name"><span class="ld-num ld-big">{title}</span></div>"#)),
            "{name}: the shared title row"
        );
        assert!(page.contains(r#"<nav class="nav" aria-label="Site">"#), "{name}: the site layout");
        assert!(!page.contains("{{"), "{name}: a placeholder is left");
        let shown = shown_text(&page);
        let source = legal_source(name);
        assert!(source.starts_with(&format!("# {title}\n")), "{name}: the markdown's title");
        for line in source.lines().filter(|l| !l.trim().is_empty()) {
            let words = line.trim_start_matches('#').trim_start_matches("- ").replace("**", "").replace('`', "");
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(shown.contains(&words), "{name}: the page lacks {words:?}");
        }
        // Rendered as markup, not shown as markdown.
        assert!(page.contains("<h2>") && page.contains("<p>"), "{name}");
        assert!(!shown.contains("## ") && !shown.contains("**"), "{name}");
        // The visible text is the owner's: the copy rule skips the legal article and nothing else.
        let rest = copy_rule::prose_in(&page);
        assert_eq!(rest, Vec::<String>::new(), "{name}");
    }
    let terms = browser(&app, "/terms").await.text().await.unwrap();
    assert!(terms.contains("<ul>\n<li>harass, threaten or abuse other players"), "lists render as lists");
}

/// `[site] legal_pages = false`: no pages (the HTML 404 for a browser, JSON for anything
/// else) and no footer links.
#[tokio::test]
async fn legal_pages_off() {
    let app = TestApp::spawn(|cfg| cfg.site.legal_pages = false).await;
    for path in ["/privacy", "/terms"] {
        let res = browser(&app, path).await;
        assert_eq!(res.status(), 404, "{path}");
        assert!(res.headers()["content-type"].to_str().unwrap().starts_with("text/html"), "{path}");
        let body = res.text().await.unwrap();
        assert!(body.contains(r#"<body data-page="not-found">"#), "{path}");
        let res = plain(&app, path).await;
        assert_eq!(res.status(), 404, "{path}");
        assert_eq!(res.headers()["content-type"], "application/json", "{path}");
    }
    for path in ["/", "/ladder-nope", "/history"] {
        let page = browser(&app, path).await.text().await.unwrap();
        let labels: Vec<String> = footer_links(&page).into_iter().map(|l| l.0).collect();
        assert_eq!(labels, ["Ladder", "Events", "History", "Players", "Watch", "Highlights", "Moonwalk"], "{path}");
        assert!(!page.contains("/privacy") && !page.contains("/terms"), "{path}");
    }
}

#[tokio::test]
async fn me_says_admin() {
    use autobracket_server::testkit::TestWeb;
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let admin: Value = app.web(&TestWeb::admin("sub-admin")).get("/ladder/api/me").await.json().await.unwrap();
    assert_eq!(admin["admin"], json!(true), "{admin}");
    let player: Value = app.web(&TestWeb::player("sub-player")).get("/ladder/api/me").await.json().await.unwrap();
    assert_eq!(player["admin"], json!(false), "{player}");
    let out: Value = plain(&app, "/ladder/api/me").await.json().await.unwrap();
    assert_eq!(out, json!({"account_id": null}));
}

#[tokio::test]
async fn live_and_moonwalk_link_onward() {
    let app = TestApp::spawn(|_| {}).await;
    let live = browser(&app, "/live/3/1").await.text().await.unwrap();
    assert!(live.contains(r#"id="lv-event""#), "{live}");
    assert!(live.contains(r#"id="lv-watch" href="/stream""#), "{live}");
    assert!(live.contains(r#"$("lv-event").href = "/events/" + eventId"#), "{live}");
    assert_eq!(copy_rule::prose_in(&live), Vec::<String>::new());

    let mw = browser(&app, "/moonwalk").await.text().await.unwrap();
    let bar = mw.split(r#"<div class="mw-bar">"#).nth(1).expect("mw-bar").split(r#"<div class="mw-controls""#).next().unwrap();
    let hrefs: Vec<&str> = bar
        .split("<a ")
        .skip(1)
        .filter_map(|a| a.split(r#"href=""#).nth(1)?.split('"').next())
        .collect();
    assert!(!hrefs.is_empty() && hrefs.iter().all(|h| h.starts_with('/')), "{bar}");
    assert_eq!(copy_rule::prose_in(&mw), Vec::<String>::new());
}

/// A rated 2–1 set between two new accounts, with its recaps built; returns (set, a's share id).
async fn recap_set(app: &TestApp) -> (i64, String) {
    let db = &app.state.db;
    let mut ids = Vec::new();
    for sub in ["a", "b"] {
        let id: i64 = sqlx::query_scalar("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES (?, 1, 1) RETURNING id")
            .bind(sub)
            .fetch_one(db)
            .await
            .unwrap();
        ids.push(id);
    }
    let (a, b) = (ids[0], ids[1]);
    let set: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
             winner, reason, created_at, last_activity_at, ended_at)
         VALUES (1, ?, ?, 'TEST#001', 'TEST#002', 3, 'done', 2, 1, ?, 'played', 1, 1, 1) RETURNING id",
    )
    .bind(a)
    .bind(b)
    .bind(a)
    .fetch_one(db)
    .await
    .unwrap();
    for (acc, after) in [(a, 1520.0), (b, 1480.0)] {
        sqlx::query(
            "INSERT INTO ladder_rating_history
                 (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
             VALUES (?, 1, ?, 1500, 300, ?, 290, 1)",
        )
        .bind(acc)
        .bind(set)
        .bind(after)
        .execute(db)
        .await
        .unwrap();
    }
    for (no, winner_side) in [(1, 1), (2, 0), (3, 0)] {
        sqlx::query(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, first_seen_at, stage, char_a,
                 char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 damage_a, damage_b, port_a, port_b)
             VALUES (?, ?, ?, 'counted', 1, 31, 20, 2, ?, 1, 0, 3600, 'test', 'x', 40, 90, 1, 2)",
        )
        .bind(set)
        .bind(format!("k{no}"))
        .bind(no)
        .bind(winner_side)
        .execute(db)
        .await
        .unwrap();
    }
    let mut c = db.acquire().await.unwrap();
    autobracket_server::recap::build_set_recaps(&mut c, set, 100).await.unwrap();
    drop(c);
    let share: String =
        sqlx::query_scalar("SELECT share_id FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?")
            .bind(set)
            .bind(a)
            .fetch_one(db)
            .await
            .unwrap();
    (set, share)
}

#[tokio::test]
async fn recap_json_names_its_set() {
    let app = TestApp::spawn(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, share) = recap_set(&app).await;
    let v: Value = plain(&app, &format!("/ladder/api/recaps/{share}")).await.json().await.unwrap();
    assert_eq!(v["set_id"], set, "{v}");
}

#[tokio::test]
async fn recap_page_links_back() {
    let app = TestApp::spawn(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (_, share) = recap_set(&app).await;
    let res = browser(&app, &format!("/r/{share}")).await;
    assert_eq!(res.status(), 200);
    let page = res.text().await.unwrap();
    assert!(page.contains(r#"id="rc-set""#), "the Set button");
    assert!(page.contains(r#""/ladder/sets/" + encodeURIComponent(R.set_id)"#), "the set link");
    assert!(page.contains(r#""/ladder/players/" + encodeURIComponent("#), "the player links");
    // The links sit on the names the page shows: the head's "vs" and the hero's labels.
    assert!(page.contains(r#"$("rd-vs").replaceChildren("vs ", playerLink(r.opponent))"#), "the vs name");
    assert!(page.contains("label.append(playerLink(who))"), "the hero's names");
    // The shell's visually hidden h1 stays plain text: no focusable links nobody sees.
    assert!(page.contains(r#"$("title").textContent = title"#), "the h1 is text");
    assert!(!page.contains(r#"$("title").replaceChildren"#) && !page.contains(r#"$("title").append"#), "no anchors in the h1");
    // Set ▸ on the Summary card too, for narrow screens where the head actions are hidden.
    assert!(page.contains(r#"el("a", "rc-btn", "Set ▸")"#), "the Summary card's Set");
    assert!(page.contains(r#"document.title = title + " · melee.rs""#), "the tab names the site");
}
