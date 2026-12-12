//! Highlight routes (spec "Visibility and curation"; `docs/api.md` section 10): the clip files
//! by share link and for the lists, and the JSON. Every route answers 404 without `[ladder]`.
//!
//! Media is `Cache-Control: private, no-cache` with `ETag` the sha and `Vary: Cookie`, and the
//! visibility check runs before anything else, conditional requests included: a clip hidden, or a
//! setting turned Off, is 404 at the next request, never a 304 from a cache's old copy. A 404 is
//! `no-store`.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{clip_json, is_share_id, list, load, may, Clip, Media, Use};
use crate::identity::WebUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Cache rule of every highlight file.
const MEDIA_CACHE: &str = "private, no-cache";

fn none() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such clip")
}

/// `<share id>.<ext>` of a file address → `(share id, ext)`.
fn split(file: &str) -> Option<(&str, &str)> {
    let (id, ext) = file.rsplit_once('.')?;
    (is_share_id(id) && matches!(ext, "mp4" | "jpg")).then_some((id, ext))
}

/// The clip named by `file` when `viewer` may see it for one of `uses`.
async fn clip_for(state: &AppState, share: &str, uses: &[Use], viewer: Option<i64>) -> Result<Clip, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(none());
    }
    let mut conn = state.db.acquire().await?;
    let c = load(&mut conn, share).await?.ok_or_else(none)?;
    if uses.iter().any(|u| may(&c, *u, viewer)) {
        Ok(c)
    } else {
        Err(none())
    }
}

