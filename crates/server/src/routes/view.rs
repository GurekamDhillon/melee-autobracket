//! The public pages: each assembled once from the shell, the shared stylesheet and script and
//! its own fragments, and served as one self-contained document with a hash-pinned CSP.
//!
//! Adding a page is one entry in [`SOURCES`], one handler calling [`page`], and one route.

use std::collections::HashMap;
use std::sync::LazyLock;

use axum::extract::{Path, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use sha2::{Digest, Sha256};

use super::ApiError;
use crate::state::AppState;

/// The document every page is poured into: `{{page}}`, `{{tab}}` (the browser tab's title),
/// `{{title}}`, `{{style}}`, `{{body}}`, `{{script}}`.
const SHELL: &str = include_str!("../../assets/shell.html");
/// Every page's styles.
const SITE_CSS: &str = include_str!("../../assets/site.css");
/// Every page's script (`AB`), ahead of the page's own.
const SITE_JS: &str = include_str!("../../assets/site.js");
/// The stats engine's glue (`Engine`), between the site script and the page's own on the
/// pages of [`ENGINE_PAGES`], so the page's one script hash pins it too.
const ENGINE_JS: &str = include_str!("../../assets/pages/engine.js");
/// Pages that run the stats engine (wasm) in the browser: they get [`ENGINE_JS`] and
/// [`wasm_csp`].
const ENGINE_PAGES: &[&str] = &["moonwalk", "recap"];

/// EventCalendar (vkurko/calendar 5.22.0, MIT; `assets/vendor/event-calendar/`), self-hosted:
/// inlined into the pages of [`CALENDAR_PAGES`] between the site script and the page's own, its
/// stylesheet before the site's, so the page's one script and style hash pin it too.
const CALENDAR_JS: &str = include_str!("../../assets/vendor/event-calendar/event-calendar.min.js");
const CALENDAR_CSS: &str = include_str!("../../assets/vendor/event-calendar/event-calendar.min.css");
/// Pages that carry [`CALENDAR_JS`] and [`CALENDAR_CSS`].
const CALENDAR_PAGES: &[&str] = &["schedule"];
/// What the vendored script is wrapped in, so the copy checks skip a library's own strings.
pub const VENDOR_BEGIN: &str = "/*! vendor: event-calendar */";
pub const VENDOR_END: &str = "/*! end vendor */";

/// The Privacy and Terms pages' text: the owner's own (approved Dec 8, 2026), kept word for word
/// in `assets/legal/` and rendered by [`legal_html`] into their page's `{{legal}}` once, when the
/// pages are assembled.
const LEGAL_SOURCES: &[(&str, &str)] = &[
    ("privacy", include_str!("../../assets/legal/privacy.md")),
    ("terms", include_str!("../../assets/legal/terms.md")),
];

/// The footer's Privacy and Terms links, exactly as the shell has them: dropped from every page
/// by [`without_legal_links`] when `[site] legal_pages` is off.
const LEGAL_LINKS: &str = r#"<a href="/privacy">Privacy</a><a href="/terms">Terms</a>"#;

/// The pages: name, title, body fragment, page script.
const SOURCES: &[(&str, &str, &str, &str)] = &[
    (
        "highlights",
        "Highlights",
        include_str!("../../assets/pages/highlights.html"),
        include_str!("../../assets/pages/highlights.js"),
    ),
    (
        "highlight",
        "Highlight",
        include_str!("../../assets/pages/highlight.html"),
        include_str!("../../assets/pages/highlight.js"),
    ),
    (
        "home",
        "melee.rs",
        include_str!("../../assets/pages/home.html"),
        include_str!("../../assets/pages/home.js"),
    ),
    (
        "event",
        "Bracket",
        include_str!("../../assets/pages/event.html"),
        include_str!("../../assets/pages/event.js"),
    ),
    (
        "stream",
        "Stream",
        include_str!("../../assets/pages/stream.html"),
        include_str!("../../assets/pages/stream.js"),
    ),
    (
        "live",
        "Live",
        include_str!("../../assets/pages/live.html"),
        include_str!("../../assets/pages/live.js"),
    ),
    (
        "schedule",
        "Schedule",
        include_str!("../../assets/pages/schedule.html"),
        include_str!("../../assets/pages/schedule.js"),
    ),
    (
        "history",
        "History",
        include_str!("../../assets/pages/history.html"),
        include_str!("../../assets/pages/history.js"),
    ),
    (
        "download",
        "Download",
        include_str!("../../assets/pages/download.html"),
        include_str!("../../assets/pages/download.js"),
    ),
    (
        "players",
        "Players",
        include_str!("../../assets/pages/players.html"),
        include_str!("../../assets/pages/players.js"),
    ),
    (
        "player",
        "Player",
        include_str!("../../assets/pages/player.html"),
        include_str!("../../assets/pages/player.js"),
    ),
    (
        "account",
        "Account",
        include_str!("../../assets/pages/account.html"),
        include_str!("../../assets/pages/account.js"),
    ),
    (
        "admin",
        "Admin",
        include_str!("../../assets/pages/admin.html"),
        include_str!("../../assets/pages/admin.js"),
    ),
    (
        "privacy",
        "Privacy",
        include_str!("../../assets/pages/privacy.html"),
        include_str!("../../assets/pages/privacy.js"),
    ),
    (
        "terms",
        "Terms",
        include_str!("../../assets/pages/terms.html"),
        include_str!("../../assets/pages/terms.js"),
    ),
    (
        "ladder",
        "Ladder",
        include_str!("../../assets/pages/ladder.html"),
        include_str!("../../assets/pages/ladder.js"),
    ),
    (
        "ladder-queue",
        "Ladder queue",
        include_str!("../../assets/pages/ladder-queue.html"),
        include_str!("../../assets/pages/ladder-queue.js"),
    ),
    (
        "ladder-player",
        "Ladder player",
        include_str!("../../assets/pages/ladder-player.html"),
        include_str!("../../assets/pages/ladder-player.js"),
    ),
    (
        "ladder-set",
        "Ladder set",
        include_str!("../../assets/pages/ladder-set.html"),
        concat!(
            include_str!("../../assets/pages/ladder-procedure.js"),
            "
",
            include_str!("../../assets/pages/ladder-clips.js"),
            "
",
            include_str!("../../assets/pages/ladder-set.js"),
        ),
    ),
    (
        "recap",
        "Recap",
        include_str!("../../assets/pages/recap.html"),
        concat!(
            include_str!("../../assets/pages/recap-panels.js"),
            "
",
            include_str!("../../assets/pages/recap-models.js"),
            "
",
            include_str!("../../assets/pages/recap.js"),
        ),
    ),
    (
        "moonwalk",
        "Moonwalk",
        include_str!("../../assets/pages/moonwalk.html"),
        include_str!("../../assets/pages/moonwalk.js"),
    ),
    (
        "link",
        "Link",
        include_str!("../../assets/pages/link.html"),
        include_str!("../../assets/pages/link.js"),
    ),    (
        "packs",
        "Packs",
        include_str!("../../assets/pages/packs.html"),
        include_str!("../../assets/pages/packs.js"),
    ),
    (
        "card",
        "Card",
        include_str!("../../assets/pages/card.html"),
        include_str!("../../assets/pages/card.js"),
    ),
    (
        "not-found",
        "Not found",
        include_str!("../../assets/pages/not-found.html"),
        include_str!("../../assets/pages/not-found.js"),
    ),
];

/// The stream overlays' document (`/overlay/{account}/{kind}`, OBS browser sources): a
/// transparent 1920×1080 stage with no navigation; `{{page}}`, `{{tab}}`, `{{style}}`,
/// `{{body}}`, `{{script}}` as in [`SHELL`].
const OVERLAY_SHELL: &str = include_str!("../../assets/overlay-shell.html");
/// Every overlay's styles, after the site's (and the recap's, for the recap overlay).
const OVERLAY_CSS: &str = include_str!("../../assets/pages/overlay.css");
/// Every overlay's script (`OV`), after site.js and ahead of the overlay's own.
const OVERLAY_JS: &str = include_str!("../../assets/pages/overlay.js");
/// The recap's styles: the recap page's own, and the recap overlay's card.
const RECAP_CSS: &str = include_str!("../../assets/pages/recap.css");
/// Moonwalk's styles (the page's own layout on the site's tokens), then its cards' styles (the
/// `mwc:` block moonwalk-cards.js draws the covers and pack faces with; inert on the page).
const MOONWALK_CSS: &str = concat!(
    include_str!("../../assets/pages/moonwalk.css"),
    "
",
    include_str!("../../assets/pages/moonwalk-cards.css")
);
/// Moonwalk's cards (`MoonwalkCards`: the covers, the pack faces, the pack), ahead of the page's
/// own script in its one inline block.
pub(crate) const MOONWALK_CARDS_JS: &str = include_str!("../../assets/pages/moonwalk-cards.js");
/// Moonwalk's upload queue and its box (`MoonwalkUpload`), ahead of moonwalk.js.
pub(crate) const MOONWALK_UPLOAD_JS: &str = include_str!("../../assets/pages/moonwalk-upload.js");
/// The recap's story panels, shared by the recap page and the recap overlay.
const RECAP_PANELS_JS: &str = include_str!("../../assets/pages/recap-panels.js");

/// The overlays: name, title, body fragment, page script (after site.js and overlay.js), and
/// whether it draws the recap's panels (recap.css and recap-panels.js).
const OVERLAY_SOURCES: &[(&str, &str, &str, &str, bool)] = &[
    (
        "overlay-scorebug",
        "Scorebug",
        include_str!("../../assets/pages/overlay-scorebug.html"),
        include_str!("../../assets/pages/overlay-scorebug.js"),
        false,
    ),
    (
        "overlay-swing",
        "Swing",
        include_str!("../../assets/pages/overlay-swing.html"),
        include_str!("../../assets/pages/overlay-swing.js"),
        false,
    ),
    (
        "overlay-recap",
        "Recap",
        include_str!("../../assets/pages/overlay-recap.html"),
        include_str!("../../assets/pages/overlay-recap.js"),
        true,
    ),
    // The channel overlays (`/overlay/channel/{key}/{kind}`, routes/channel.rs): the on-air set,
    // not one player's. The scorebug and the recap reuse the player overlays' markup (the recap its
    // script too: overlay.js points it at the channel's JSON).
    (
        "overlay-channel-evalbar",
        "Win %",
        include_str!("../../assets/pages/overlay-channel-evalbar.html"),
        include_str!("../../assets/pages/overlay-channel-evalbar.js"),
        false,
    ),
    (
        "overlay-channel-scorebug",
        "Scorebug",
        include_str!("../../assets/pages/overlay-scorebug.html"),
        include_str!("../../assets/pages/overlay-channel-scorebug.js"),
        false,
    ),
    (
        "overlay-channel-swing",
        "Swing",
        include_str!("../../assets/pages/overlay-swing.html"),
        include_str!("../../assets/pages/overlay-channel-swing.js"),
        false,
    ),
    (
        "overlay-channel-recap",
        "Recap",
        include_str!("../../assets/pages/overlay-recap.html"),
        include_str!("../../assets/pages/overlay-recap.js"),
        true,
    ),
    // The Idle scene's highlights loop: the only overlay that plays media.
    (
        "overlay-channel-highlights",
        "Highlights",
        include_str!("../../assets/pages/overlay-channel-highlights.html"),
        include_str!("../../assets/pages/overlay-channel-highlights.js"),
        false,
    ),
];

/// The `melee://` twin page's styles (`/l/`).
const LINK_CSS: &str = include_str!("../../assets/pages/link.css");
/// The pack page's styles.
const PACKS_CSS: &str = include_str!("../../assets/pages/packs.css");
/// The card page's styles (`/cards/view/...`).
const CARD_CSS: &str = include_str!("../../assets/pages/card.css");
/// The account page's styles (`/account/`).
const ACCOUNT_CSS: &str = include_str!("../../assets/pages/account.css");
/// The organiser page's styles (`/admin/`).
const ADMIN_CSS: &str = include_str!("../../assets/pages/admin.css");

/// Pages with styles of their own, appended to the shared stylesheet in the page's one
/// `<style>` block (so its hash pins both).
/// The set page's procedure panel (ladder-procedure.js).
const LADDER_SET_CSS: &str = include_str!("../../assets/pages/ladder-procedure.css");
/// The stream page's broadcast desk.
const STREAM_CSS: &str = include_str!("../../assets/pages/stream.css");
/// The Privacy and Terms pages' prose spacing.
const LEGAL_CSS: &str = include_str!("../../assets/pages/legal.css");
/// The download page's build panel.
const DOWNLOAD_CSS: &str = include_str!("../../assets/pages/download.css");
/// The Highlights page and one highlight's page.
const HIGHLIGHTS_CSS: &str = include_str!("../../assets/pages/highlights.css");
const PAGE_CSS: &[(&str, &str)] =
    &[
        ("highlights", HIGHLIGHTS_CSS),
        ("highlight", HIGHLIGHTS_CSS),
        ("recap", RECAP_CSS),
        ("moonwalk", MOONWALK_CSS),
        ("link", LINK_CSS),
        ("packs", PACKS_CSS),
        ("card", CARD_CSS),
        ("account", ACCOUNT_CSS),
        ("admin", ADMIN_CSS),
        ("ladder-set", LADDER_SET_CSS),
        ("stream", STREAM_CSS),
        ("privacy", LEGAL_CSS),
        ("terms", LEGAL_CSS),
        ("download", DOWNLOAD_CSS),
    ];

/// A finished page and the policy that pins its inline blocks.
struct Page {
    html: String,
    csp: String,
}

impl Page {
    /// The page's policy with one more directive, for a page that needs something of the
    /// configuration at request time (the stream page's `frame-src`); the base policy of every
    /// page stays as [`assemble`] made it.
    fn csp_with(&self, directive: &str) -> String {
        format!("{}; {directive}", self.csp)
    }
}

/// Every page, assembled on first use (Privacy and Terms with their markdown rendered in).
static PAGES: LazyLock<HashMap<&'static str, Page>> = LazyLock::new(|| {
    SOURCES
        .iter()
        .map(|(name, title, body, script)| {
            let body = match LEGAL_SOURCES.iter().find(|(page, _)| page == name) {
                Some((_, md)) => body.replacen("{{legal}}", &legal_html(md, title), 1),
                None => (*body).to_owned(),
            };
            (*name, assemble(name, title, &body, script))
        })
        .collect()
});

