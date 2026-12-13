//! `POST /v1/corpus/keys` and `POST /v1/corpus/games` (see [`super`]).
//!
//! `keys`: `{keys: [hex]}` (at most [`MAX_KEYS`]) → `{have: [...], full, upload}`; `upload` is
//! false for a signed-in player whose "Save my replays" is off. `games`: the raw `.slp` as the
//! body (at most [`MAX_GAME_BYTES`]) with its key in `x-corpus-key` → 201 `stored`, 200
//! `known`, 503 `full`, 400 `filter`/`key_mismatch`/`bad_key`, 403 `opted_out` (the sender's
//! account, or either player's by connect code), 429 `rate`.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Corpus, Who, MAX_GAME_BYTES, MAX_KEYS};
use crate::db::now_unix;
use crate::identity::LadderUser;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/corpus/keys", post(keys))
        .route("/v1/corpus/games", post(games).layer(DefaultBodyLimit::max(MAX_GAME_BYTES)))
        .route("/ladder/api/me/save-replays", axum::routing::get(get_save).post(set_save))
        .route("/ladder/api/me/corpus", axum::routing::delete(forget))
}

/// `GET /ladder/api/me/save-replays` → `{"save_replays": bool}`: the account's "Save my
/// replays", for the game's settings row (bearer token) or the web session.
async fn get_save(State(state): State<AppState>, user: LadderUser) -> Result<axum::response::Response, ApiError> {
    let mut conn = state.db.acquire().await.map_err(ApiError::internal)?;
    let on = super::saves_replays(&mut conn, user.0.account_id).await.map_err(ApiError::internal)?;
    Ok(crate::routes::overlay::private_json(json!({ "save_replays": on }), true))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    save_replays: bool,
}

