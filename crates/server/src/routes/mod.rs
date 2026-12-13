//! HTTP routes.

use std::fmt::Display;

use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::state::AppState;

mod account;
mod admin;
mod admin_web;
mod channel;
mod download;
mod events;
mod guesses;
mod home;
pub(crate) mod hooks;
mod links;
mod live;
mod me;
mod models;
mod not_found;
pub(crate) mod overlay;
mod players;
mod quarantine;
mod results;
mod setflow;
mod sets;
pub(crate) mod pack_assets;
pub(crate) mod packs;
mod site;
mod stream;
mod verify_jobs;
pub(crate) mod view;

pub use view::{assembled_overlays, assembled_pages};
pub(crate) use view::without_legal_links;
pub(crate) use not_found::html_not_found;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(view::home))
        .route("/v1/home", get(home::home))
        .route("/events/{id}", get(view::event))
        .route("/stream", get(view::stream))
        .route("/schedule", get(view::schedule))
        .route("/history", get(view::history))
        .route("/download", get(download::page))
        .route("/download/releases.json", get(download::releases))
        .route("/download/files/{name}", get(download::file))
        .route("/download/{channel}/latest.json", get(download::latest))
        .route("/privacy", get(view::privacy))
        .route("/terms", get(view::terms))
        .route("/players", get(view::players))
        .route("/players/{tag}", get(view::player))
        .route("/assets/fonts/{file}", get(view::font))
        .route("/moonwalk", get(view::moonwalk))
        .route("/models/{file}", get(models::file))
        // The same bytes as /assets/stats_engine.wasm, for tabs and pages cached before the fold.
        .route("/assets/moonwalk.wasm", get(view::stats_engine_wasm).layer(wasm_compression()))
        .route("/l/", get(links::twin))
        .route("/l/{*rest}", get(links::twin))
        .route("/assets/stats_engine.wasm", get(view::stats_engine_wasm).layer(wasm_compression()))
        .route("/v1/stream", get(stream::stream))
        .route("/v1/stream/live", get(stream::live))
        .route("/v1/players", post(players::register))
        .route("/v1/players/slippi", post(players::set_slippi_code))
        .route("/v1/events", get(events::list))
        .route("/v1/events/{id}", get(events::view))
        .route("/v1/history", get(results::history))
        .route("/v1/players", get(results::players))
        .route("/v1/players/{tag}", get(results::player))
        .route("/v1/events/{id}/entrants", post(events::signup))
        .route("/v1/events/{id}/signup", get(events::web_signup_status).post(events::web_signup).delete(events::web_withdraw))
        .route("/v1/events/{id}/checkin", post(events::web_checkin))
        .route("/v1/admin/events", post(admin::create_event))
        .route("/v1/admin/events/{id}/start", post(admin::start_event))
        .route("/v1/admin/events/{id}/schedule", post(admin::schedule))
        .route(
            "/v1/admin/events/{id}/entrants/{tag}",
            delete(admin::remove_entrant),
        )
        .route("/v1/admin/invites", post(admin::create_invite))
        .route("/v1/live", get(live::list))
        .route("/v1/live/stats", get(live::stats_list))
        .route("/v1/live/{event}/{set}/stats", get(live::stats))
        .route("/v1/live/{event}/{set}", get(live::watch))
        .route("/live/{event}/{set}", get(view::live))
        .route("/v1/sets/{event}/{set}/games/{n}/live", get(live::ingest))
        .route("/v1/me/next", get(sets::next))
        .route("/v1/sets/{event}/{set}/room", post(sets::room))
        .route("/v1/sets/{event}/{set}/no-show", post(sets::no_show))
        .route(
            "/v1/sets/{event}/{set}/games/{n}/replay",
            post(sets::upload),
        )
        .route("/v1/admin/queue", get(admin::queue))
        .route("/v1/admin/queue/{id}/resolve", post(admin::resolve))
        .route("/v1/admin/players/{old_key}/rekey", post(admin::rekey))
        .route("/v1/admin/test-data/seed", post(admin::seed_test_data))
        .route("/v1/admin/test-data/remove", post(admin::remove_test_data))
        .route("/v1/admin/moments/export", get(crate::moments::export_route))
        .route("/v1/admin/moments/{id}/svg", post(crate::moments::import_route))
        .route("/v1/admin/clips/keys", post(crate::clips::add_key_route))
        .route("/v1/admin/clips/keys/{id}", delete(crate::clips::revoke_key_route))
        .route("/v1/admin/clips/backfill", post(crate::clips::backfill_route))
        .route("/v1/admin/clips/workers", get(crate::clips::workers_route))
        .route("/v1/admin/skins/seed", post(crate::skins::seed::seed_route))
        .route("/v1/quarantine", get(quarantine::list))
        .route("/v1/quarantine/{id}/replay/{slot}", get(quarantine::replay))
        .route("/v1/verify/claim", post(verify_jobs::claim))
        .route("/v1/verify/jobs/{id}/replay", get(verify_jobs::replay))
        .route("/v1/verify/jobs/{id}/result", post(verify_jobs::result))
        .merge(account::router())
        .merge(admin_web::router())
        .merge(guesses::router())
        .merge(hooks::router())
        .merge(me::router())
        .merge(setflow::router())
        .merge(site::router())
        .merge(crate::ladder::routes::router())
        .merge(channel::router())
        .merge(crate::ladder::upload::router())
        .merge(packs::router())
        .merge(crate::ladder::relay::router())
        .merge(crate::clips::router())
        .merge(crate::highlights::routes::router())
        .merge(crate::skins::routes::router())
        .merge(crate::skins::admin::router())
        .merge(crate::skins::portraits::router())
        .merge(crate::card_view::router())
        .merge(crate::corpus::routes::router())
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
}