/// The legal page markdown `md` as HTML, for the page titled `title`: its own `# <title>`
/// heading is left out (the page's title row says it). Raw HTML in the markdown is shown as
/// text, and links and images keep only their words, so nothing in it can add markup, a
/// script or an address.
fn legal_html(md: &str, title: &str) -> String {
    use pulldown_cmark::{html, Event, Parser, Tag, TagEnd};
    let md = md.strip_prefix(&format!("# {title}\n")).unwrap_or(md);
    let events = Parser::new(md).filter_map(|event| match event {
        Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
        Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::HtmlBlock)
        | Event::End(TagEnd::Link | TagEnd::Image | TagEnd::HtmlBlock) => None,
        event => Some(event),
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

/// `[site] legal_pages = false` (installed at startup only then): every page loses the
/// footer's Privacy and Terms links ([`LEGAL_LINKS`]). Only HTML is touched, and the policy
/// stays as it is (its hashes pin the inline script and style, not the footer).
pub(crate) async fn without_legal_links(res: Response) -> Response {
    let html = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    if !html {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return ApiError::internal("a page's body could not be read").into_response();
    };
    let body = match std::str::from_utf8(&bytes) {
        Ok(text) if text.contains(LEGAL_LINKS) => axum::body::Body::from(text.replacen(LEGAL_LINKS, "", 1)),
        _ => axum::body::Body::from(bytes),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, body)
}

/// Every overlay, assembled on first use: site.css, (recap.css,) overlay.css; site.js,
/// overlay.js, (recap-panels.js,) the overlay's own script. Same policy as every page.
static OVERLAYS: LazyLock<HashMap<&'static str, Page>> = LazyLock::new(|| {
    OVERLAY_SOURCES
        .iter()
        .map(|(name, title, body, script, recap)| {
            let (css, js) = if *recap {
                (
                    format!("{SITE_CSS}
{RECAP_CSS}
{OVERLAY_CSS}"),
                    format!("{SITE_JS}
{OVERLAY_JS}
{RECAP_PANELS_JS}
{script}"),
                )
            } else {
                (format!("{SITE_CSS}
{OVERLAY_CSS}"), format!("{SITE_JS}
{OVERLAY_JS}
{script}"))
            };
            let tab = format!("{title} · melee.rs");
            let mut page = fill(OVERLAY_SHELL, name, &tab, title, &css, body, &js);
            if *name == "overlay-channel-highlights" {
                page.csp.push_str("; media-src 'self'");
            }
            (*name, page)
        })
        .collect()
});

/// Every page's image sources, as its policy states them.
/// The one remote origin is Discord's CDN: the top bar's account menu shows the visitor's avatar.
const IMG_SRC: &str = "img-src data: https://cdn.discordapp.com";

/// Fills the shell for page `name` (its `data-page`, for page-specific layout). The CSP allows
/// nothing but the page's own inline script and
/// style (by hash), requests to this server, fonts from this server, the empty `data:` icon,
/// and no framing.
fn assemble(name: &str, title: &str, body: &str, script: &str) -> Page {
    let engine = ENGINE_PAGES.contains(&name);
    let calendar = CALENDAR_PAGES.contains(&name);
    let cards;
    let script = if name == "moonwalk" {
        cards = format!("{MOONWALK_CARDS_JS}
{MOONWALK_UPLOAD_JS}
{script}");
        cards.as_str()
    } else {
        script
    };
    let script = if engine {
        format!("{SITE_JS}\n{}\n{script}", *ENGINE_JS_PINNED)
    } else if calendar {
        format!("{SITE_JS}\n{VENDOR_BEGIN}\n{CALENDAR_JS}\n{VENDOR_END}\n{script}")
    } else {
        format!("{SITE_JS}\n{script}")
    };
    let mut style = match PAGE_CSS.iter().find(|(page, _)| *page == name) {
        Some((_, css)) => format!("{SITE_CSS}\n{css}"),
        None => SITE_CSS.to_owned(),
    };
    if calendar {
        // The library's rules first, so the site's re-skin (site.css) wins on equal specificity.
        style = format!("{VENDOR_BEGIN}\n{CALENDAR_CSS}\n{VENDOR_END}\n{style}");
    }
    // The tab names the page on melee.rs ("Ladder · melee.rs"); the landing is the site itself.
    let tab = if name == "home" {
        title.to_owned()
    } else {
        format!("{title} · melee.rs")
    };
    let mut page = fill(SHELL, name, &tab, title, &style, body, &script);
    if MEDIA_PAGES.contains(&name) {
        // Clips, and their poster frames (an <video poster> loads under img-src).
        // Written as an art pack writes it (crate::art::with_art), which then leaves it alone.
        page.csp = page.csp.replacen("img-src data:", "img-src data: 'self'", 1);
        page.csp.push_str("; media-src 'self'");
    }
    if engine {
        Page { csp: wasm_csp(&page.csp), ..page }
    } else {
        page
    }
}

/// `base` for a page that compiles wasm (`'wasm-unsafe-eval'`) and runs the workers its own
/// script makes from blob: URLs: the pages of [`ENGINE_PAGES`].
fn wasm_csp(base: &str) -> String {
    base.replacen("script-src ", "script-src 'wasm-unsafe-eval' ", 1) + "; worker-src blob:"
}

/// The stats engine: `crates/stats_engine` built for `wasm32-unknown-unknown` and committed
/// (`scripts/build-stats-engine-wasm.sh` rebuilds it; `crates/stats_engine/tests/wasm_fresh.rs`
/// fails when its sources changed since). The recap's `sm_*` and Moonwalk's `mw_*` exports.
pub(crate) const STATS_ENGINE_WASM: &[u8] = include_bytes!("../../assets/stats_engine/stats_engine.wasm");

/// The wasm's version: the first 16 hex digits of its SHA-256 (the stamp's `wasm` line).
pub(crate) static WASM_VERSION: LazyLock<String> =
    LazyLock::new(|| hex::encode(Sha256::digest(STATS_ENGINE_WASM))[..16].to_owned());

/// [`ENGINE_JS`] with its wasm address pinned to [`WASM_VERSION`].
static ENGINE_JS_PINNED: LazyLock<String> = LazyLock::new(|| {
    let bare = "const WASM_URL = \"/assets/stats_engine.wasm\";";
    assert!(ENGINE_JS.contains(bare), "engine.js names its wasm address in one line");
    let pinned = format!("const WASM_URL = \"/assets/stats_engine.wasm?v={}\";", *WASM_VERSION);
    ENGINE_JS.replacen(bare, &pinned, 1)
});

/// `GET /assets/stats_engine.wasm`, and `GET /assets/moonwalk.wasm` (the same bytes, for tabs and
/// cached pages from before Moonwalk ran on the engine).
///
/// The engine pages ask for `?v=<`[`WASM_VERSION`]`>`: that address never changes its bytes, so
/// it is cached for good. Any other request (the bare addresses, a stale version) is `no-cache`
/// with the version as its ETag, so an old page or tab revalidates and gets the current bytes.
/// The router compresses these two routes (gzip, brotli) for a browser that asks.
pub async fn stats_engine_wasm(RawQuery(query): RawQuery, headers: HeaderMap) -> Response {
    let version = WASM_VERSION.as_str();
    let pinned = query
        .as_deref()
        .is_some_and(|q| q.split('&').any(|kv| kv.strip_prefix("v=") == Some(version)));
    let etag = format!("\"{version}\"");
    if pinned {
        return (
            [
                (header::CONTENT_TYPE, "application/wasm"),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::ETAG, etag.as_str()),
            ],
            STATS_ENGINE_WASM,
        )
            .into_response();
    }
    // A compressing layer may weaken the tag (`W/"…"`); either form matches.
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .map(str::trim)
                .any(|t| t == "*" || t.trim_start_matches("W/") == etag)
        });
    let head = [
        (header::CACHE_CONTROL, "no-cache"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::ETAG, etag.as_str()),
    ];
    if matches {
        return (StatusCode::NOT_MODIFIED, head).into_response();
    }
    (head, [(header::CONTENT_TYPE, "application/wasm")], STATS_ENGINE_WASM).into_response()
}

/// Pours a page into `shell` and pins its one inline script and style by hash.
fn fill(shell: &str, name: &str, tab: &str, title: &str, style: &str, body: &str, script: &str) -> Page {
    let html = shell
        .replace("{{page}}", name)
        .replace("{{tab}}", tab)
        .replace("{{title}}", title)
        .replace("{{style}}", style)
        .replace("{{body}}", body)
        .replace("{{script}}", script);
    let csp = format!(
        "default-src 'none'; script-src 'sha256-{}'; style-src 'sha256-{}'; \
         connect-src 'self'; font-src 'self'; {IMG_SRC}; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'",
        inline_hash(&html, "script"),
        inline_hash(&html, "style"),
    );
    Page { html, csp }
}

/// Every page as it is served (before any per-request head tags), sorted by name: for the
/// copy and class checks in the tests, which look at the pages no route serves yet too.
pub fn assembled_pages() -> Vec<(&'static str, String)> {
    let mut out: Vec<_> = PAGES.iter().map(|(name, p)| (*name, p.html.clone())).collect();
    out.sort_by_key(|(name, _)| *name);
    out
}

/// Every stream overlay as it is served, sorted by name (for the copy checks in the tests).
pub fn assembled_overlays() -> Vec<(&'static str, String)> {
    let mut out: Vec<_> = OVERLAYS.iter().map(|(name, p)| (*name, p.html.clone())).collect();
    out.sort_by_key(|(name, _)| *name);
    out
}

/// The assembled overlay `name` (a key of [`OVERLAY_SOURCES`]) with its headers.
pub(crate) fn overlay(name: &'static str) -> Response {
    match OVERLAYS.get(name) {
        Some(p) => served(p, p.csp.clone(), ""),
        None => ApiError::internal(format_args!("no overlay named {name}")).into_response(),
    }
}

/// The pack page (`/packs`, `/packs/open/{id}`) with the one policy on the site that lets the
/// pack opener run ([`packs_csp`]).
pub(crate) fn packs() -> Response {
    page_with_csp("packs", |p| packs_csp(&p.csp))
}

/// The pack page's policy: the base one, plus scripts from this server (the opener's modules
/// under `/pack/`, imported by the page's own pinned script), wasm compilation, the card faces
/// and the opener's atlas (`'self'`, `blob:`), and framing by this site only (the overlay other
/// pages open it in). Only this page has it.
fn packs_csp(base: &str) -> String {
    base.replacen("script-src ", "script-src 'self' 'wasm-unsafe-eval' ", 1)
        .replacen(IMG_SRC, &format!("{IMG_SRC} 'self' blob:"), 1)
        .replacen("frame-ancestors 'none'", "frame-ancestors 'self'", 1)
}

/// The card page (`/cards/view/...`, [`crate::card_view`]): the pack opener's one-card viewer
/// and a moment's clip, under [`card_csp`].
pub(crate) fn card() -> Response {
    page_with_csp("card", |p| card_csp(&p.csp))
}

/// The card page's policy: the pack page's ([`packs_csp`]: the viewer's modules, wasm, the face
/// and atlas images), plus `media-src 'self'` for the clip (`/cards/clip/...`), which `default-src
/// 'none'` would otherwise block without a visible error. Only this page plays media. Unlike the
/// pack page it is never framed (no overlay opens it), so `frame-ancestors 'none'` again.
fn card_csp(base: &str) -> String {
    let csp = packs_csp(base).replacen("frame-ancestors 'self'", "frame-ancestors 'none'", 1);
    format!("{csp}; media-src 'self'")
}

/// Pages that play highlight clips from this server: their policy gains `media-src 'self'`
/// ([`assemble`]). The Highlights pages, the admin page's previews, and the four pages with a
/// featured strip (`AB.highlightStrip`).
const MEDIA_PAGES: &[&str] = &["highlights", "highlight", "admin", "home", "ladder", "ladder-player", "stream"];

/// The page `name` with `extra_head` before `</head>` (as [`page_with_head`]); a name in
/// [`MEDIA_PAGES`] plays clips under its own policy.
pub(crate) fn media_page(name: &'static str, extra_head: &str) -> Response {
    debug_assert!(MEDIA_PAGES.contains(&name));
    page_with_head(name, extra_head)
}

/// The hosts that may frame a highlight's player ([`highlight_embed`]): X's, for
/// `twitter:player`. No other page may be framed by another site.
const EMBED_ANCESTORS: &str = "frame-ancestors https://twitter.com https://*.twitter.com https://x.com https://*.x.com";

/// The highlight player X frames (`/highlights/{share_id}/embed`): the bare clip, on the overlay
/// shell (no site chrome), playing media from this server.
static EMBED: LazyLock<Page> = LazyLock::new(|| {
    fill(
        OVERLAY_SHELL,
        "highlight-embed",
        "Highlight · melee.rs",
        "Highlight",
        include_str!("../../assets/pages/highlight-embed.css"),
        include_str!("../../assets/pages/highlight-embed.html"),
        include_str!("../../assets/pages/highlight-embed.js"),
    )
});

/// [`EMBED`] with its headers: its policy plus `media-src 'self'`, and framing by X only.
pub(crate) fn highlight_embed() -> Response {
    let csp = EMBED.csp.replacen("frame-ancestors 'none'", EMBED_ANCESTORS, 1);
    let csp = csp.replacen("img-src data:", "img-src data: 'self'", 1);
    served(&EMBED, format!("{csp}; media-src 'self'"), "")
}

/// The assembled page `name` (a key of [`SOURCES`]) with its headers.
pub(crate) fn page(name: &'static str) -> Response {
    page_with_csp(name, |p| p.csp.clone())
}

/// The assembled page `name` with `extra` (space-separated sources) added to its policy's
/// `img-src`: `img-src data:` becomes `img-src data: {extra}`, still one directive.
// Unrouted until the account and admin pages are (phase 2b wave 2); drop the allow then.
#[allow(dead_code)]
pub(crate) fn page_with_img_src(name: &'static str, extra: &str) -> Response {
    page_with_csp(name, |p| {
        p.csp.replacen(IMG_SRC, &format!("{IMG_SRC} {extra}"), 1)
    })
}

/// The assembled page `name` with the policy `csp` makes from it.
fn page_with_csp(name: &'static str, csp: impl FnOnce(&Page) -> String) -> Response {
    page_with(name, csp, "")
}

/// The assembled page `name` with `extra_head` (already escaped markup, e.g. from
/// [`meta_tags`]) inserted just before `</head>`. The policy's hashes cover only the page's
/// inline `<script>` and `<style>` blocks, which this leaves alone.
pub(crate) fn page_with_head(name: &'static str, extra_head: &str) -> Response {
    page_with(name, |p| p.csp.clone(), extra_head)
}

fn page_with(name: &'static str, csp: impl FnOnce(&Page) -> String, extra_head: &str) -> Response {
    match PAGES.get(name) {
        Some(p) => served(p, csp(p), extra_head),
        None => ApiError::internal(format_args!("no page named {name}")).into_response(),
    }
}

/// `p` as a response under the policy `csp`, with `extra_head` before `</head>`.
fn served(p: &Page, csp: String, extra_head: &str) -> Response {
    let html = if extra_head.is_empty() {
        p.html.clone()
    } else {
        p.html.replacen("</head>", &format!("{extra_head}</head>"), 1)
    };
    // Every page may frame the pack page (`/packs/open/{id}?embed=1`) in its pack overlay
    // (`site.js`); a page with a frame source of its own (the stream page) names this site too.
    let csp = if csp.contains("frame-src ") {
        csp.replacen("frame-src ", "frame-src 'self' ", 1)
    } else {
        format!("{csp}; frame-src 'self'")
    };
    (
        [
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CONTENT_SECURITY_POLICY, csp),
        ],
        Html(html),
    )
        .into_response()
}

/// The `melee://` twin page (`/l/`): its heading and tab say `label` (a fixed label of the
/// server's, never request text), and `data` (the typed link, already validated) rides in a
/// JSON data block before `</head>` with `<`, `>` and `&` escaped, so it can close no tag. A
/// data block is not script: the policy's hashes, which pin the page's one inline script and
/// style, are unchanged.
pub(crate) fn link_page(
    status: StatusCode,
    label: &'static str,
    data: Option<&serde_json::Value>,
    cache: &'static str,
) -> Response {
    let Some(p) = PAGES.get("link") else {
        return ApiError::internal("no page named link").into_response();
    };
    let label = escape_attr(label);
    let mut html = p
        .html
        .replacen("<title>Link · melee.rs</title>", &format!("<title>{label} · melee.rs</title>"), 1)
        .replacen("<h1 id=\"title\">Link</h1>", &format!("<h1 id=\"title\">{label}</h1>"), 1)
        .replacen(
            "<span class=\"ld-num ld-big\" id=\"lk-label\">Link</span>",
            &format!("<span class=\"ld-num ld-big\" id=\"lk-label\">{label}</span>"),
            1,
        );
    if let Some(data) = data {
        let json = data
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
        let block = format!("<script type=\"application/json\" id=\"link-data\">{json}</script>\n");
        html = html.replacen("</head>", &format!("{block}</head>"), 1);
    }
    let mut res = (
        status,
        [
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CONTENT_SECURITY_POLICY, p.csp.clone()),
            (header::CACHE_CONTROL, cache.to_owned()),
        ],
        Html(html),
    )
        .into_response();
    // Its error answer is a page for a person: `json_errors` lets it through.
    res.extensions_mut().insert(super::HtmlErrorPage);
    res
}

