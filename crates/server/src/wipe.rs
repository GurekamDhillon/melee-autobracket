//! The page-transition wipe: on a same-origin navigation a running silhouette sweeps across the
//! screen and the new page is revealed behind it (cross-document View Transitions, CSS only).
//!
//! The silhouette is private art, never part of this repo: `wipe/wipe.svg` (an animated SVG,
//! its own clock runs the figure's frames) and `wipe/wipe.json`
//! (`{"frames":8,"fps":15,"aspect":0.8,"duration_ms":1000}`, aspect = width / height, the
//! sweep's length optional) inside the `[art] dir` pack. Without both every page is exactly as
//! it was: no wipe and no crossfade either (browsers keep their normal navigation).
//!
//! With them, every site page (not the stream overlays) carries one more inline `<style>`
//! block, pinned by its own hash in `style-src`, and its `img-src` gains `'self'` (the
//! silhouette is `/art/wipe/wipe.svg`). The block is all inside
//! `@media (prefers-reduced-motion: no-preference)` and `@supports selector(:active-view-transition)`,
//! so reduced motion and browsers without View Transitions get nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::state::AppState;

/// How long the sweep takes when `wipe.json` does not say (`duration_ms`).
pub const DURATION_MS: u32 = 1000;
/// The figure's height: at most this many pixels, ...
const HEIGHT_PX: f64 = 460.0;
/// ... at most this share of the viewport's height, ...
const HEIGHT_VH: f64 = 50.0;
/// ... and at most this share of the viewport's width wide.
const WIDTH_VW: f64 = 60.0;
/// The `id` of the wipe's `<style>` block.
pub const STYLE_ID: &str = "ab-wipe";

/// `wipe/wipe.json`.
#[derive(Deserialize, Debug, Clone, Copy)]
pub struct WipeMeta {
    pub frames: u32,
    pub fps: f64,
    /// Width / height of the SVG's view box.
    pub aspect: f64,
    /// The sweep's length (the figure's own frame rate is `fps`, independent of it).
    #[serde(default)]
    pub duration_ms: Option<u32>,
    /// Which way the figure travels: "rtl" (right to left, the default; it still faces and
    /// runs right, so it moonwalks) or "ltr".
    #[serde(default)]
    pub sweep: Sweep,
}

/// Which way the wipe's figure travels across the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sweep {
    /// Right to left (the figure faces and runs right: a moonwalk).
    #[default]
    Rtl,
    /// Left to right.
    Ltr,
}

impl WipeMeta {
    fn valid(&self) -> bool {
        (1..=2000).contains(&self.frames)
            && self.fps.is_finite()
            && (1.0..=120.0).contains(&self.fps)
            && self.aspect.is_finite()
            && (0.1..=10.0).contains(&self.aspect)
            && self.duration_ms.is_none_or(|d| (200..=3000).contains(&d))
    }
}

/// A configured wipe: the style block's text and its CSP hash source.
#[derive(Debug)]
pub struct Wipe {
    pub css: String,
    /// `'sha256-…'`, for `style-src`.
    pub hash: String,
}

/// What a pack's wipe files looked like when last read, so a rebuilt silhouette shows without a
/// restart.
type Stamp = Option<(SystemTime, u64, SystemTime, u64)>;

static WIPES: LazyLock<Mutex<HashMap<PathBuf, (Stamp, Option<Arc<Wipe>>)>>> = LazyLock::new(Default::default);

fn stamp(dir: &Path) -> Stamp {
    let svg = std::fs::metadata(dir.join("wipe.svg")).ok()?;
    let json = std::fs::metadata(dir.join("wipe.json")).ok()?;
    if !svg.is_file() || !json.is_file() {
        return None;
    }
    Some((svg.modified().ok()?, svg.len(), json.modified().ok()?, json.len()))
}

/// The wipe of the pack whose root (the folder of `manifest.json`, see
/// [`crate::art::ArtConfig::root`]) is `root`, or `None` when it has none or its files are
/// unreadable.
pub fn for_root(root: &Path) -> Option<Arc<Wipe>> {
    let dir = root.join("wipe");
    let now = stamp(&dir);
    let mut cache = WIPES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, w)) = cache.get(&dir) {
        if *s == now {
            return w.clone();
        }
    }
    let wipe = now.and_then(|_| load(&dir)).map(Arc::new);
    cache.insert(dir, (now, wipe.clone()));
    wipe
}

/// The configured wipe, if any.
pub fn current(state: &AppState) -> Option<Arc<Wipe>> {
    for_root(&state.cfg.art.as_ref()?.root())
}

