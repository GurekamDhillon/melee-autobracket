//! The signed-in account's settings: `GET`/`POST /account/api/settings`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::identity::WebUser;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/account/api/settings", get(settings).post(set_settings))
}

/// `recaps_public`: whether the account's set recaps are public (the default). Off hides them
/// from everyone but the two players of each set.
async fn settings(State(state): State<AppState>, user: WebUser) -> Result<Json<Value>, ApiError> {
    let on: i64 = sqlx::query_scalar("SELECT recaps_public FROM accounts WHERE id = ?")
        .bind(user.account_id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({"recaps_public": on != 0})))
}

#[derive(Deserialize)]
struct SettingsReq {
    recaps_public: bool,
}

async fn set_settings(
    State(state): State<AppState>,
    user: WebUser,
    Json(req): Json<SettingsReq>,
) -> Result<StatusCode, ApiError> {
    sqlx::query("UPDATE accounts SET recaps_public = ? WHERE id = ?")
        .bind(req.recaps_public as i64)
        .bind(user.account_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
