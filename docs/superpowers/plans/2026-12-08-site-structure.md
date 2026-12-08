# melee.rs site structure Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn melee.rs into one product with five sections (Ladder, Events, Players, Cards, Watch), one profile per player, proven tag claims, private aliases, curated clips and no raw-JSON dead ends, shipped in five phases. Each phase can be deployed on its own.

**Architecture:** The site is the axum server in `crates/server`. Each page is assembled once from `assets/shell.html` plus its own fragments (`src/routes/view.rs`, `SOURCES`). Phase 1 adds a response layer that swaps any 404 for an HTML "not found" page when a browser asks for a page path. It also adds a redirect table for guessed URLs and changes the shell's menus. Later phases move pages, add tables (migrations 0030+) and extend the clip worker's queue.

**Tech Stack:** Rust (axum 0.8, sqlx/SQLite, tokio), plain JS/HTML/CSS assets inlined into pages, Node for the `*.mjs` script tests.

**Spec:** `docs/superpowers/specs/2026-12-08-site-structure-design.md` (commit a8411d6, approved Dec 8, including "After the builder check"). Audit: `E:\Projects\Melee Workspace\scratch\siteaudit\SITEMAP.md`.

## Execution notes

- **Branch:** work on a new branch `site-structure` off `site-models` (the deployed staging branch), in the `site-models` worktree or a new worktree off it.
- **Tests:** run on WSL Debian, without sccache:
  `CARGO_TARGET_DIR=$HOME/tgt-sitestruct cargo test -j 6 -p autobracket-server`
  A single test: append `--test <file> <name>`. Node must be on PATH for the `*_js` tests.
- **Line endings:** keep LF, except in files that are CRLF on the base. Check with `git ls-files --eol <path>`. Files this plan touches that are CRLF: `crates/server/src/lib.rs`, `src/testkit.rs`, `src/routes/players.rs`, `tests/ladder.rs`, `tests/site_models.rs`, `src/ladder/queue.rs`, `Cargo.toml`. Edit them in place without converting.
- **No `git stash`.** To set work aside, use a scratch commit or a diff file.
- **Copy:** player-facing strings need the owner's OK. Only the section names **Cards**, **Events** and **Watch** are approved, plus everything already on `LABELS` in `crates/server/tests/common/copy_rule.rs`. Every other new player-facing string is a placeholder, and placeholders are listed in **one file**: the `PENDING` list in `crates/server/tests/common/copy_rule.rs` (Task 1.1 creates it). The owner's review list is that constant.
- **Old URLs keep working:** a moved page's old address answers **301** to its new one. A *guessed* address (one that never existed) whose target will move in a later phase answers **302** until its final phase, because browsers cache 301s for good (see Task 1.3).
- **API paths keep JSON:** `/v1/`, `/ladder/api/`, `/cards/api/`, `/account/api/`, `/admin/api/` never get the HTML page.
- **Deploy:** after each phase, deploy to staging (bracket.gsd.sh) only when the owner says go. Production is the owner's call.
- **Commits:** end every commit message with
  ```
  Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
  Claude-Session: https://claude.ai/code/session_01DxRt2Q1QyvKqrUYpX4Sk23
  ```

## Global Constraints

- The section names are **Ladder, Events, Players, Cards, Watch**. Cards, Events and Watch are owner-approved.
- Account menu, final order: My profile · My cards · Packs · Settings · Moonwalk · Admin (admins only) · Sign out.
- Footer, final: the sections, History, Privacy and Terms. Privacy and Terms links stay out until the owner approves their text.
- No visual redesign: the Broadcast look stays. Only structure, navigation and the new features change.
- Recap share links (`/r/...`) and overlay URLs stay as they are.
- An alias owner is never exposed publicly. That covers API responses, page source, card data, clip pages, search, sitemaps, the live view, the stream desk, recaps, moment cards, clips (including what the render shows), overlays and downloadable replays (served with the code and name scrubbed).
- The Discord-membership rule for the ladder stays.
- New migrations start at `0030`. No existing data is rewritten until a claim or reveal is approved.
- Clips render on the GPU only (NVENC), never the CPU, and the worker skips while the owner plays.
- The server and hosted services are AGPL-3.0+.

## Review Focus

1. **A browser asking for an API path.** `/v1/events/9` opened in a tab, or `/ladder/api/players/999` with `Accept: text/html`, must still get JSON. Test: Task 1.1, `api_paths_keep_json_for_browsers`.
2. **Non-GET and non-HTML 404s.** A `POST` to an unknown path, or a `GET` from `curl` with no `Accept`, still gets `{"error":"no such route"}`, so the client and the game see no change. Test: Task 1.1, `non_browser_404_stays_json`.
3. **Redirect loops across phases.** `/events` answers 302 to `/schedule` in phase 1, and in phase 4 `/schedule` answers 301 to `/events`. A cached 301 would loop. Test: Task 1.3, `phase_one_guesses_are_temporary` (only `/settings` is 301).
4. **"My profile" for an account with no ladder link.** It must not land on a 404. `/me` falls back to the bracket profile, then to `/account/`. Test: Task 1.3, `me_redirects_by_what_the_account_has`.
5. **A pending ladder set opened from the queue.** The new 404 check on `/ladder/sets/{id}` must use exactly the API's predicate, so any set the queue links to is a 200. Test: Task 1.2, `ladder_set_page_matches_its_api`.