/// Serves `file` (`<share>.mp4` or `<share>.jpg`) of a clip `viewer` may see for one of `uses`.
pub(crate) async fn serve(
    state: &AppState,
    file: &str,
    uses: &[Use],
    viewer: Option<i64>,
    get: bool,
    headers: &HeaderMap,
    download: bool,
) -> Result<Response, ApiError> {
    let (share, ext) = split(file).ok_or_else(none)?;
    let c = clip_for(state, share, uses, viewer).await?;
    let job = c.job_id.ok_or_else(none)?;
    let (name, sha) = match ext {
        "mp4" => (c.file.clone().ok_or_else(none)?, c.sha256.clone()),
        _ => (c.poster.clone().ok_or_else(none)?, None),
    };
    let mut res =
        crate::clips::serve_file(state, &name, &format!("{job}-"), sha.as_deref(), MEDIA_CACHE, get, headers).await?;
    // The share link's files are what unfurls play (`og:video`, `twitter:player:stream`,
    // `og:image`), loaded by other sites; the list's files stay same-origin.
    if uses.contains(&Use::Share) {
        res.headers_mut()
            .insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    }
    if download && ext == "mp4" {
        let v = HeaderValue::from_str(&format!("attachment; filename=\"melee-rs-{share}.mp4\""))
            .map_err(ApiError::internal)?;
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// Every highlight answer: `Vary: Cookie`; an error is `no-store`.
pub(crate) fn finish(r: Result<Response, ApiError>) -> Response {
    let mut res = r.unwrap_or_else(|e| {
        let mut res = e.into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res
    });
    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Cookie"));
    res
}

#[derive(Deserialize, Default)]
struct FileQuery {
    download: Option<String>,
}

/// `GET /clips/{share}.mp4` (`?download=1`: `Content-Disposition: attachment`) and
/// `GET /clips/{share}.jpg` (the poster): the share link's files, under [`Use::Share`] (the set's
/// two players pass the use check).
async fn share_file_route(
    State(state): State<AppState>,
    file: Result<Path<String>, PathRejection>,
    q: Result<Query<FileQuery>, axum::extract::rejection::QueryRejection>,
    user: Result<WebUser, ApiError>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let file = file.map(|Path(f)| f).unwrap_or_default();
    let download = q.ok().and_then(|Query(q)| q.download).is_some_and(|d| d == "1");
    let viewer = user.ok().map(|u| u.account_id);
    finish(serve(&state, &file, &[Use::Share], viewer, method == Method::GET, &headers, download).await)
}

/// `GET /highlights/media/{share}.mp4` and `.jpg`: what the Highlights page and the featured strips
/// play, under [`Use::List`] or [`Use::Feature`].
async fn media_route(
    State(state): State<AppState>,
    file: Result<Path<String>, PathRejection>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let file = file.map(|Path(f)| f).unwrap_or_default();
    finish(serve(&state, &file, &[Use::List, Use::Feature], None, method == Method::GET, &headers, false).await)
}

#[derive(Deserialize)]
struct ListQuery {
    player: Option<i64>,
    #[serde(rename = "char")]
    character: Option<i64>,
    before: Option<i64>,
}

/// `GET /v1/highlights?player=&char=&before=` → `{"clips": [ClipJson], "next": id|null}`: 30 per
/// page, newest first, [`Use::List`].
async fn list_route(State(state): State<AppState>, q: Result<Query<ListQuery>, axum::extract::rejection::QueryRejection>) -> Response {
    let r = async {
        if state.cfg.ladder.is_none() {
            return Err(none());
        }
        let Query(q) = q.map_err(|_| ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", "bad query"))?;
        let mut conn = state.db.acquire().await?;
        let (clips, next) = list(&mut conn, q.player, q.character, q.before).await?;
        Ok(Json(json!({ "clips": clips, "next": next })).into_response())
    }
    .await;
    let mut res = finish(r);
    if res.status() == StatusCode::OK {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

#[derive(Deserialize)]
struct FeaturedQuery {
    player: Option<i64>,
}

/// `GET /v1/highlights/featured?player=` → `{"clips": [ClipJson]}`: the featured strip
/// ([`super::featured`]), media from `/highlights/media/`.
async fn featured_route(
    State(state): State<AppState>,
    q: Result<Query<FeaturedQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let r = async {
        if state.cfg.ladder.is_none() {
            return Err(none());
        }
        let Query(q) = q.map_err(|_| ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", "bad query"))?;
        let mut conn = state.db.acquire().await?;
        let clips = super::featured(&mut conn, q.player).await?;
        Ok(Json(json!({ "clips": clips })).into_response())
    }
    .await;
    let mut res = finish(r);
    if res.status() == StatusCode::OK {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

/// `GET /v1/highlights/{share}` → one ClipJson under [`Use::Share`] (the set's players pass the use
/// check), its media the share link's.
async fn one_route(
    State(state): State<AppState>,
    share: Result<Path<String>, PathRejection>,
    user: Result<WebUser, ApiError>,
) -> Response {
    let r = async {
        let Path(share) = share.map_err(|_| none())?;
        if !is_share_id(&share) {
            return Err(none());
        }
        let c = clip_for(&state, &share, &[Use::Share], user.ok().map(|u| u.account_id)).await?;
        let mut conn = state.db.acquire().await?;
        let v: Value = clip_json(&mut conn, &c, Media::Share).await?;
        Ok(Json(v).into_response())
    }
    .await;
    let mut res = finish(r);
    if res.status() == StatusCode::OK {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    }
    res
}

/// `GET /highlights`: the Highlights page (404 without `[ladder]`).
async fn grid_page(State(state): State<AppState>) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(none());
    }
    Ok(crate::art::with_art(&state, crate::routes::view::media_page("highlights", "")).await)
}

/// The share page's head: an `og:video` / `twitter:player` card for clip `c` on `site`.
async fn head_tags(state: &AppState, c: &Clip, site: &str) -> Result<String, ApiError> {
    let site = site.trim_end_matches('/');
    let host = site.split_once("://").map_or(site, |(_, h)| h);
    let mut conn = state.db.acquire().await?;
    let a = crate::ladder::display_name(&mut conn, c.a).await?;
    let b = crate::ladder::display_name(&mut conn, c.b).await?;
    let s = &c.share_id;
    let title = format!("{a} vs {b}");
    let url = format!("{site}/highlights/{s}");
    let video = format!("{site}/clips/{s}.mp4");
    let player = format!("{site}/highlights/{s}/embed");
    let image = c.poster.as_ref().map(|_| format!("{site}/clips/{s}.jpg"));
    let mut tags: Vec<(&str, &str, &str)> = vec![
        ("property", "og:type", "video.other"),
        ("property", "og:site_name", host),
        ("property", "og:title", &title),
        ("property", "og:url", &url),
        ("property", "og:video", &video),
        ("property", "og:video:secure_url", &video),
        ("property", "og:video:type", "video/mp4"),
        ("property", "og:video:width", "1920"),
        ("property", "og:video:height", "1080"),
    ];
    if let Some(img) = &image {
        tags.push(("property", "og:image", img));
    }
    tags.extend([
        ("name", "twitter:card", "player"),
        ("name", "twitter:title", title.as_str()),
        ("name", "twitter:player", player.as_str()),
        ("name", "twitter:player:width", "1920"),
        ("name", "twitter:player:height", "1080"),
        ("name", "twitter:player:stream", video.as_str()),
        ("name", "twitter:player:stream:content_type", "video/mp4"),
    ]);
    if let Some(img) = &image {
        tags.push(("name", "twitter:image", img));
    }
    Ok(crate::routes::view::meta_tags(&tags))
}

/// Answers for one person (the use check may let a set player through), never indexed.
fn personal(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res
}

/// `GET /highlights/{share_id}`: the share page with its video card, under [`Use::Share`] (the
/// set's players pass); 404 otherwise.
async fn share_page(
    State(state): State<AppState>,
    share: Result<Path<String>, PathRejection>,
    user: Result<WebUser, ApiError>,
) -> Response {
    let r = async {
        let Path(share) = share.map_err(|_| none())?;
        if !is_share_id(&share) {
            return Err(none());
        }
        let c = clip_for(&state, &share, &[Use::Share], user.ok().map(|u| u.account_id)).await?;
        let site = state.cfg.ladder.as_ref().map(|l| l.site.clone()).unwrap_or_default();
        let head = head_tags(&state, &c, &site).await?;
        let page = crate::routes::view::media_page("highlight", &head);
        Ok(personal(crate::art::with_art(&state, page).await))
    }
    .await;
    finish(r)
}

/// `GET /highlights/{share_id}/embed`: the bare player X frames, under the same rule.
async fn embed_page(
    State(state): State<AppState>,
    share: Result<Path<String>, PathRejection>,
    user: Result<WebUser, ApiError>,
) -> Response {
    let r = async {
        let Path(share) = share.map_err(|_| none())?;
        if !is_share_id(&share) {
            return Err(none());
        }
        clip_for(&state, &share, &[Use::Share], user.ok().map(|u| u.account_id)).await?;
        Ok(personal(crate::routes::view::highlight_embed()))
    }
    .await;
    finish(r)
}

/// The highlight routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/highlights", get(grid_page))
        .route("/highlights/{share}", get(share_page))
        .route("/highlights/{share}/embed", get(embed_page))
        .route("/clips/{file}", get(share_file_route))
        .route("/highlights/media/{file}", get(media_route))
        .route("/v1/highlights", get(list_route))
        .route("/v1/highlights/featured", get(featured_route))
        .route("/v1/highlights/{share}", get(one_route))
        .merge(super::player::router())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_addresses_are_a_share_id_and_mp4_or_jpg() {
        let s = "0123456789abcdef0123456789abcdef";
        assert_eq!(split(&format!("{s}.mp4")), Some((s, "mp4")));
        assert_eq!(split(&format!("{s}.jpg")), Some((s, "jpg")));
        for bad in [format!("{s}.png"), format!("{s}"), "x.mp4".to_owned(), format!("{}.mp4", s.to_uppercase())] {
            assert_eq!(split(&bad), None, "{bad}");
        }
    }
}
