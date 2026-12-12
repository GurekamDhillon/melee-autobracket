//! Character art from a private art pack (docs/superpowers/specs/2026-12-04-moonwalk-design.md,
//! "Character art slots"): `<dir>/<internal char id>/<costume>/{css,stock}.png` beside
//! `<dir>/manifest.json`. The pack is never part of this repo; `[art] dir` points at it. Without
//! it every page is as it was: no art, no `/art/` route, the same policy.
//!
//! With a pack, the ladder's pages and overlays carry the manifest in a JSON data block
//! (`#ab-art`, read by `site.js`), their policy's `img-src` gains `'self'`, and `/art/…` serves
//! the pictures.
//!
//! Stage pictures ride along: `<root>/stages/<external stage id>/card.webp` (the card crop) and
//! `full.webp` (the wide render), or the same beside the pack (`<dir>/stages/…`, when `dir` is the
//! pack's parent). The manifest block lists the stages that have a `card.webp` (`"stages":[…]`);
//! no folder, no list, and the cards keep the stage's name as type. A stage's select-screen icon,
//! `stages/<id>/icon.png`, is listed apart (`"stage_icons":[…]`): the procedure panel prefers it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use axum::extract::{Path as UrlPath, RawQuery, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::routes::ApiError;
use crate::state::AppState;

/// The `[art]` table.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct ArtConfig {
    /// The pack: the folder holding `manifest.json`, or its parent when that holds `art/`.
    pub dir: PathBuf,
}

impl ArtConfig {
    /// The folder `manifest.json` is in.
    pub fn root(&self) -> PathBuf {
        if !self.dir.join("manifest.json").is_file() && self.dir.join("art").join("manifest.json").is_file() {
            return self.dir.join("art");
        }
        self.dir.clone()
    }

    /// The folder of the stage pictures: `<root>/stages`, else `<dir>/stages`, if either is one.
    pub fn stages(&self) -> Option<PathBuf> {
        [self.root().join("stages"), self.dir.join("stages")].into_iter().find(|d| d.is_dir())
    }
}

/// The external stage ids (Game Start's, as `site.js`'s `STAGES`) that have a card picture.
fn stage_ids(dir: Option<&Path>) -> Vec<u32> {
    stage_ids_with(dir, "card.webp")
}

/// The external stage ids whose folder holds `file`.
fn stage_ids_with(dir: Option<&Path>, file: &str) -> Vec<u32> {
    let Some(dir) = dir else { return Vec::new() };
    let mut ids: Vec<u32> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let id = name.parse::<u32>().ok().filter(|_| name.len() <= 3 && name.bytes().all(|b| b.is_ascii_digit()))?;
                    e.path().join(file).is_file().then_some(id)
                })
                .collect()
        })
        .unwrap_or_default();
    ids.sort_unstable();
    ids
}

/// Where the art's credit links (the spec's approved credit). It rides in the manifest block, so
/// a page without a pack holds no external address.
pub const CREDIT_URL: &str = "https://github.com/AeonSSB/Melee-CSProject";

/// How long a picture asked for without a version may be cached: a day, then revalidated by its
/// ETag. A rebuilt pack shows within a day.
pub const ART_CACHE: &str = "public, max-age=86400";
/// How long a picture asked for with the pack's version (`?v=`, the manifest's `v`, which
/// `site.js` adds to every picture's address) may be cached: for good. A rebuilt pack has a new
/// version, so new addresses.
pub const ART_CACHE_PINNED: &str = "public, max-age=31536000, immutable";

/// Each pack's manifest as the pages carry it (re-serialised, so only its known fields), by
/// folder; read once.
static MANIFESTS: LazyLock<Mutex<HashMap<PathBuf, Option<Arc<str>>>>> = LazyLock::new(Default::default);

#[derive(Deserialize, serde::Serialize)]
struct Manifest {
    version: u32,
    chars: HashMap<String, Char>,
}

/// The pack's version: the first 12 hex digits of the SHA-256 of `manifest.json`'s text and its
/// modification time (a rebuilt pack rewrites its manifest).
fn pack_version(text: &str, modified: Option<std::time::SystemTime>) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    let nanos = modified
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    h.update(nanos.to_le_bytes());
    h.finalize()[..6].iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Deserialize, serde::Serialize)]