---

## Phase 1: Quick fixes

When this phase is done, people never see raw JSON on a page, missing things get a real 404 page, guessed URLs redirect, the menus use the approved names, the live view, the recap and Moonwalk link onward, and signed-out `/packs` shows a sign-in button. Privacy and Terms text is drafted for the owner; their routes and links wait for his OK (Task 1.8).

### File map (phase 1)

- Create `crates/server/src/routes/not_found.rs`: the HTML-404 layer and its path rules.
- Create `crates/server/src/routes/guesses.rs`: the redirect table and `/me`/`/profile`.
- Create `crates/server/assets/pages/not-found.html` and `not-found.js`: the page body.
- Create `crates/server/tests/site_structure.rs`: this plan's integration tests. Each phase adds to it.
- Create `crates/server/tests/packs_signed_out.mjs` and `.rs`: the packs sign-in check under Node.
- Modify `crates/server/src/routes/mod.rs`, `src/routes/view.rs`, `src/lib.rs` (CRLF), `src/ladder/routes.rs`, `assets/shell.html`, `assets/site.js`, `assets/pages/live.html`/`live.js`, `recap.html`/`recap.js`, `moonwalk.html`, `packs.js`.
- Modify `tests/common/copy_rule.rs` (`PENDING`), `tests/view.rs` (nav labels, page count, menu), `docs/api.md` §8.7, `docs/ladder.md` (the `/ladder/api/me` row).

### Task 1.1: HTML "not found" page for browsers, JSON for everyone else

**Files:**
- Create: `crates/server/src/routes/not_found.rs`, `crates/server/assets/pages/not-found.html`, `crates/server/assets/pages/not-found.js`, `crates/server/tests/site_structure.rs`
- Modify: `crates/server/src/routes/mod.rs` (`mod not_found;`), `crates/server/src/routes/view.rs` (a `SOURCES` entry), `crates/server/src/lib.rs` (the layer, CRLF), `crates/server/tests/common/copy_rule.rs` (`PENDING`), `crates/server/tests/view.rs` (page count 21 → 22)

**Interfaces:**
- Produces: `pub(crate) async fn html_not_found(req: axum::extract::Request, next: axum::middleware::Next) -> Response` and `pub(crate) fn wants_page(method: &Method, path: &str, accept: Option<&HeaderValue>) -> bool` in `routes::not_found`. Also `pub(crate) fn not_found_page() -> Response` (404, the `not-found` page, `Cache-Control: no-store`, marked `HtmlErrorPage`), re-exported from `routes` as `routes::html_not_found`. Also `pub const PENDING: &[(&str, &str)]` (string, where it appears) in `copy_rule.rs`, which `sentence_like` accepts like `LABELS`.
- Consumes: `view::page`, `routes::HtmlErrorPage`, `routes::json_errors`.

- [ ] **Step 1: Write the failing tests** in `tests/site_structure.rs`. Use a `reqwest::Client` built with `.redirect(reqwest::redirect::Policy::none())` and helpers `browser(app, path)` (sends `Accept: text/html,application/xhtml+xml,*/*;q=0.8`) and `plain(app, path)` (no `Accept`).

```rust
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
```

Also add a unit test `wants_page_rules` in `not_found.rs`. It should check that `GET`/`HEAD` with `text/html` on `/x`, `/events/9` and `/ladder/sets/9/recap` is true, and that it is false for each API prefix, for `/assets/`, `/models/`, `/art/`, `/pack/`, `/hooks/` and `/overlay/`, for `POST`, and for `Accept: application/json` or a missing `Accept`.

- [ ] **Step 2: Run them, expect FAIL.** Run `CARGO_TARGET_DIR=$HOME/tgt-sitestruct cargo test -j 6 -p autobracket-server --test site_structure`. Expected: `unknown_page_path_gets_the_html_404` fails on `content-type` (`application/json`).

