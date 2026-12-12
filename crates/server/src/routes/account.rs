//! The signed-in account's settings: `GET`/`POST /account/api/settings`, and the page that
//! edits them (`/account`, the top bar's Settings). Without `[identity]`: 404.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::identity::WebUser;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/account", get(page))
        .route("/account/", get(page))
        .route("/account/api/settings", get(settings).post(set_settings))
}

/// `GET /account`: the settings page; 404 on a server without sign-in.
async fn page(State(state): State<AppState>) -> Result<Response, ApiError> {
    if state.cfg.identity.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    Ok(crate::routes::view::page("account"))
}

/// The account's settings, one per use of the player's data (never one master switch), all on by
/// default. The API's keys are the `accounts` column names:
/// - `recaps_public`: the account's set recaps are public. Off hides them from everyone but the
///   two players of each set.
/// - `card_in_packs`: the account's cards (and cards that show it, such as a moment) may go into
///   other accounts' packs (`crate::packs::may_pack`).
async fn settings(State(state): State<AppState>, user: WebUser) -> Result<Json<Value>, ApiError> {
    let row: (i64, i64) = sqlx::query_as("SELECT recaps_public, card_in_packs FROM accounts WHERE id = ?")
        .bind(user.account_id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({"recaps_public": row.0 != 0, "card_in_packs": row.1 != 0})))
}

/// `POST`: any of the settings, each saved as given; the others are left as they are. Unknown
/// keys or none: 400.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsReq {
    recaps_public: Option<bool>,
    card_in_packs: Option<bool>,
}

async fn set_settings(
    State(state): State<AppState>,
    user: WebUser,
    body: Result<Json<SettingsReq>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Ok(Json(req)) = body else {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "unknown or malformed settings"));
    };
    if [req.recaps_public, req.card_in_packs].iter().all(Option::is_none) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "no setting given"));
    }
    // One statement; a setting not given keeps its value.
    sqlx::query(
        "UPDATE accounts SET recaps_public = COALESCE(?, recaps_public), card_in_packs = COALESCE(?, card_in_packs)
         WHERE id = ?",
    )
    .bind(req.recaps_public.map(i64::from))
    .bind(req.card_in_packs.map(i64::from))
    .bind(user.account_id)
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
