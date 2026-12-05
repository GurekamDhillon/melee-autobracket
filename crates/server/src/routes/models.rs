//! `GET /models/{file}`: the approved site models, for the pages' worker.

use axum::extract::{Path, RawQuery, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use super::ApiError;
use crate::state::AppState;

/// 200 with the file's bytes, cached for good, when `file` is one of
/// [`crate::models::FILES`], loaded and approved (or local dev), and the query's `v` is its
/// id. 404 otherwise, so a stale or unknown address never serves other bytes.
pub async fn file(
    State(state): State<AppState>,
    Path(file): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let not_found = || ApiError::new(StatusCode::NOT_FOUND, "no such model");
    let served = state.models.servable(&file).ok_or_else(not_found)?;
    let pinned = query
        .as_deref()
        .is_some_and(|q| q.split('&').any(|kv| kv.strip_prefix("v=") == Some(served.id.as_str())));
    if !pinned {
        return Err(not_found());
    }
    let ctype = if served.json { "application/json" } else { "application/octet-stream" };
    Ok((
        [
            (header::CONTENT_TYPE, ctype),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        served.bytes.as_ref().clone(),
    )
        .into_response())
}