fn load(dir: &Path) -> Option<Wipe> {
    let svg = std::fs::read(dir.join("wipe.svg")).ok()?;
    let meta: WipeMeta = match std::fs::read_to_string(dir.join("wipe.json")).map(|t| serde_json::from_str(&t)) {
        Ok(Ok(m)) => m,
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "the art pack's wipe/wipe.json is unreadable; no wipe");
            return None;
        }
        Err(_) => return None,
    };
    if !meta.valid() || svg.is_empty() {
        tracing::warn!(?meta, "the art pack's wipe is out of range; no wipe");
        return None;
    }
    let version: String = Sha256::digest(&svg)[..6].iter().map(|b| format!("{b:02x}")).collect();
    let css = css(&meta, &version);
    let hash = format!("'sha256-{}'", crate::routes::view::base64(&Sha256::digest(css.as_bytes())));
    Some(Wipe { css, hash })
}

/// The wipe's style block. Everything moves on one clock: every animation is one of the view
/// transition's own pseudo-elements', started together with the same length and curve.
///
/// The figure is its own transition group: the shell's zero-size `svg.defs` (on every page)
/// carries `view-transition-name: ab-wipe`, and `::view-transition-group(ab-wipe)` is restyled
/// as a figure-sized box with the SVG as its background, travelling from off the left edge to
/// off the right. Named groups paint above the root, so the figure is drawn whole, over both
/// pages, and only its own pixels: the SVG is transparent around it, no band, no box. The two
/// pages share one edge at every instant, the figure's centre line: the new page is clipped to
/// its left and the old page to its right, both measured from the page's left side (so a
/// scrollbar cannot shift one against the other) and moved by keyframes of the same length and
/// curve as the figure's: never a gap (the bare root showing through), never an overlap. No fades, no streaks: nothing trails the figure.
/// The figure's run cycle is the SVG's own animation (its `fps`), independent of the sweep.
///
/// `html::after` (hidden, 1 px) only fetches the SVG ahead of the first navigation.
pub fn css(meta: &WipeMeta, version: &str) -> String {
    let d = meta.duration_ms.unwrap_or(DURATION_MS);
    let a = meta.aspect;
    // The figure's height and width: legible on a desktop (up to 460 px tall), never more than
    // half the screen's height or 60% of its width (phones).
    let h = format!("min({HEIGHT_PX:.0}px, {HEIGHT_VH:.0}vh, {:.2}vw)", WIDTH_VW / a);
    let w = format!("min({:.1}px, {:.2}vh, {WIDTH_VW:.0}vw)", HEIGHT_PX * a, HEIGHT_VH * a);
    let ease = "cubic-bezier(.45,0,.55,1)";
    let url = format!("/art/wipe/wipe.svg?v={version}");
    // The shared edge is the figure's centre. Left to right: the new page left of it, the old
    // page right of it. Right to left (the default): the new page right of it, the old left.
    let (run_from, run_to, new_from, new_to, old_from, old_to) = if meta.sweep == Sweep::Ltr {
        (
            format!("calc(-1 * {w})"),
            "100vw".to_string(),
            format!("inset(0 calc(100% + {w} / 2) 0 0)"),
            format!("inset(0 calc(100% - 100vw - {w} / 2) 0 0)"),
            format!("inset(0 0 0 calc(-1 * {w} / 2))"),
            format!("inset(0 0 0 calc(100vw + {w} / 2))"),
        )
    } else {
        (
            "100vw".to_string(),
            format!("calc(-1 * {w})"),
            format!("inset(0 0 0 calc(100vw + {w} / 2))"),
            format!("inset(0 0 0 calc(-1 * {w} / 2))"),
            format!("inset(0 calc(100% - 100vw - {w} / 2) 0 0)"),
            format!("inset(0 calc(100% + {w} / 2) 0 0)"),
        )
    };
    format!(
        "\n@media (prefers-reduced-motion: no-preference) {{\n\
@supports selector(:active-view-transition) {{\n\
@view-transition {{ navigation: auto; }}\n\
svg.defs {{ view-transition-name: ab-wipe; }}\n\
::view-transition-group(root) {{ animation: none; }}\n\
::view-transition-old(root) {{ mix-blend-mode: normal; animation: ab-wipe-old {d}ms {ease} both; }}\n\
::view-transition-new(root) {{ mix-blend-mode: normal; animation: ab-wipe-new {d}ms {ease} both; }}\n\
::view-transition-group(ab-wipe) {{\n\
  left: 0; top: calc(50vh - {h} / 2); width: {w}; height: {h};\n\
  background: url(\"{url}\") center / 100% 100% no-repeat;\n\
  animation: ab-wipe-run {d}ms {ease} both;\n\
}}\n\
::view-transition-image-pair(ab-wipe) {{ display: none; }}\n\
@keyframes ab-wipe-run {{ from {{ transform: translateX({run_from}); }} to {{ transform: translateX({run_to}); }} }}\n\
@keyframes ab-wipe-new {{ from {{ clip-path: {new_from}; }} to {{ clip-path: {new_to}; }} }}\n\
@keyframes ab-wipe-old {{ from {{ clip-path: {old_from}; }} to {{ clip-path: {old_to}; }} }}\n\
html::after {{ content: \"\"; position: fixed; left: 0; top: 0; width: 1px; height: 1px; visibility: hidden; pointer-events: none; background: url(\"{url}\") no-repeat; }}\n\
}}\n\
}}\n",
    )
}

