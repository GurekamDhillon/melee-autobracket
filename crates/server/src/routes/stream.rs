//! `GET /v1/stream`: where the live stream is, for the stream page and the landing page; and
//! `GET /v1/stream/live`: whether the stream page is on air, for the top bar's LIVE pill.

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use proto::StreamInfo;
use serde_json::json;

use super::ApiError;
use crate::state::AppState;

/// The configured `stream_url` as it is, or `{"url": null}`. The page it reaches may frame
/// only this URL's origin (its CSP says so); the URL itself never appears in any page's HTML.
pub async fn stream(State(state): State<AppState>) -> Json<StreamInfo> {
    Json(StreamInfo {
        url: state.cfg.stream_url.clone(),
    })
}

/// How long a browser (or a cache in front) may keep the on-air answer: pages ask at most
/// once a minute, so a set going live shows within about a minute and a half.
const LIVE_CACHE: &str = "public, max-age=30";

/// `{"live": bool}`: on air as the stream page says it (`stream.js`): a stream is configured
/// and a running event has a set ready to play. One indexed EXISTS, cached for 30 s.
pub async fn live(State(state): State<AppState>) -> Result<Response, ApiError> {
    let live = state.cfg.stream_url.is_some() && sets_live(&state).await?;
    Ok(([(header::CACHE_CONTROL, LIVE_CACHE)], Json(json!({ "live": live }))).into_response())
}

async fn sets_live(state: &AppState) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM sets s JOIN events e ON e.id = s.event_id
                        WHERE s.state = 'ready' AND e.state = 'running')",
    )
    .fetch_one(&state.db)
    .await
}