/// `<meta>` tags, one per `(attribute, key, content)`, e.g. `("property", "og:title", t)`:
/// `<meta property="og:title" content="…">`, every value escaped for an attribute.
pub(crate) fn meta_tags(tags: &[(&str, &str, &str)]) -> String {
    tags.iter()
        .map(|(attr, key, content)| {
            format!(
                "<meta {attr}=\"{}\" content=\"{}\">\n",
                escape_attr(key),
                escape_attr(content)
            )
        })
        .collect()
}

/// `s` safe inside a double-quoted HTML attribute (and as element text).
pub(crate) fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' =>out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// `GET /`: the landing page, with the art pack's manifest when one is configured (the latest
/// set's portraits and stock icons).
pub async fn home(State(state): State<AppState>) -> Response {
    crate::art::with_art(&state, page("home")).await
}

/// `GET /events/{id}`: the bracket page; 404 unless the event exists. The id must be written
/// as decimal digits (no sign, no percent-escape): that is what the page's script reads back
/// from the address bar, so the server accepts exactly what the script does.
pub async fn event(State(state): State<AppState>, uri: Uri) -> Result<Response, ApiError> {
    let id = uri
        .path()
        .strip_prefix("/events/")
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<i64>().ok())
        .ok_or_else(|| ApiError::new(StatusCode::BAD_REQUEST, "event id must be a number"))?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM events WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such event"));
    }
    // The podium's cards and the entrants' stock icons come from the art pack.
    Ok(crate::art::with_art(&state, page("event")).await)
}