/// `POST /ladder/api/me/save-replays` `{"save_replays": bool}` → 204. The same column as the
/// account page's row.
async fn set_save(
    State(state): State<AppState>,
    user: LadderUser,
    body: Result<Json<SaveBody>, axum::extract::rejection::JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Ok(Json(b)) = body else {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "bad_settings", "save_replays is true or false"));
    };
    sqlx::query("UPDATE accounts SET save_replays = ? WHERE id = ?")
        .bind(i64::from(b.save_replays))
        .bind(user.0.account_id)
        .execute(&state.db)
        .await
        .map_err(ApiError::internal)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /ladder/api/me/corpus` → `{released, deleted}`: deletion on request (review M3). The
/// caller's ownership of its uploaded games goes; a game no one else uploaded signed in is
/// deleted, row and file.
async fn forget(State(state): State<AppState>, user: LadderUser) -> Result<Json<Value>, ApiError> {
    let c = corpus(&state)?;
    let (released, deleted) = c.store.forget(user.0.account_id).await.map_err(ApiError::internal)?;
    Ok(Json(json!({ "released": released, "deleted": deleted })))
}

/// The signed-in account when the request carries a session or a bearer token; `None` when it
/// carries neither (or the site has no sign-in). A credential that fails is refused, never
/// treated as signed out.
pub struct MaybeUser(pub Option<i64>);

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        if state.cfg.identity.is_none() {
            return Ok(MaybeUser(None));
        }
        match LadderUser::from_request_parts(parts, state).await {
            Ok(u) => Ok(MaybeUser(Some(u.0.account_id))),
            Err(e) if e.0 == StatusCode::UNAUTHORIZED && !parts.headers.contains_key("authorization") => {
                Ok(MaybeUser(None))
            }
            Err(e) => Err(e),
        }
    }
}

fn corpus(state: &AppState) -> Result<&Corpus, ApiError> {
    state.corpus.as_deref().ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such route"))
}

fn coded(status: StatusCode, code: &str) -> ApiError {
    ApiError::coded(status, code, code.replace('_', " "))
}

fn is_key(k: &str) -> bool {
    k.len() == 64 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

async fn allowed(state: &AppState, user: Option<i64>) -> Result<bool, ApiError> {
    let Some(a) = user else { return Ok(true) };
    let mut conn = state.db.acquire().await.map_err(ApiError::internal)?;
    super::saves_replays(&mut conn, a).await.map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct KeysBody {
    keys: Vec<String>,
}

async fn keys(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    MaybeUser(user): MaybeUser,
    Json(body): Json<KeysBody>,
) -> Result<Json<Value>, ApiError> {
    let c = corpus(&state)?;
    let ip = crate::net::rate_key(crate::net::client_ip(peer.ip(), &headers, &state.trusted));
    if !c.key_check(ip, now_unix()) {
        return Err(coded(StatusCode::TOO_MANY_REQUESTS, "rate"));
    }
    if body.keys.len() > MAX_KEYS || !body.keys.iter().all(|k| is_key(k)) {
        return Err(coded(StatusCode::BAD_REQUEST, "bad_key"));
    }
    let upload = allowed(&state, user).await?;
    let have = c.store.has(&body.keys).await.map_err(ApiError::internal)?;
    let full = c.store.full().await.map_err(ApiError::internal)?;
    Ok(Json(json!({ "have": have, "full": full, "upload": upload })))
}

/// The coarse skill bucket of a signed-in uploader: the latest season rating, in steps of 250.
async fn bucket(state: &AppState, user: Option<i64>) -> String {
    let Some(a) = user else { return "unknown".into() };
    let r: Option<f64> = sqlx::query_scalar(
        "SELECT rating FROM ladder_ratings WHERE account_id = ? ORDER BY season_id DESC LIMIT 1",
    )
    .bind(a)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    match r {
        Some(r) if r.is_finite() && r >= 0.0 => format!("r{}", (r / 250.0).floor() as i64 * 250),
        _ => "unknown".into(),
    }
}

async fn games(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    MaybeUser(user): MaybeUser,
    body: axum::body::Body,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let c = corpus(&state)?;
    c.store.purge().await.map_err(ApiError::internal)?;
    if !allowed(&state, user).await? {
        return Err(coded(StatusCode::FORBIDDEN, "opted_out"));
    }
    let key = headers.get("x-corpus-key").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    if !is_key(&key) {
        return Err(coded(StatusCode::BAD_REQUEST, "bad_key"));
    }
    let ip = crate::net::rate_key(crate::net::client_ip(peer.ip(), &headers, &state.trusted));
    let who = user.map_or(Who::Ip(ip), Who::Account);
    // The limits that need no body come before it is read (review M5).
    let _inflight = c.start(who).ok_or_else(|| coded(StatusCode::TOO_MANY_REQUESTS, "rate"))?;
    if !c.may_take(who, now_unix()) {
        return Err(coded(StatusCode::TOO_MANY_REQUESTS, "rate"));
    }
    if c.store.full().await.map_err(ApiError::internal)? {
        return Err(coded(StatusCode::SERVICE_UNAVAILABLE, "full"));
    }
    let known = !c.store.has(std::slice::from_ref(&key)).await.map_err(ApiError::internal)?.is_empty();
    if known && user.is_none() {
        return Ok((StatusCode::OK, Json(json!({ "status": "known" }))));
    }
    let body = axum::body::to_bytes(body, MAX_GAME_BYTES)
        .await
        .map_err(|_| coded(StatusCode::PAYLOAD_TOO_LARGE, "too_large"))?;
    if !c.take(who, body.len() as u64, now_unix()) {
        return Err(coded(StatusCode::TOO_MANY_REQUESTS, "rate"));
    }
    let bucket = bucket(&state, user).await;
    let allowed_gecko = c.cfg.allowed_gecko.clone();
    let want = key.clone();
    // The blocking steps take a server-wide permit (review M5).
    let _permit = c.blocking.acquire().await.map_err(ApiError::internal)?;
    // Parse, filter and key check off the async threads.
    let read = body.clone();
    let codes = tokio::task::spawn_blocking(move || -> Result<Vec<String>, &'static str> {
        let facts = replay::parse(&read).map_err(|_| "filter")?;
        stats_engine::corpus::eligible(&facts, Some(&allowed_gecko)).map_err(|_| "filter")?;
        replay::frames(&read).map_err(|_| "filter")?;
        let start_at = replay::metadata_start_at(&read);
        if stats_engine::corpus::identity_key(&facts, start_at.as_deref()) != want {
            return Err("key_mismatch");
        }
        Ok(super::game_codes(&facts))
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|code| coded(StatusCode::BAD_REQUEST, code))?;
    // Either player's "Save my replays" off keeps the game out, whoever sends it (review H1).
    {
        let mut conn = state.db.acquire().await.map_err(ApiError::internal)?;
        if super::any_opted_out(&mut conn, &codes).await.map_err(ApiError::internal)? {
            return Err(coded(StatusCode::FORBIDDEN, "opted_out"));
        }
    }
    // A signed-in upload of a game already stored, its bytes checked against the key: the
    // sender owns it too, so it can ask for deletion (review M3).
    if let (true, Some(a)) = (known, user) {
        c.store.add_owner(&key, a).await.map_err(ApiError::internal)?;
        return Ok((StatusCode::OK, Json(json!({ "status": "known" }))));
    }
    // Anonymise and compress off the async threads; the original bytes are dropped there.
    let kept = bucket.clone();
    let done = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, &'static str> {
        let anon = super::anon::anonymise(&body, &bucket).map_err(|_| "filter")?;
        super::store::to_slpz(&anon).map_err(|_| "filter")
    })
    .await
    .map_err(ApiError::internal)?;
    let slpz = done.map_err(|code| coded(StatusCode::BAD_REQUEST, code))?;
    let new = c.store.put(&key, &slpz, &kept, user, now_unix()).await.map_err(ApiError::internal)?;
    Ok(if new {
        (StatusCode::CREATED, Json(json!({ "status": "stored" })))
    } else {
        (StatusCode::OK, Json(json!({ "status": "known" })))
    })
}
