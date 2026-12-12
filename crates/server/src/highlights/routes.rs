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
async fn serve(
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
    if download && ext == "mp4" {
        let v = HeaderValue::from_str(&format!("attachment; filename=\"melee-rs-{share}.mp4\""))
            .map_err(ApiError::internal)?;
        res.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// Every highlight answer: `Vary: Cookie`; an error is `no-store`.
fn finish(r: Result<Response, ApiError>) -> Response {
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

/// The highlight routes.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/clips/{file}", get(share_file_route))
        .route("/highlights/media/{file}", get(media_route))
        .route("/v1/highlights", get(list_route))
        .route("/v1/highlights/{share}", get(one_route))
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