/// `GET /stream`: the stream page. With a `stream_url` configured its CSP alone gains
/// `frame-src <origin>`, so the page may frame that origin and nothing else; without one it is
/// as locked down as every other page.
pub async fn stream(State(state): State<AppState>) -> Response {
    // With an art pack, its manifest: the live sets' stock icons.
    let res = match state.cfg.stream_origin() {
        Some(origin) => page_with_csp("stream", |p| p.csp_with(&format!("frame-src {origin}"))),
        None => page("stream"),
    };
    crate::art::with_art(&state, res).await
}

/// `GET /live/{event}/{set}`: the live view of a set's current game (the page reads the ids
/// back from the address bar and dials `/v1/live/{event}/{set}`).
pub async fn live(Path((_event, _set)): Path<(u64, u64)>) -> Response {
    page("live")
}

/// `GET /schedule`: what is running and what is coming up. With an art pack, its manifest (the cards' portraits).
pub async fn schedule(State(state): State<AppState>) -> Response {
    crate::art::with_art(&state, page("schedule")).await
}

/// `GET /privacy`: the Privacy page; 404 with `[site] legal_pages = false`.
pub async fn privacy(State(state): State<AppState>) -> Response {
    legal_page(&state, "privacy")
}

/// `GET /terms`: the Terms page; 404 with `[site] legal_pages = false`.
pub async fn terms(State(state): State<AppState>) -> Response {
    legal_page(&state, "terms")
}