struct Char {
    costumes: Vec<u8>,
}

/// The manifest of the pack at `art` as JSON (`{"version":1,"chars":{"<id>":{"costumes":[…]}},
/// "stages":[…],"stage_icons":[…],"credit_url":"…","v":"<pack version>"}`),
/// or `None` when it is missing or unreadable (then the pages show no art).
fn manifest(art: &ArtConfig) -> Option<Arc<str>> {
    let root = art.root();
    let mut cache = MANIFESTS.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .entry(root.clone())
        .or_insert_with(|| {
            let path = root.join("manifest.json");
            let text = std::fs::read_to_string(&path).ok()?;
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let m: Manifest = match serde_json::from_str(&text) {
                Ok(m) => m,
                Err(e) => {
                    tracing::warn!(error = %e, "the art pack's manifest.json is unreadable; no art");
                    return None;
                }
            };
            let mut v = serde_json::to_value(&m).ok()?;
            v["credit_url"] = serde_json::Value::String(CREDIT_URL.to_owned());
            let stages_dir = art.stages();
            let stages = stage_ids(stages_dir.as_deref());
            let icons = stage_ids_with(stages_dir.as_deref(), "icon.png");
            // the stage lists join the version: a pack that gains stage pictures gets new addresses
            let version = pack_version(&format!("{text}{stages:?}{icons:?}"), modified);
            v["stages"] = serde_json::to_value(&stages).ok()?;
            v["stage_icons"] = serde_json::to_value(&icons).ok()?;
            v["v"] = serde_json::Value::String(version);
            Some(Arc::from(serde_json::to_string(&v).ok()?))
        })
        .clone()
}

/// The data block a page carries when art is on: the manifest, with `<`, `>` and `&` escaped
/// so it can close no tag. Not script: the policy's hashes are unchanged.
pub fn head(state: &AppState) -> Option<String> {
    let json = manifest(state.cfg.art.as_ref()?)?;
    let json = json.replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026");
    Some(format!("<script type=\"application/json\" id=\"ab-art\">{json}</script>\n"))
}

/// `res` (a page or overlay) with art when a pack is configured: the data block before
/// `</head>` and `'self'` in its policy's `img-src`. Without a pack, `res` unchanged.
pub async fn with_art(state: &AppState, res: Response) -> Response {
    let Some(block) = head(state) else { return res };
    let (mut parts, body) = res.into_parts();
    let is_html = parts
        .headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    if !is_html || !parts.status.is_success() {
        return Response::from_parts(parts, body);
    }
    let Ok(bytes) = axum::body::to_bytes(body, 8 << 20).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let html = String::from_utf8_lossy(&bytes).replacen("</head>", &format!("{block}</head>"), 1);
    if let Some(csp) = parts.headers.get(header::CONTENT_SECURITY_POLICY).and_then(|v| v.to_str().ok()) {
        let has_self = csp
            .split(';')
            .any(|d| d.trim_start().starts_with("img-src ") && d.split_whitespace().any(|t| t == "'self'"));
        let csp = if has_self { csp.to_owned() } else { csp.replacen("img-src data:", "img-src data: 'self'", 1) };
        if let Ok(v) = HeaderValue::from_str(&csp) {
            parts.headers.insert(header::CONTENT_SECURITY_POLICY, v);
        }
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, axum::body::Body::from(html))
}

/// The page-transition wipe's silhouette and its numbers ([`crate::wipe`]).
pub const WIPE_SVG: &str = "wipe/wipe.svg";
pub const WIPE_JSON: &str = "wipe/wipe.json";