/// `res` with the wipe when one is configured: its style block before `</head>`, that block's
/// hash in `style-src` and `'self'` in `img-src`. Only a successful HTML page with a
/// hash-pinned policy is touched; anything else is returned as it is.
pub async fn with_wipe(wipe: &Wipe, res: Response) -> Response {
    let (mut parts, body) = res.into_parts();
    let is_html = parts
        .headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    let csp = parts
        .headers
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .filter(|c| c.contains("style-src 'sha256-"))
        .map(str::to_owned);
    let (true, Some(csp)) = (is_html && parts.status.is_success(), csp) else {
        return Response::from_parts(parts, body);
    };
    let Ok(bytes) = axum::body::to_bytes(body, 8 << 20).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let html = String::from_utf8_lossy(&bytes);
    if !html.contains("</head>") {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    }
    let html = html.replacen("</head>", &format!("<style id=\"{STYLE_ID}\">{}</style>\n</head>", wipe.css), 1);
    let csp = add_sources(&csp, &wipe.hash);
    let Ok(v) = HeaderValue::from_str(&csp) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    parts.headers.insert(header::CONTENT_SECURITY_POLICY, v);
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(html))
}

/// `csp` with `hash` added to `style-src` and `'self'` to `img-src` (once).
fn add_sources(csp: &str, hash: &str) -> String {
    csp.split(';')
        .map(str::trim)
        .map(|d| {
            if d.starts_with("style-src ") {
                format!("{d} {hash}")
            } else if d.starts_with("img-src ") && !d.split_whitespace().any(|s| s == "'self'") {
                format!("{d} 'self'")
            } else {
                d.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The middleware: every page but the stream overlays (OBS sources, which never navigate) gets
/// the wipe when one is configured.
pub async fn layer(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let overlay = req.uri().path().starts_with("/overlay/");
    let res = next.run(req).await;
    // Only a page can carry the wipe: anything else (a picture, JSON) never looks at its files.
    let html = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    if overlay || !html {
        return res;
    }
    match current(&state) {
        Some(w) => with_wipe(&w, res).await,
        None => res,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_added_once() {
        let csp = "default-src 'none'; script-src 'sha256-a'; style-src 'sha256-b'; img-src data:; base-uri 'none'";
        assert_eq!(
            add_sources(csp, "'sha256-w'"),
            "default-src 'none'; script-src 'sha256-a'; style-src 'sha256-b' 'sha256-w'; img-src data: 'self'; base-uri 'none'"
        );
        let csp = "style-src 'sha256-b'; img-src data: 'self'";
        assert_eq!(add_sources(csp, "'sha256-w'"), "style-src 'sha256-b' 'sha256-w'; img-src data: 'self'");
    }

    #[test]
    fn the_wipe_is_motion_gated() {
        let css = css(&WipeMeta { frames: 8, fps: 15.0, aspect: 0.8, duration_ms: None, sweep: Sweep::Rtl }, "abc");
        assert!(css.contains(&format!("{DURATION_MS}ms")));
        // One clock: every animation is a view-transition pseudo-element's, same length and
        // curve; nothing on the page itself moves, and nothing fades or trails.
        assert!(!css.contains(":active-view-transition::after") && !css.contains("gradient"));
        assert_eq!(css.matches("1000ms cubic-bezier(.45,0,.55,1) both").count(), 3);
        // No band: nothing on the page is painted but the figure.
        assert!(!css.contains("image-pair(root)") && !css.contains("--c-bg"));
        let slow = super::css(&WipeMeta { frames: 8, fps: 15.0, aspect: 0.8, duration_ms: Some(1500), sweep: Sweep::Ltr }, "abc");
        assert!(slow.contains("1500ms") && !slow.contains("1000ms"));
        assert!(css.trim_start().starts_with("@media (prefers-reduced-motion: no-preference) {"));
        assert!(css.contains("@view-transition { navigation: auto; }"));
        assert!(css.contains("/art/wipe/wipe.svg?v=abc"));
        assert_eq!(css.matches('{').count(), css.matches('}').count());
        assert!(!css.contains("</"));
    }
}