fn legal_page(state: &AppState, name: &'static str) -> Response {
    if state.cfg.site.legal_pages {
        page(name)
    } else {
        ApiError::new(StatusCode::NOT_FOUND, "no such page").into_response()
    }
}

/// `GET /history`: completed events and their placings.
pub async fn history() -> Response {
    page("history")
}

/// `GET /players`: the season's card binder. With an art pack, its manifest (the cards' portraits).
pub async fn players(State(state): State<AppState>) -> Response {
    crate::art::with_art(&state, page("players")).await
}

/// `GET /players/{tag}`: a player's profile; the tag matches in any case; 404 unless the
/// player exists.
pub async fn player(
    State(state): State<AppState>,
    Path(tag): Path<String>,
) -> Result<Response, ApiError> {
    super::results::find_player(&state.db, &tag).await?;
    Ok(page("player"))
}

/// `GET /moonwalk`: a player's year from their own replays, read in the browser by the stats
/// engine ([`STATS_ENGINE_WASM`], its `mw_*` exports). An engine page: its policy gains
/// `'wasm-unsafe-eval'` (compiling wasm) and `worker-src blob:` (the frame pass's workers)
/// through [`wasm_csp`]; it still connects to nothing but this server, and the page fetches
/// nothing but the wasm.
///
/// Its Moonwalk pack runs the pack opener (`/pack/`, imported by the page's pinned script), so its
/// policy alone gains `'self'` in `script-src` ([`moonwalk_csp`]); with an art pack it carries the
/// art's manifest and `img-src 'self'` like the ladder's pages ([`crate::art::with_art`]).
pub async fn moonwalk(State(state): State<AppState>) -> Response {
    crate::art::with_art(&state, page_with_csp("moonwalk", |p| moonwalk_csp(&p.csp))).await
}