/// The policy an SVG is served under, should it be opened as a document: no script, no
/// requests, its own inline styles (its frames' animation) only.
pub const SVG_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Whether `rest` (after `/art/`) names a file of a pack: `manifest.json`, the wipe's two files,
/// `<id>/<costume>/css.png` / `stock.png`, or `stages/<id>/card.webp` / `full.webp` /
/// `icon.png`, with ids of
/// at most three digits; a move's silhouette `badges/<character|any>/<move>[-whiff|-bare|-fx].svg`
/// (catalog names only, `crate::movecards`) or a moment's `moments/<id>.svg`. Nothing else is ever read, so no path leaves the pack.
fn allowed(rest: &str) -> bool {
    if rest == "manifest.json" || rest == WIPE_SVG || rest == WIPE_JSON {
        return true;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    let num = |s: &str| !s.is_empty() && s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit());
    if parts.len() == 3 && parts[0] == "stages" {
        return num(parts[1]) && matches!(parts[2], "card.webp" | "full.webp" | "icon.png");
    }
    // move silhouettes: badges/<character or any>/<move>[-whiff|-bare|-fx].svg
    if parts.len() == 3 && parts[0] == "badges" {
        let Some(stem) = parts[2].strip_suffix(".svg") else { return false };
        let mv = ["-whiff", "-bare", "-fx"].iter().find_map(|s| stem.strip_suffix(s)).unwrap_or(stem);
        return (parts[1] == "any" || crate::movecards::is_character(parts[1])) && crate::movecards::is_move(mv);
    }
    // moment shapes: moments/<id>.svg
    if parts.len() == 2 && parts[0] == "moments" {
        return parts[1]
            .strip_suffix(".svg")
            .is_some_and(|id| !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit()));
    }
    parts.len() == 3 && num(parts[0]) && num(parts[1]) && (parts[2] == "css.png" || parts[2] == "stock.png")
}

/// A file's validator: its length and modification time, as a strong ETag.
fn etag(meta: &std::fs::Metadata) -> String {
    let nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("\"{:x}-{:x}\"", meta.len(), nanos)
}

/// Whether an `If-None-Match` header names `tag` (or is `*`).
fn none_match(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').map(str::trim).any(|t| t == "*" || t.trim_start_matches("W/") == tag))
}