- [ ] **Step 3: Implement.**
  - `wants_page` is true when all three hold: the method is GET or HEAD; `Accept` contains `text/html`; and the path starts with none of `/v1/`, `/ladder/api/`, `/cards/api/`, `/account/api/`, `/admin/api/`, `/assets/`, `/models/`, `/art/`, `/pack/`, `/hooks/`, `/overlay/`, `/oauth2/`.
  - `html_not_found` reads those three before calling `next.run`. It replaces the response with `not_found_page()` only when the status is 404, the response is not already `HtmlErrorPage`, and `wants_page` is true. Every other response (including 400, 401 and 429) passes through.
  - In `lib.rs`, add `.layer(axum::middleware::from_fn(routes::html_not_found))` directly before the outermost `.layer(axum::middleware::map_response(routes::json_errors))`. That puts it inside `json_errors`, so the marked page passes through it.
  - Add the page to `SOURCES` as `("not-found", "Not found", include_str!(not-found.html), include_str!(not-found.js))`. The body uses the shared title row: `<main id="main" class="ld"><div class="ld-head">…<span class="ld-num ld-big">Not found</span>…</div><div class="ld-stage">…<a class="btn" href="/">Home ▸</a>…</div></main>` with the `status` notice paragraph the other pages have. The script is `(function () {})();`.
  - Add to `PENDING`: `("Not found", "the 404 page: tab, heading")` and `("Home ▸", "the 404 page: the way back")`.
  - In `tests/view.rs`, `every_page_assembles_and_uses_new_tokens`: change `21` to `22`.

- [ ] **Step 4: Run the whole crate's tests, expect PASS.** Run the full command from Execution notes. Expected: all pass. The existing `player_page_matches_tag_in_any_case_and_rejects_unknown` still sees JSON because it sends no `Accept`.

- [ ] **Step 5: Add a §8.7 note to `docs/api.md`.** Below the table, one paragraph: page paths answer a 404 with the HTML page when the request is GET/HEAD and accepts `text/html`; the API prefixes always answer JSON.

- [ ] **Step 6: Commit.** Message: `site: one HTML not-found page for browsers; API paths keep JSON`.

### Task 1.2: Missing ladder players and sets are real 404s

**Files:**
- Modify: `crates/server/src/ladder/routes.rs` (the `/ladder/players/{id}` and `/ladder/sets/{id}` page routes, now `page_if` closures)
- Test: `crates/server/tests/site_structure.rs`

**Interfaces:**
- Consumes: Task 1.1's layer, which turns these 404s into the HTML page for browsers.
- Produces: `async fn player_page(State<AppState>, Path<i64>) -> Result<Response, ApiError>` and `async fn set_page(State<AppState>, Path<i64>) -> Result<Response, ApiError>` in `ladder/routes.rs`.

- [ ] **Step 1: Write the failing tests.** Use a local `base_ladder()` (copy it from `tests/ladder.rs:49`: `members_only: false`). Seed a ladder player and a set the way `tests/ladder.rs` does: use its `paired(&app)` pattern, or insert `ladder_links`/`ladder_sets` rows directly.

```rust
#[tokio::test]
async fn ladder_player_page_404s_for_unknown() {
    // /ladder/players/999 → 404 (HTML for a browser); a linked account's page → 200.
}

#[tokio::test]
async fn ladder_set_page_matches_its_api() {
    // For ids {done set, live set, pending set, 999}: page status == 404 exactly when
    // GET /ladder/api/sets/{id} is 404, and 200 otherwise.
}
```

- [ ] **Step 2: Run them, expect FAIL** (the page answers 200 for 999).
- [ ] **Step 3: Implement.** `player_page` checks `SELECT 1 FROM ladder_links WHERE account_id = ?`, the same check the API's `player` makes. `set_page` checks `SELECT 1 FROM ladder_sets WHERE id = ? AND state <> 'pending'`, the same predicate as the API's `set`. Each returns `ApiError::new(NOT_FOUND, "no such ladder player" | "no such set")`, then does `cfg(&state)?` and `art::with_art(page(..))` as `page_if` does. A page and its API must never disagree: if the API's predicate changes, change both.
- [ ] **Step 4: Run the crate's tests, expect PASS.**
- [ ] **Step 5: Commit.** Message: `ladder: unknown player and set pages are 404s`.

### Task 1.3: Guessed URLs redirect; `/me` and `/profile`

**Files:**
- Create: `crates/server/src/routes/guesses.rs`
- Modify: `crates/server/src/routes/mod.rs` (`mod guesses;` and `.merge(guesses::router())`), `docs/api.md` §8.7 (one row per route)
- Test: `crates/server/tests/site_structure.rs`

**Interfaces:**
- Produces: `pub fn router() -> Router<AppState>`, `const GUESSES: &[(&str, &str, StatusCode)]` (from, to, 301 or 302), and `async fn me(State<AppState>, Result<WebUser, ApiError>) -> Response` serving both `/me` and `/profile`. Later phases edit `GUESSES` rather than adding routes elsewhere.

**The table for phase 1** (the third column is the status):