/// Moonwalk's policy: its engine page policy plus scripts from this server (the pack opener's
/// modules). Its cards are drawn from data: images and its pack from canvases, so `img-src`
/// stays as it is.
fn moonwalk_csp(base: &str) -> String {
    base.replacen("script-src ", "script-src 'self' ", 1)
}

/// The pages' fonts by file name (`assets/fonts/README.md` says where they come from).
const FONTS: [(&str, &[u8]); 5] = [
    (
        "barlow-condensed-700.woff2",
        include_bytes!("../../assets/fonts/barlow-condensed-700.woff2"),
    ),
    ("hasklig-400.woff2", include_bytes!("../../assets/fonts/hasklig-400.woff2")),
    ("hasklig-500.woff2", include_bytes!("../../assets/fonts/hasklig-500.woff2")),
    ("inter-400.woff2", include_bytes!("../../assets/fonts/inter-400.woff2")),
    ("inter-600.woff2", include_bytes!("../../assets/fonts/inter-600.woff2")),
];

/// How long a font may be cached: a year, and never revalidated. A changed font gets a new
/// file name.
const FONT_CACHE: &str = "public, max-age=31536000, immutable";

/// `GET /assets/fonts/{file}`: one of the pages' fonts; any other name is a 404.
pub async fn font(Path(file): Path<String>) -> Result<Response, ApiError> {
    let (_, bytes) = FONTS
        .iter()
        .find(|(name, _)| *name == file)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such font"))?;
    Ok((
        [
            (header::CONTENT_TYPE, "font/woff2"),
            (header::CACHE_CONTROL, FONT_CACHE),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        *bytes,
    )
        .into_response())
}

/// Base64 SHA-256 of the text inside the page's one `<tag>…</tag>` block (empty if absent).
fn inline_hash(page: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let text = page
        .split_once(&open)
        .and_then(|(_, rest)| rest.split_once(&close))
        .map_or("", |(inner, _)| inner);
    base64(&Sha256::digest(text.as_bytes()))
}

/// Standard base64 with padding.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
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

#[cfg(test)]
mod tests {
    use super::{
        base64, meta_tags, page, page_with_head, page_with_img_src, wasm_csp, PAGES, SOURCES,
    };
    use axum::http::header;

    #[test]
    fn base64_matches_rfc_4648() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected, "{input:?}");
        }
    }

    /// Every source page assembles, with no placeholder left unfilled.
    #[test]
    fn every_page_assembles() {
        assert_eq!(PAGES.len(), SOURCES.len());
        for (name, page) in PAGES.iter() {
            // The vendored library's own strings (EventCalendar holds a "{{") are not ours.
            let mut ours = String::new();
            let mut rest = page.html.as_str();
            while let Some(start) = rest.find(super::VENDOR_BEGIN) {
                ours.push_str(&rest[..start]);
                let after = &rest[start..];
                rest = after.find(super::VENDOR_END).map_or("", |end| &after[end + super::VENDOR_END.len()..]);
            }
            ours.push_str(rest);
            assert!(!ours.contains("{{"), "{name}: placeholder left in page");
            // An engine page's policy is the base one with wasm and blob: workers allowed.
            let base = page
                .csp
                .replace("'wasm-unsafe-eval' ", "")
                .replace("; worker-src blob:", "");
            assert!(base.contains("script-src 'sha256-"), "{name}: {}", page.csp);
            assert_eq!(
                page.csp.contains("wasm") || page.csp.contains("worker-src"),
                super::ENGINE_PAGES.contains(name),
                "{name}: {}",
                page.csp
            );
        }
    }

    /// Head tags go in before `</head>`, escaped, and leave the policy as it was.
    #[test]
    fn head_tags_leave_the_policy_alone() {
        let tags = meta_tags(&[("property", "og:title", "A \"<b>\" & 'c'")]);
        assert_eq!(
            tags,
            "<meta property=\"og:title\" content=\"A &quot;&lt;b&gt;&quot; &amp; &#39;c&#39;\">
"
        );
        let with = page_with_head("recap", &tags);
        let plain = page("recap");
        let csp = |r: &axum::response::Response| r.headers()[header::CONTENT_SECURITY_POLICY].clone();
        assert_eq!(csp(&with), csp(&plain));
        let html = &PAGES["recap"].html;
        assert!(!html.contains("og:title"));
        assert_eq!(html.matches("</head>").count(), 1);
    }

    /// The account pages (not routed yet) and the legal pages carry the base policy, and only
    /// the helper that widens `img-src` does so, in place.
    #[test]
    fn new_pages_serve_with_csp() {
        for name in ["account", "admin", "privacy", "terms"] {
            let page = PAGES.get(name).unwrap_or_else(|| panic!("no page {name}"));
            // The admin page plays highlight clips, so its posters load from this server too.
            let want = if super::MEDIA_PAGES.contains(&name) {
                "img-src data: 'self' https://cdn.discordapp.com;"
            } else {
                "img-src data: https://cdn.discordapp.com;"
            };
            assert!(page.csp.contains(want), "{name}: {}", page.csp);
            assert_eq!(page.csp.matches("img-src").count(), 1, "{name}");
        }
        let res = page_with_img_src("account", "blob:");
        let csp = res.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            csp.matches("img-src data: https://cdn.discordapp.com blob:;")
                .count(),
            1,
            "{csp}"
        );
        assert_eq!(csp.matches("img-src").count(), 1, "{csp}");
    }

    /// Exactly the engine pages, Moonwalk and the recap, may compile wasm, and their policy is
    /// otherwise every page's.
    #[test]
    fn only_engine_pages_compile_wasm() {
        let mut engine: Vec<&str> = super::ENGINE_PAGES.to_vec();
        engine.sort_unstable();
        assert_eq!(engine, ["moonwalk", "recap"]);
        for (name, page) in PAGES.iter() {
            assert_eq!(page.csp.contains("wasm"), engine.contains(name), "{name}: {}", page.csp);
        }
        for name in engine {
            let csp = &PAGES[name].csp;
            assert!(
                csp.starts_with("default-src 'none'; script-src 'wasm-unsafe-eval' 'sha256-"),
                "{name}: {csp}"
            );
            let base = csp.replace("'wasm-unsafe-eval' ", "").replace("; worker-src blob:", "");
            assert_eq!(wasm_csp(&base), *csp, "{name}");
            assert!(csp.contains("connect-src 'self';"), "{name}: {csp}");
        }
    }

    /// The engine pages run their wasm in workers made from blob: URLs (their own script, so
    /// they still only run code the page's hash pins); no other page may start a worker.
    #[test]
    fn only_engine_pages_start_blob_workers() {
        for (name, page) in PAGES.iter().filter(|(n, _)| !super::ENGINE_PAGES.contains(n)) {
            assert!(!page.csp.contains("worker-src"), "{name}: {}", page.csp);
        }
        for name in super::ENGINE_PAGES {
            let csp = &PAGES[*name].csp;
            assert_eq!(csp.matches("worker-src").count(), 1, "{name}: {csp}");
            assert!(csp.ends_with("; worker-src blob:"), "{name}: {csp}");
        }
    }

    /// The Moonwalk script sends nothing anywhere but this site's replay collection (owner, Dec 12:
    /// uploads by default, "Analyse only, don't upload" to opt out): the engine's own fetches, the
    /// key check and uploads (`/v1/corpus/keys`, `/v1/corpus/games`) and the account's "Save my
    /// replays" (`/ladder/api/me/save-replays`), nothing else.
    #[test]
    fn moonwalk_page_sends_nothing() {
        let (_, _, html, js) = SOURCES.iter().find(|s| s.0 == "moonwalk").unwrap();
        for needle in [
            "XMLHttpRequest",
            "WebSocket",
            "sendBeacon",
            "EventSource",
            "RTCPeerConnection",
            "getJson",
            "postJson",
            "AB.post",
            "import(",
            "<form",
            "action=",
            "new Image",
            "src=",
            "href=\"http",
        ] {
            assert!(!js.contains(needle), "moonwalk.js has {needle:?}");
            assert!(!html.contains(needle), "moonwalk.html has {needle:?}");
            assert!(!super::ENGINE_JS.contains(needle), "engine.js has {needle:?}");
        }
        // Its requests are the engine's: the wasm (`Engine.load`) and the site models
        // (`Engine.models()`, the model list and the files). engine.js has exactly three
        // fetches: the wasm in load(), and the model list and files in models(). moonwalk.js
        // calls models() once and with no argument, so nothing of the visitor's goes with it.
        let fetches: Vec<&str> = js.split("fetch(").skip(1).map(|r| r.split([',', ')']).next().unwrap_or("")).collect();
        assert_eq!(
            fetches,
            ["\"/ladder/api/me/save-replays\"", "path", "\"/v1/corpus/games\""],
            "moonwalk.js fetches only the collection's routes"
        );
        assert_eq!(js.matches("sendJson(\"/v1/corpus/keys\"").count(), 1, "the key check");
        assert_eq!(js.matches("sendJson(").count(), 2, "its definition and the key check, nothing else");
        assert!(!super::MOONWALK_UPLOAD_JS.contains("fetch("), "the queue gets its calls from the page");
        assert!(js.contains("Engine.load()"));
        assert_eq!(js.matches("Engine.models").count(), 1, "moonwalk.js asks for the models once");
        assert!(js.contains("await Engine.models();"), "with no argument");
        let engine = super::ENGINE_JS;
        let fetches: Vec<usize> = engine.match_indices("fetch(").map(|(i, _)| i).collect();
        assert_eq!(fetches.len(), 3, "engine.js fetches");
        assert!(engine[fetches[0]..].starts_with("fetch(WASM_URL)"));
        let load = engine.find("function load()").unwrap();
        let models = engine.find("async function models(known)").unwrap();
        assert!(load < fetches[0] && fetches[0] < models, "the wasm fetch is load()'s");
        assert!(fetches[1] > models && fetches[2] > models, "the other two are models()'");
        assert!(engine[fetches[1]..].starts_with("fetch(\"/ladder/api/models\")"));
        assert!(engine[fetches[2]..].starts_with("fetch(\"/models/\""));
        // The page's words: labels only, never the word the owner ruled out.
        let page = &PAGES["moonwalk"].html;
        assert!(!page.to_lowercase().contains("wrapped"));
    }

    /// Moonwalk's cards ask this server for the site's five fonts and the pack opener's module,
    /// by fixed addresses, and nothing else: no address is built from the visitor's data, and
    /// nothing is sent (the cards are drawn here, saved or shared from here).
    #[test]
    fn moonwalk_cards_fetch_only_fixed_assets() {
        let js = super::MOONWALK_CARDS_JS;
        for needle in [
            "XMLHttpRequest", "WebSocket", "sendBeacon", "EventSource", "RTCPeerConnection",
            "getJson", "postJson", "AB.post", "<form", "method:", "body:", "href=\"http", "https://",
        ] {
            assert!(!js.contains(needle), "moonwalk-cards.js has {needle:?}");
        }
        assert_eq!(js.matches("fetch(").count(), 1, "one fetch");
        assert!(js.contains("await fetch(path);"), "the font fetch");
        assert_eq!(js.matches("import(").count(), 1, "one import");
        assert!(js.contains("import(PACK_MODULE)"));
        assert!(js.contains("const PACK_MODULE = \"/pack/b/open-pack.js\";"));
        // `path` is one of FONT_FILES' fixed addresses.
        let fonts = &js[js.find("const FONT_FILES = [").unwrap()..];
        let fonts = &fonts[..fonts.find("];").unwrap()];
        assert_eq!(fonts.matches("\"/assets/fonts/").count(), 5, "{fonts}");
        assert!(js.contains("FONT_FILES.map(async ([family, weight, path]) =>"));
        // The page's words: labels only.
        assert!(!js.to_lowercase().contains("wrapped"));
    }

    /// Privacy and Terms: the markdown's own title is the page's title row, not a second
    /// heading; raw HTML in the markdown is shown as text and links are plain text, so nothing
    /// in it can add markup or script.
    #[test]
    fn legal_markdown_renders_escaped() {
        let md = concat!(
            "# Terms\n\n",
            "A <script>alert(1)</script> b.\n\n",
            "<img src=x onerror=alert(1)>\n\n",
            "## Head\n\n",
            "- one `two` **three**\n\n",
            "[link](javascript:alert(1)) ![pic](x.png)\n",
        );
        let html = super::legal_html(md, "Terms");
        assert!(!html.contains("<h1>"), "{html}");
        assert!(html.contains("<h2>Head</h2>"), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "{html}");
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"), "{html}");
        assert!(html.contains("<li>one <code>two</code> <strong>three</strong></li>"), "{html}");
        assert!(html.contains("link pic"), "{html}");
        for bad in ["<script", "<img", "<a ", "javascript:"] {
            assert!(!html.contains(bad), "{bad}: {html}");
        }
        // A heading that is not the page's title stays.
        assert!(super::legal_html("# Other\n", "Terms").contains("<h1>Other</h1>"));
    }

    /// The one wasm carries both pages' exports: Moonwalk's `mw_*` and the recap's `sm_*`.
    #[test]
    fn engine_wasm_is_a_module_with_both_pages_exports() {
        let w = super::STATS_ENGINE_WASM;
        assert_eq!(&w[..4], b"\0asm");
        for name in [
            "mw_alloc",
            "mw_free",
            "mw_add_game",
            "mw_summary",
            "mw_result_len",
            "mw_reset",
            "mw_set_offsets",
            "mw_set_model",
            "mw_has_model",
            "mw_game_count",
            "mw_frame_targets",
            "mw_add_frames",
            "mw_analyse",
            "mw_put_frames",
            "sm_alloc",
            "sm_free",
            "sm_result_len",
            "sm_set_model",
            "sm_analyse_slp",
            "sm_analyse_blob",
            "sm_shrink",
            "memory",
        ] {
            assert!(
                w.windows(name.len()).any(|x| x == name.as_bytes()),
                "no export {name}"
            );
        }
    }
}