/// `GET /art/{*rest}`: a picture (or the manifest) of the configured pack; 404 with no pack, for
/// any other name, or a missing file.
///
/// Every filesystem call (finding the pack's root, the file's metadata, its bytes) runs in one
/// blocking task, never on the async workers: a page asking for dozens of pictures at once from
/// a slow disk must not stall the server's other requests. With `?v=` the answer is cached for
/// good ([`ART_CACHE_PINNED`]), without it for a day ([`ART_CACHE`]); either way it carries an
/// ETag, and a request whose `If-None-Match` names it is answered 304 without reading the file.
/// The route has its own, larger rate limit (`crate::build_app`).
pub async fn serve(
    State(state): State<AppState>,
    UrlPath(rest): UrlPath<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such picture");
    // A skin's portrait (rendered by the box): its own rules, with or without a character pack.
    if rest.starts_with("skin/") {
        return crate::skins::portraits::serve_art(&state, &rest, &headers).await;
    }
    let art = state.cfg.art.clone().ok_or_else(none)?;
    if !allowed(&rest) {
        return Err(none());
    }
    let pinned = query.as_deref().is_some_and(|q| q.split('&').any(|kv| kv.starts_with("v=") && kv.len() > 2));
    let cache = if pinned { ART_CACHE_PINNED } else { ART_CACHE };
    let path = rest.clone();
    let if_none = headers.clone();
    // `None`: not modified (the tag matched); `Some`: the bytes.
    let read = tokio::task::spawn_blocking(move || -> std::io::Result<(String, Option<Vec<u8>>)> {
        let file = match path.strip_prefix("stages/") {
            Some(stage) => art.stages().ok_or(std::io::ErrorKind::NotFound)?.join(stage),
            None => art.root().join(&path),
        };
        let meta = std::fs::metadata(&file)?;
        if !meta.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let tag = etag(&meta);
        if none_match(&if_none, &tag) {
            return Ok((tag, None));
        }
        Ok((tag, Some(std::fs::read(&file)?)))
    })
    .await
    .map_err(|_| none())?
    .map_err(|_| none())?;
    let (tag, bytes) = read;
    let kind = if rest.ends_with(".png") {
        "image/png"
    } else if rest.ends_with(".webp") {
        "image/webp"
    } else if rest.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "application/json"
    };
    let head = [
        (header::CACHE_CONTROL, cache),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::ETAG, tag.as_str()),
    ];
    let mut res = match bytes {
        None => (StatusCode::NOT_MODIFIED, head).into_response(),
        Some(bytes) => (head, [(header::CONTENT_TYPE, kind)], bytes).into_response(),
    };
    if rest.ends_with(".svg") {
        res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(SVG_CSP));
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn only_pack_files_are_allowed() {
        for ok in [
            "manifest.json", "wipe/wipe.svg", "wipe/wipe.json", "0/0/css.png", "26/5/stock.png", "100/12/css.png",
            "stages/32/card.webp", "stages/2/full.webp", "stages/31/icon.png",
            "badges/fox/shine.svg", "badges/fox/shine-whiff.svg", "badges/fox/shine-bare.svg", "badges/fox/shine-fx.svg",
            "badges/any/ledgedash.svg", "badges/any/tech-whiff.svg", "badges/falcon/knee.svg", "badges/samus/missile.svg",
            "badges/ganon/dash_attack.svg", "badges/link/hookshot-bare.svg", "badges/samus/zair-fx.svg", "moments/1.svg",
            "moments/123456789012.svg",
        ] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in [
            "", "../x", "0/0/../../secret.png", "0/0/css.PNG", "0/css.png", "a/0/css.png", "0/0/0/css.png",
            "1000/0/css.png", "0//css.png", "CREDITS.txt", "/etc/passwd", "0/0/css.png/",
            "wipe/wipe.placeholder.svg", "wipe/x.svg", "wipe/../manifest.json", "wipe/wipe.svg/",
            "stages/32/card.png", "stages/32/full.png", "stages/32/icon.webp", "stages/32/icon.PNG",
            "stages/x/icon.png", "stages/32/../icon.png","stages/x/card.webp", "stages/1000/card.webp",
            "stages/32/../../secret.webp", "stages/32/card.webp/", "stages/card.webp", "stages/32/0/card.webp",
            "badges/fox/shine.png", "badges/fox/shine", "badges/fox/idle.svg", "badges/wolf/shine.svg", "badges/fox/../x.svg",
            "badges/fox/shine-whiff-fx.svg", "badges/fox/shine-glow.svg", "badges/fox/shine.svg/", "badges/shine.svg",
            "badges/fox/x/shine.svg", "badges/Fox/shine.svg", "badges/any/.svg", "badges/fox/-fx.svg",
            "moments/x.svg", "moments/.svg", "moments/1.png", "moments/1234567890123.svg", "moments/1/2.svg", "moments/../1.svg",
        ] {
            assert!(!allowed(bad), "{bad}");
        }
    }
}

/// The pack's version (the manifest's `v`), when a readable pack is configured.
pub fn version(art: &ArtConfig) -> Option<String> {
    let json = manifest(art)?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    v["v"].as_str().map(str::to_owned)
}

/// The external character ids' internal ids (the pack's folders), as `site.js`'s `INTERNAL`.
const INTERNAL: [u8; 26] = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];

/// The file of `main`'s (`[external character, costume]`) picture `kind` ("css" or "stock") in
/// the pack, chosen as `site.js`'s `art()` does: the costume played if the pack has it, else
/// costume 0, else its first. `None` without a readable pack or for an unknown character.
pub fn picture(art: &ArtConfig, main: (i64, i64), kind: &str) -> Option<PathBuf> {
    let id = *INTERNAL.get(usize::try_from(main.0).ok()?)?;
    let root = art.root();
    let json = manifest(art)?;
    let m: serde_json::Value = serde_json::from_str(&json).ok()?;
    let costumes: Vec<i64> =
        m["chars"][id.to_string()]["costumes"].as_array()?.iter().filter_map(serde_json::Value::as_i64).collect();
    let costume = if costumes.contains(&main.1) {
        main.1
    } else if costumes.contains(&0) {
        0
    } else {
        *costumes.first()?
    };
    let file = if kind == "css" { "css.png" } else { "stock.png" };
    Some(root.join(id.to_string()).join(costume.to_string()).join(file))
}