| from | to | status |
|---|---|---|
| `/events` | `/schedule` | 302 (phase 4 makes `/events` the page) |
| `/brackets`, `/bracket`, `/results` | `/schedule` | 302 (phase 4: `/events`) |
| `/live` | `/stream` | 302 (phase 5 decides Watch's address) |
| `/cards`, `/binder`, `/collection` | `/players` | 302 (phase 2: `/cards`) |
| `/account/packs` | `/packs` | 302 (phase 2: `/cards/packs`) |
| `/settings` | `/account/` | **301** (final) |
| `/login`, `/signin` | `/oauth2/sign_in` | 302 (sign-in is an action) |

A query string carries over (`/login?rd=%2Fladder` → `/oauth2/sign_in?rd=%2Fladder`).

**`/me` and `/profile`** always answer 302, `Cache-Control: no-store`:
- Signed out: `/oauth2/sign_in?rd=%2Fme`.
- Signed in with a `ladder_links` row: `/ladder/players/{account_id}`.
- Otherwise, with a `players` row where `account_id` is theirs: `/players/{tag}` (percent-encoded).
- Otherwise: `/account/`.
- Without `[identity]` configured: the not-found response.

- [ ] **Step 1: Write the failing tests.**

```rust
#[tokio::test]
async fn guesses_redirect() {
    let app = TestApp::spawn(|_| {}).await;
    for (from, to, status) in [
        ("/events", "/schedule", 302), ("/brackets", "/schedule", 302), ("/bracket", "/schedule", 302),
        ("/results", "/schedule", 302), ("/live", "/stream", 302), ("/cards", "/players", 302),
        ("/binder", "/players", 302), ("/collection", "/players", 302), ("/account/packs", "/packs", 302),
        ("/settings", "/account/", 301), ("/login", "/oauth2/sign_in", 302), ("/signin", "/oauth2/sign_in", 302),
        ("/login?rd=%2Fladder", "/oauth2/sign_in?rd=%2Fladder", 302),
    ] {
        let res = plain(&app, from).await;
        assert_eq!(res.status().as_u16(), status, "{from}");
        assert_eq!(res.headers()["location"], to, "{from}");
    }
}

#[tokio::test]
async fn phase_one_guesses_are_temporary() {
    // Every GUESSES row but /settings is 302 (a cached 301 would fight a later phase's move).
}

#[tokio::test]
async fn me_redirects_by_what_the_account_has() {
    // spawn_identity + base_ladder: signed out → /oauth2/sign_in?rd=%2Fme;
    // account with ladder_links → /ladder/players/{id}; account owning players row "Maple" →
    // /players/Maple; neither → /account/. Same answers for /profile. All 302, no-store.
}
```

- [ ] **Step 2: Run them, expect FAIL** (404s).
- [ ] **Step 3: Implement `guesses.rs`.** Read `RawQuery` to carry the query over. Build `Location` with `HeaderValue::from_str`.
- [ ] **Step 4: Run the crate's tests, expect PASS.** `documented_routes_exist` must also pass with the new §8.7 rows (`| GET | \`/me\` | anyone | – | 302 | – |` and so on, one row per path).
- [ ] **Step 5: Commit.** Message: `site: guessed addresses redirect; /me finds your profile`.

### Task 1.4: Menus use the section names; Admin in the account menu

**Files:**
- Modify: `crates/server/assets/shell.html`, `crates/server/assets/site.js` (`showAccount`), `crates/server/src/ladder/routes.rs` (`me`: one more field), `crates/server/tests/view.rs` (the nav-labels and `shell_bar_end_has_the_account_menu_and_live_pill` assertions), `docs/ladder.md` (the `/ladder/api/me` row), `tests/common/copy_rule.rs` (`PENDING`)
- Test: `crates/server/tests/site_structure.rs`

**Interfaces:**
- Produces: `GET /ladder/api/me` gains `"admin": bool`. It is true when `[identity]` is set and `identity::is_admin(&user.groups, cfg)`. It is absent for a signed-out visitor, whose body stays `{"account_id": null}`.
- Consumes: `/me` (Task 1.3) as the static "My profile" link.

**Phase-1 menus** (Cards joins in phase 2; My cards waits for the binder's Mine address there):
- Top nav: `Ladder` `/ladder` · `Events` `/schedule` (`data-also="/history /events"`) · `Players` `/players` · `Watch` `/stream` (`data-also="/live"`). Moonwalk leaves the top nav, as the owner decided.
- Account menu: `My profile` `/me` · `Packs` `/packs` · `Settings` `/account/` · `Moonwalk` `/moonwalk` · `Admin` `/admin/` (`id="acct-admin"`, `hidden`) · `Sign out`.
- Footer: `Ladder` · `Events` `/schedule` · `History` · `Players` · `Watch` `/stream`. No Privacy or Terms yet (Task 1.8).

- [ ] **Step 1: Update the shell tests first.**
  - In `tests/view.rs:719`, the expected labels become `["Ladder", "Events", "Players", "Watch"]`.
  - In `shell_bar_end_has_the_account_menu_and_live_pill`, the menu items become `[("My profile", "/me"), ("Packs", "/packs"), ("Settings", "/account/"), ("Moonwalk", "/moonwalk"), ("Admin", "/admin/"), ("Sign out", "/oauth2/sign_out")]`, and `"/ladder/players/" + encodeURIComponent(me.account_id)` leaves the needle list.
  - In `site_structure.rs`, add `footer_links_the_sections` (footer labels `["Ladder", "Events", "History", "Players", "Watch"]`). Add `me_says_admin` too: an admin's `/ladder/api/me` has `admin: true`, a player's has `false`, a signed-out visitor's has no `admin` key.
- [ ] **Step 2: Run them, expect FAIL.**
- [ ] **Step 3: Implement.**
  - Edit `shell.html` for the menus above.
  - In `site.js` `showAccount`: drop the line that rewrites `acct-profile`'s href, and set `$("acct-admin").hidden = me.admin !== true`. The roving-focus menu code must skip hidden items; check `accountMenu()`'s item query and filter out `[hidden]` ancestors if needed.
  - Add `"admin"` to `me`.
  - Add `("Admin", "account menu")` to `PENDING`. `Events` and `Watch` are approved, and `Moonwalk` is on `LABELS`.
- [ ] **Step 4: Run the crate's tests, expect PASS.**
- [ ] **Step 5: Commit.** Message: `site: menus say Events and Watch; Moonwalk and Admin in the account menu`.

### Task 1.5: The live view and Moonwalk link onward

**Files:**
- Modify: `crates/server/assets/pages/live.html`, `crates/server/assets/pages/live.js`, `crates/server/assets/pages/moonwalk.html`, `tests/common/copy_rule.rs` (`PENDING`)
- Test: `crates/server/tests/site_structure.rs`

**Interfaces:**
- Consumes: nothing new. The live page already has `eventId` and `setId` from its path.

- [ ] **Step 1: Write the failing test** `live_and_moonwalk_link_onward`.
  - `GET /live/3/1`: the body contains `id="lv-event"` and `id="lv-watch" href="/stream"`, and the script contains `$("lv-event").href = "/events/" + eventId`.
  - `GET /moonwalk`: the `mw-bar` contains an `<a` to `/` or a section.
  - Both pages: `copy_rule::prose_in(&body)` is empty.
- [ ] **Step 2: Run it, expect FAIL.**
- [ ] **Step 3: Implement.**
  - Live: in `ld-head`, add a links row: `<a class="btn" id="lv-event" href="/schedule">Event ▸</a>` (the script sets `/events/{eventId}`) and `<a class="btn" id="lv-watch" href="/stream">Watch ▸</a>`.
  - Moonwalk: add one link in `mw-bar`, `<a class="btn" href="/">melee.rs ▸</a>`. It must keep `moonwalk_page_sends_nothing` passing: no `href="http`, no `src=`.
  - Add `("Event ▸", "live view")`, `("Watch ▸", "live view")` and `("melee.rs ▸", "Moonwalk bar")` to `PENDING`.
- [ ] **Step 4: Run the crate's tests, expect PASS.**
- [ ] **Step 5: Commit.** Message: `live view and Moonwalk: a way back into the site`.

### Task 1.6: The recap links to its set and players; its tab says melee.rs

**Files:**
- Modify: `crates/server/src/ladder/routes.rs` (`recap_body`: one more field), `crates/server/assets/pages/recap.html`, `crates/server/assets/pages/recap.js`, `docs/ladder.md` (the recap JSON fields, if listed), `tests/common/copy_rule.rs` (`PENDING`)
- Test: `crates/server/tests/site_structure.rs`

**Interfaces:**
- Produces: the recap JSON (`/ladder/api/recaps/{share}`, `/ladder/api/sets/{id}/recap`) gains `"set_id": i64 | null`, from the `info` the body already loads (`i.set_id`).

- [ ] **Step 1: Write the failing tests.**
  - `recap_json_names_its_set`: build a recap the way `tests/recaps.rs` does and assert `body["set_id"] == set`.
  - `recap_page_links_back`: the page body contains `id="rc-set"`, and the script contains `"/ladder/sets/" + encodeURIComponent(R.set_id)`, `"/ladder/players/" + encodeURIComponent(` and `document.title = title + " · melee.rs"`.
- [ ] **Step 2: Run them, expect FAIL.**
- [ ] **Step 3: Implement.**
  - Add `"set_id": info.as_ref().map(|i| i.set_id)` to `recap_body`'s JSON.
  - In `recap.html` `rc-head-actions`, add `<a class="btn" id="rc-set" href="/ladder" hidden>Set ▸</a>`. The script sets its href and unhides it when `R.set_id` is a number.
  - In the title row, the two names become links to `/ladder/players/{id}`, using `R.viewer` and the result's `opponent`.
  - `document.title = title + " · melee.rs"`.
  - `Set ▸` is new on this page: add `("Set ▸", "recap")` to `PENDING`.
- [ ] **Step 4: Run the crate's tests, expect PASS.**
- [ ] **Step 5: Commit.** Message: `recap: links to its set and players; the tab names melee.rs`.

### Task 1.7: Signed-out `/packs` shows a sign-in button

**Root cause (found while planning):** in `packs.js` `signedOut`, the code calls `el("li", null, a)`. `el`'s third argument is *text*, so `String(a)` (the anchor's absolute href) becomes the `<li>`'s text and the anchor is never inserted. That matches the audit's screenshot, which shows `https://bracket.gsd.sh/oauth2/sign_in?rd=%2Fpacks` as plain text.

**Files:**
- Modify: `crates/server/assets/pages/packs.js`
- Create: `crates/server/tests/packs_signed_out.mjs`, `crates/server/tests/packs_signed_out.rs` (same runner shape as `tests/packs_js.rs`, including the `CI`/no-Node rule)

**Interfaces:**
- Consumes: `AB.el(tag, cls, text)` from `site.js` (text only, never a node).

- [ ] **Step 1: Write the failing Node test.**
  - Cut `function signedOut(e) {…}` out of `packs.js` the way `packs_js.mjs` cuts `packMessage` out of `site.js`.
  - Run it with stubs: `el` (a tiny fake element with `className`, `textContent`, `children`, `append`, `replaceChildren`), `$`, `setNotice`, `errorLabel`, and `location = {pathname: "/packs", search: ""}`.
  - Call it with `{status: 401}` and assert: `pk-list` has one `li`; that `li`'s only child is an `a` with `textContent === "Sign in ▸"` and `href === "/oauth2/sign_in?rd=%2Fpacks"`; and the `li` has no text of its own. Print `packs signed-out ok`.
- [ ] **Step 2: Run `--test packs_signed_out`, expect FAIL** (the `li`'s text is the href).
- [ ] **Step 3: Fix** with `const li = el("li"); li.append(a); $("pk-list").replaceChildren(li);`.
- [ ] **Step 4: Search for the same mistake elsewhere.** Run `grep -nE 'el\("[a-z0-9]+", [^,()]+, [a-z][A-Za-z]*\)' crates/server/assets/site.js crates/server/assets/pages/*.js` and check each hit whose third argument is a DOM node, not a string. Fix any and list them in the commit message.
- [ ] **Step 5: Run the crate's tests, expect PASS.**
- [ ] **Step 6: Commit.** Message: `packs: the signed-out sign-in is a button, not its URL as text`.

### Task 1.8: Privacy and Terms drafts for the owner (routes and links gated)

**Files:**
- Create: `docs/site-copy/privacy-terms-draft.md` (the drafts, for the owner to read)
- Modify (gated, Step 3 only): `crates/server/src/routes/site.rs` (route `/privacy`, `/terms`), `assets/pages/privacy.html`, `assets/pages/terms.html`, `assets/shell.html` (footer links), `tests/view.rs` (`new_pages_serve_with_csp` and the `["account", "privacy", "terms"]` skip), `docs/api.md` §8.7

- [ ] **Step 1: Draft both texts** in `docs/site-copy/privacy-terms-draft.md`. Keep them short and factual, from the code. Privacy covers what is stored: the Discord id and profile fields (`discord_profiles`), connect codes, replays and their retention, recap visibility, removal through Zitadel `user.removed`, and the AGPL source offer. Terms covers the ladder's Discord-membership rule, organisers' decisions, and that content is user replays. Mark the file **DRAFT: needs the owner's OK**.
- [ ] **Step 2: Commit the draft only.** Message: `docs: privacy and terms drafts for the owner`. Report the file to the coordinator; the owner reviews it.
- [ ] **Step 3 (only after the owner approves the text): route and link.**
  - Put the approved text into the two page bodies. Add their strings to `LABELS` with `// owner OK <date>`.
  - Route `GET /privacy` and `GET /terms` in `site.rs` with `view::page`.
  - Append `Privacy` and `Terms` to the footer.
  - Update the view tests: the two pages now need `ld-head`, and footer labels end `…, "Watch", "Privacy", "Terms"`. Add the routes to §8.7.
  - Run the crate's tests, expect PASS, and commit with the message `site: privacy and terms pages, linked from the footer`.
  - Until approval, `/privacy` and `/terms` get Task 1.1's HTML 404. That is the intended phase-1 state.

### Task 1.9: Phase 1 wrap-up

- [ ] **Step 1: Run the full crate tests.** Expected: all pass.
- [ ] **Step 2: Check line endings** with `git diff --stat site-models...site-structure` and `git ls-files --eol` on every touched file. LF files stay LF, and the CRLF files listed in Execution notes stay CRLF.
- [ ] **Step 3: Write the owner's copy list.** Print `PENDING` from `copy_rule.rs` into the hand-back report (string → where it appears).
- [ ] **Step 4: VPS note for the deploy.** On staging, nginx sends signed-out `/account/*` to sign-in with `rd=/account/`, which drops the rest of the path. To fix it for signed-out visitors, the `/account/packs` redirect needs either an nginx `location = /account/packs` that bypasses the gate, or the gate's `rd` set to `$request_uri`. The vhost lives in the Mailu front overrides on the VPS, outside this repo; change it only with the deploy, after the owner's go.
- [ ] **Step 5: Wait for the owner's go**, then deploy `site-structure` to staging.

---

## Phase 2: Cards (task-level; detail it when phase 1 is merged)

**Outcome:** `/cards` is the binder (Season and Mine), `/cards/packs` holds the packs, and card pages stay at `/cards/view/...`. "Players" stops being the binder: `/players` becomes a plain directory of everyone. Cards joins the top nav, and My cards joins the account menu.

- **2.1 Binder moves to `/cards`.** Rename the `players` page sources to `binder.html`/`binder.js` (`SOURCES` name `"binder"`, title `"Cards"`). Route `GET /cards` → binder. Mine is `/cards?view=mine` (the binder reads `view`; the default stays as today). Route check: `/cards` and `/cards/packs` do not collide with `/cards/{account}/{file}` (images) or `/cards/view/...`. Add a test that `/cards/packs` is not answered by `cards::face`. Tests: `GET /cards` 200 with `data-page="binder"`. Move the binder assertions from `tests/view.rs::players_pages_fetch_their_data` and `tests/cards.rs:534`.
- **2.2 Packs move to `/cards/packs` and `/cards/packs/open/{id}`.** `/packs` and `/packs/open/{id}` answer 301, keeping the query (`?embed=1`). Update `site.js`'s pack overlay URL, `packs.js` links, the binder link (`Binder ▸` → `/cards`) and `packs_csp`'s routes. Tests: the 301s keep the query, and the overlay iframe URL in `site.js` is the new one.
- **2.3 `/players` becomes the directory.** A new `players` page lists bracket tags (`GET /v1/players`) and ladder accounts (`GET /ladder/api/leaderboard`), merged by `players.account_id`. Each entry links to its current profile: `/ladder/players/{id}` when there is a ladder link, else `/players/{tag}`. Search is client-side over that list, which is fine at alpha size; phase 3 swaps the links to the one profile. Tests: both kinds of player appear, and each link resolves to 200.
- **2.4 Menus and guesses.** Top nav: Ladder · Events · Players · **Cards** `/cards` · Watch. Account menu: My profile · **My cards** `/cards?view=mine` · Packs `/cards/packs` · Settings · Moonwalk · Admin · Sign out. In `GUESSES`: `/binder` and `/collection` → `/cards` become 301 (final), `/account/packs` → `/cards/packs` becomes 301, and `/cards` leaves the table. Tests: nav labels, menu items, guesses.
- **2.5 Links into the binder.** Search for `href="/players"` and `"/players"` in `assets/` and point binder links to `/cards`: `card.js` source links, `moonwalk*`, `packs.html`, and the account page's "My profile" fallback (`/players` → `/me`). Test: no asset links `/players` meaning the binder (an allow-list test of every `"/players"` literal).
- **Deploy gate:** the owner's go.

## Phase 3: One profile, tag claims, several tags, private aliases (task-level)

**Profile URL decision (left to the builder):** the canonical address is `/players/{tag}`, where the tag is the account's **main tag**. `/ladder/players/{id}` answers 301 to its main tag. A claimed second tag's `/players/{tag}` answers 301 to the main tag. A tag with no account keeps a simple profile at `/players/{tag}` (events and head to head). `/me` now always resolves to `/players/{main}`.

**Schema (migration `0030_identity_tags.sql`, `0031_review_items.sql`):**
- `accounts.main_player_key TEXT NULL`: the main tag.
- Replace the unique index `players_account` (one `players` row per account) with a plain index. Several tags per account need several rows. **Every query that assumes one row per account must change at the same time**, including `name_sql!` in `ladder/mod.rs`, which is a scalar subquery over `players WHERE account_id = a.id`; make it use `main_player_key`.
- `players.private_account_id INTEGER NULL`: an **alias** row's private link. It is never selected by a public query. Aliases never set `account_id`.
- `tag_claims (id, account_id, player_key, note, proof TEXT CHECK (proof IN ('auto','review')), state CHECK ('pending','approved','rejected'), created_at, decided_at, decided_by)`.
- `event_aliases (event_id, account_id, player_key, revealed_at NULL, PRIMARY KEY (event_id, account_id))`.
- `review_items (id, kind CHECK ('tag_claim','code_mismatch','clip_flag','highlight'), ref_id, state CHECK ('open','resolved'), note, created_at, resolved_at, resolved_by)`. The existing `queue` table is set-shaped (`event_id`, `set_id` NOT NULL), so it stays for disputes.

**Tasks:**
- **3.1 First sign-in step.** After the first Discord sign-in, `/account/` asks for a tag and a connect code. The tag is public; Discord names never appear on the site. The typed code is stored in `accounts.connect_code` and is **not proof**. Remove the Discord-name fallback from `name_sql!` and `display_name`: an account with no tag shows `player {id}` until it picks one. Tests: no page or API shows `discord_profiles.global_name` or `username`.
- **3.2 Proof and auto-claim.** `fn claim_proof(conn, account: i64, player_key: &str) -> Result<Proof, sqlx::Error>`, where `enum Proof { Auto, Review(&'static str) }`. The verified codes are `ladder_links.code` with `verified_at`/`slippi_uid` set, plus codes proven by the in-game link-code / client-key flow (`players.slippi_code` registered through a signed client request). The result is `Auto` when the tag has ≥1 coded replay and every coded replay's code is verified for this account; otherwise it is `Review`. Tests: matching codes → auto-approved; any foreign code → review; no coded replay → review; a self-typed code alone → review; a tag already in `players.account_id` → counts as claimed.
- **3.3 Code-mismatch catch.** When a ladder broadcast's `slippi_uid`, the in-game link or an uploaded replay shows the player using a different code than the one they typed, ask them to confirm on `/account/`. If it stays unresolved, it becomes a `code_mismatch` review item.
- **3.4 Claim flow and the organiser queue.** `POST /account/api/claims {tag, note}`. Admin → Review lists `review_items` (`tag_claim`, `code_mismatch`). On approval, set `players.account_id` and add the "also played as" listing. Existing results are not rewritten until approval. Tests: nobody can claim a tag another account holds; a rejected claim changes nothing.
- **3.5 The one profile page.** It merges `player` and `ladder-player` into `profile` with tabs Ladder (rank, sets, recaps) · Events (placings, head to head) · Cards (their collection) · Clips (phase 5, hidden until then), plus Moonwalk on the player's own profile. Nav: Players is current on profiles. Tests: 301s from `/ladder/players/{id}` and from second tags; a bracket-only tag gets the simple profile; a missing tag gets the HTML 404.
- **3.6 Private aliases.** `POST /v1/events/{id}/signup {alias}` from the website creates a `players` row with `private_account_id` and an `event_aliases` row. The game plays that event's sets under the alias with no extra step. The ladder always uses the main identity. Leak tests (a must): for an aliased set, the account's connect code, Slippi display name, main tag and account id appear in **none** of `/v1/events/{id}`, `/v1/live*`, `/v1/stream*`, the stream page, the recap JSON, moment cards, the overlays, clip pages, search, the replay downloads (scrubbed copies) or the HTML of every page that shows the set. The owner and organisers see the link. Reveal: `POST /account/api/aliases/{event}/reveal` joins the alias like a claimed tag.
- **3.7 Replay scrubbing** for aliased sets: served `.slp` files have the connect code and display name blanked in Game Start. Test it with the replay crate's parser.
- **Deploy gate:** the owner's go.

## Phase 4: Events (task-level)

- **4.1 `/events` page.** One list: upcoming (today's Schedule: Next, Live now, calendar) and past (today's History table and Titles). Merge `schedule.*` and `history.*` into `events.*`. `/schedule` and `/history` answer 301 to `/events` and `/events#past`. The shell title on `/events/{id}` changes from "Bracket" to the event name (the tab already does this at run time).
- **4.2 Guesses become final.** `/events` leaves `GUESSES`. `/brackets`, `/bracket` and `/results` → `/events` become 301. Nav: Events → `/events`. Tests: no redirect loop (follow redirects from every old and guessed path, max 2 hops, end at 200).
- **4.3 Home and other links** to `/schedule` and `/history` point to `/events`. Keep "Schedule ▸" and "Results ▸" as labels or swap them for placeholders.
- **Deploy gate:** the owner's go.

## Phase 5: Watch and Clips (task-level)

- **5.1 Watch section.** `/watch` holds the stream desk and every live set; `/stream` answers 301 to `/watch`. `/live/{e}/{s}` stays as the set view, reached from Watch. The `/live` guess → `/watch` becomes 301. Home, the event pages and the ladder keep a small "Live now" strip linking to Watch.
- **5.2 Highlight jobs.** `card_clips` is keyed by `moment_id` (one job per moment card), so highlight reels need a new job table. Use `clip_jobs (id, kind CHECK ('moment','highlight','reel'), event_id NULL, set_id NULL, game_id, from_frame, to_frame, state, …)` or a `highlights` table beside `card_clips`. The worker protocol in `clips.rs` gains a `kind` field; it is the same worker with the same key, and still GPU/NVENC only and skipped while the owner plays. Highlight scoring reuses the moment selection, top N per event, after each event.
- **5.3 Admin → Highlights.** Picked moments queue as `review_items` of kind `highlight`. Approve, reject, re-trim (new frames re-queue the job) and pin the event's reel. Nothing auto-picked is public before approval. Test: an unapproved clip is 404 everywhere public.
- **5.4 Watch → Clips.** Filter by event, player, character and stage. Each clip links to its set, its players and its moment card. Aliased players stay hidden: the leak tests from 3.6 are extended to clips, including the rendered name plates.
- **5.5 Profile Clips tab.** A player can hide their own clips (from their own profile only; they stay on the opponent's profile and in the reel) and flag a bad pick (a `clip_flag` review item; the clip is not hidden).
- **Deploy gate:** the owner's go.