/// gzip or brotli for the wasm routes alone, when the browser asks (the pages stay as they are).
pub(crate) fn wasm_compression() -> tower_http::compression::CompressionLayer {
    tower_http::compression::CompressionLayer::new()
}

async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such route")
}

async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method not allowed on this route",
    )
}

/// Longest plain-text error body carried over into the JSON one.
const MAX_PLAIN_ERROR_BYTES: usize = 1024;

/// Marks an error response that is a page meant for a person (the `/l/` twin's `Unsupported
/// link`), so [`json_errors`] passes it through. Nothing else sets it: any other error, HTML or
/// not, becomes JSON.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HtmlErrorPage;

/// Gives every error response the `{"error": "..."}` JSON body: one from a handler already
/// has it; one from elsewhere (an extractor rejection, the rate limiter) gets its text, or
/// the status's name when it has none. Only a response marked [`HtmlErrorPage`] keeps its
/// HTML.
pub(crate) async fn json_errors(res: Response) -> Response {
    let is_json = res
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"application/json"));
    let is_page = res.extensions().get::<HtmlErrorPage>().is_some();
    if !(res.status().is_client_error() || res.status().is_server_error()) || is_json || is_page {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let text = axum::body::to_bytes(body, MAX_PLAIN_ERROR_BYTES)
        .await
        .ok()
        .and_then(|b| String::from_utf8(b.to_vec()).ok())
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            parts
                .status
                .canonical_reason()
                .unwrap_or("error")
                .to_lowercase()
        });
    let body = json!({ "error": text }).to_string();
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    Response::from_parts(parts, Body::from(body))
}

/// Longest engine build string a client may send (`engine_build`, `x-ab-build`).
pub(crate) const MAX_BUILD_CHARS: usize = 64;
/// Longest event name.
pub(crate) const MAX_EVENT_NAME_CHARS: usize = 80;
/// Longest event description.
pub(crate) const MAX_EVENT_DESCRIPTION_CHARS: usize = 280;
/// Latest event start time (`starts_at`), unix seconds: the year 2100.
pub(crate) const MAX_STARTS_AT: i64 = 4_102_444_800;

/// An error response: a status code and a JSON body of the form `{"error": "...", ...}`.
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub Value);

impl ApiError {
    /// A `{"error": msg}` body.
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        ApiError(status, json!({ "error": msg.into() }))
    }

    /// A `{"error": msg, "code": code}` body: `code` is stable, for a page to show its own
    /// label instead of the message.
    pub fn coded(status: StatusCode, code: &str, msg: impl Into<String>) -> Self {
        ApiError(status, json!({ "error": msg.into(), "code": code }))
    }

    /// The body with one more field (e.g. the time a refusal lasts until).
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        if let Some(body) = self.1.as_object_mut() {
            body.insert(key.to_owned(), value.into());
        }
        self
    }

    /// Logs the cause; the client only sees a generic 500.
    pub fn internal(e: impl Display) -> Self {
        tracing::error!(error = %crate::logging::detail(e), "internal error");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::internal(format_args!("database error: {e}"))
    }
}

/// 400 unless `value` is at most `max_chars` characters with nothing unprintable in it (no
/// control characters, no line or paragraph separators): text that is stored and logged.
pub(crate) fn check_text(field: &str, value: &str, max_chars: usize) -> Result<(), ApiError> {
    if crate::logging::is_printable_within(value, max_chars) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("{field} must be at most {max_chars} printable characters"),
        ))
    }
}

/// 400 unless an event's schedule fields are in range: `starts_at` in `0..=MAX_STARTS_AT`,
/// `description` at most [`MAX_EVENT_DESCRIPTION_CHARS`] printable characters. Returns the
/// description to store: `None` for an empty or all-whitespace one.
pub(super) fn check_schedule(
    starts_at: Option<i64>,
    description: Option<String>,
) -> Result<Option<String>, ApiError> {
    if let Some(t) = starts_at {
        if !(0..=MAX_STARTS_AT).contains(&t) {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                format!("starts_at must be unix seconds from 0 to {MAX_STARTS_AT}"),
            ));
        }
    }
    match description {
        Some(d) => {
            check_text("description", &d, MAX_EVENT_DESCRIPTION_CHARS)?;
            Ok((!d.trim().is_empty()).then_some(d))
        }
        None => Ok(None),
    }
}

/// Parses a JSON request body; failure is a 400.
fn parse_body<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("invalid request body: {e}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(status: StatusCode) -> Response {
        (status, axum::response::Html("<p>gone</p>")).into_response()
    }

    async fn body(res: Response) -> String {
        String::from_utf8(axum::body::to_bytes(res.into_body(), 4096).await.unwrap().to_vec()).unwrap()
    }

    /// An HTML error from anywhere but the `/l/` twin still becomes JSON.
    #[tokio::test]
    async fn unmarked_html_error_becomes_json() {
        let res = json_errors(html(StatusCode::NOT_FOUND)).await;
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(body(res).await, r#"{"error":"<p>gone</p>"}"#);
    }

    /// The twin's marked page keeps its HTML.
    #[tokio::test]
    async fn marked_html_error_page_passes() {
        let mut res = html(StatusCode::NOT_FOUND);
        res.extensions_mut().insert(HtmlErrorPage);
        let res = json_errors(res).await;
        assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        assert_eq!(body(res).await, "<p>gone</p>");
    }
}
