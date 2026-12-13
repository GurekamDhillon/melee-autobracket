//! The signed-in account's settings: `GET`/`POST /account/api/settings`, and the page that
//! edits them (`/account`, the top bar's Settings). Without `[identity]`: 404.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Map, Value};
use sqlx::Row;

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

/// The account's settings, one per use of the player's games (never one master switch), all On
/// by default. The API's keys are the `accounts` column names:
/// - `recaps_public`: the account's set recaps are public. Off hides them from everyone but the
///   two players of each set.
/// - `hl_list`, `hl_share`, `hl_feature`, `hl_twitch`: highlights of the account's games on the
///   Highlights page, by share link, featured on the site, on the Twitch idle loop. A clip shows
///   both players, so a use needs both players' setting ([`crate::highlights::visible`]).
/// - `hl_opp_clip`: the opponent may clip a moment of a game against this account.
/// - `card_in_packs`: the account's cards (and cards that show it, such as a moment) may go into
///   other accounts' packs (`crate::packs::may_pack`).
/// - `live_onair`: the account's sets may go on the stream.
/// - `skin_public` ("Public skin"): the account's own skin may show on public surfaces
///   (the site, the stream, clips, Highlights; `crate::skins::rules`). Its own setting, **Off by
///   default** (every other key is On), and it does not change what an opponent sees in game.
/// - `save_replays` ("Save my replays"): the account's replays may join the collection used to
///   improve rankings and highlights, from every source (Moonwalk uploads, ladder and bracket
///   replays; `crate::corpus`). The game's settings row reads and writes it through
///   `/ladder/api/me/save-replays`.
pub const SETTINGS: [&str; 10] = [
    "recaps_public",
    "card_in_packs",
    "hl_list",
    "hl_share",
    "hl_feature",
    "hl_twitch",
    "hl_opp_clip",
    "live_onair",
    "skin_public",
    "save_replays",
];

/// `GET /account/api/settings` → every [`SETTINGS`] key as a boolean.
async fn settings(State(state): State<AppState>, user: WebUser) -> Result<axum::response::Response, ApiError> {
    let sql = format!("SELECT {} FROM accounts WHERE id = ?", SETTINGS.join(", "));
    let row = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(user.account_id).fetch_one(&state.db).await?;
    let mut out = Map::new();
    for (i, key) in SETTINGS.iter().enumerate() {
        let on: i64 = row.try_get(i)?;
        out.insert((*key).to_owned(), Value::Bool(on != 0));
    }
    // A personal answer: never stored by a cache, and it varies with the session.
    Ok(super::overlay::private_json(Value::Object(out), true))
}

/// `POST /account/api/settings`: any of the [`SETTINGS`] keys, each a boolean, saved in one
/// statement; a key not given keeps its value. 204. An unknown key, a value that is not a
/// boolean, or no key at all: 400.
async fn set_settings(
    State(state): State<AppState>,
    user: WebUser,
    body: Result<Json<Map<String, Value>>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let bad = |msg: &str| ApiError::coded(StatusCode::BAD_REQUEST, "bad_settings", msg);
    let Ok(Json(req)) = body else {
        return Err(bad("malformed settings"));
    };
    if req.is_empty() {
        return Err(bad("no setting given"));
    }
    let mut given: [Option<bool>; SETTINGS.len()] = [None; SETTINGS.len()];
    for (key, value) in &req {
        let i = SETTINGS.iter().position(|k| k == key).ok_or_else(|| bad("unknown setting"))?;
        given[i] = Some(value.as_bool().ok_or_else(|| bad("a setting is true or false"))?);
    }
    // One statement; a setting not given keeps its value. Column names come from SETTINGS.
    let sets: Vec<String> = SETTINGS.iter().map(|k| format!("{k} = COALESCE(?, {k})")).collect();
    let sql = format!("UPDATE accounts SET {} WHERE id = ?", sets.join(", "));
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for g in given {
        q = q.bind(g.map(i64::from));
    }
    let mut tx = crate::db::begin_write(&state.db).await?;
    q.bind(user.account_id).execute(&mut *tx).await?;
    if req.get("skin_public").and_then(Value::as_bool) == Some(false) {
        crate::clips::revoke_skins(&mut tx, Some(user.account_id), None, crate::db::now_unix()).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
