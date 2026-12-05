//! The page-transition wipe: on a same-origin navigation a running silhouette sweeps across the
//! screen and the new page is revealed behind it (cross-document View Transitions, CSS only).
//!
//! The silhouette is private art, never part of this repo: `wipe/wipe.svg` (an animated SVG,
//! its frames toggled by its own CSS) and `wipe/wipe.json` (`{"frames":8,"fps":20,"aspect":0.8}`,
//! aspect = width / height) inside the `[art] dir` pack. Without both every page is exactly as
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

/// How long the sweep takes.
pub const DURATION_MS: u32 = 440;
/// The silhouette's height, as a share of the viewport's.
const HEIGHT_VH: f64 = 38.0;
/// The streak behind the silhouette, in silhouette widths.
const STREAK: f64 = 1.4;
/// The `id` of the wipe's `<style>` block.
pub const STYLE_ID: &str = "ab-wipe";

/// `wipe/wipe.json`.
#[derive(Deserialize, Debug, Clone, Copy)]
pub struct WipeMeta {
    pub frames: u32,
    pub fps: f64,
    /// Width / height of the SVG's view box.
    pub aspect: f64,
}

impl WipeMeta {
    fn valid(&self) -> bool {
        (1..=2000).contains(&self.frames)
            && self.fps.is_finite()
            && (1.0..=120.0).contains(&self.fps)
            && self.aspect.is_finite()
            && (0.1..=10.0).contains(&self.aspect)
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

/// The wipe's style block. The new page's snapshot is clipped to everything left of a moving
/// edge, the old page shows to its right, and the silhouette (on the new page, drawn while a
/// view transition is active) runs with its front on that edge, a short streak behind it. Both
/// move on the same curve over the same time, so the figure carries the edge across.
pub fn css(meta: &WipeMeta, version: &str) -> String {
    let d = DURATION_MS;
    let h = HEIGHT_VH;
    let a = meta.aspect;
    // The whole element: the figure plus its streak, in vh.
    let fig = h * a;
    let total = fig * (1.0 + STREAK);
    let streak_w = fig * STREAK + fig * 0.35;
    let ease = "cubic-bezier(.5,0,.5,1)";
    format!(
        "\n@media (prefers-reduced-motion: no-preference) {{\n\
@supports selector(:active-view-transition) {{\n\
@view-transition {{ navigation: auto; }}\n\
::view-transition-group(root) {{ animation-duration: {d}ms; }}\n\
::view-transition-old(root) {{ animation: none; mix-blend-mode: normal; }}\n\
::view-transition-new(root) {{ animation: ab-wipe-reveal {d}ms {ease} both; mix-blend-mode: normal; }}\n\
html::after {{\n\
  content: \"\"; position: fixed; z-index: 2147483647; left: 0; top: calc(50% - {hh:.2}vh);\n\
  width: {total:.2}vh; height: {h:.2}vh; pointer-events: none; visibility: hidden;\n\
  transform: translateX(-100%);\n\
  background:\n\
    url(\"/art/wipe/wipe.svg?v={version}\") right center / {fig:.2}vh 100% no-repeat,\n\
    linear-gradient(90deg, #ff5a3600, #ff5a36d0) left 38% / {streak_w:.2}vh 3% no-repeat,\n\
    linear-gradient(90deg, #ff5a3600, #ff5a3690) left 58% / {streak_w:.2}vh 2% no-repeat;\n\
}}\n\
html:active-view-transition::after {{ visibility: visible; animation: ab-wipe-run {d}ms {ease} both; }}\n\
@keyframes ab-wipe-run {{ from {{ transform: translateX(-100%); }} to {{ transform: translateX(100vw); }} }}\n\
@keyframes ab-wipe-reveal {{ from {{ clip-path: inset(0 100% 0 0); }} to {{ clip-path: inset(0 -{total:.2}vh 0 0); }} }}\n\
}}\n\
}}\n",
        hh = h / 2.0,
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
    if overlay {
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
        let css = css(&WipeMeta { frames: 8, fps: 20.0, aspect: 0.8 }, "abc");
        assert!(css.trim_start().starts_with("@media (prefers-reduced-motion: no-preference) {"));
        assert!(css.contains("@view-transition { navigation: auto; }"));
        assert!(css.contains("/art/wipe/wipe.svg?v=abc"));
        assert_eq!(css.matches('{').count(), css.matches('}').count());
        assert!(!css.contains("</"));
    }
}
