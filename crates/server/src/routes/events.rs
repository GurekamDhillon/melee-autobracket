//! Public event routes and player sign-up.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use proto::{EventSummary, EventView, Ruleset, SignupReq};
use serde_json::json;
use sqlx::SqlitePool;

use super::{check_text, parse_body, ApiError, MAX_BUILD_CHARS};
use crate::accounts::account_player;
use crate::auth::Player;
use crate::db::begin_write;
use crate::identity::WebUser;
use crate::lifecycle::{load_bracket_on, remove_entrant_on, LifecycleError, MAX_ENTRANTS};
use crate::logging::label;
use crate::state::AppState;

/// `GET /v1/events`: every event, oldest first.
pub async fn list(State(state): State<AppState>) -> Result<Json<Vec<EventSummary>>, ApiError> {
    let rows: Vec<SummaryRow> = sqlx::query_as(
        "SELECT e.id, e.name, e.state,
                (SELECT COUNT(*) FROM entrants n WHERE n.event_id = e.id),
                e.starts_at, e.description, e.created_at
         FROM events e WHERE e.state != 'cancelled' ORDER BY e.id",
    )
    .fetch_all(&state.db)
    .await?;
    rows.into_iter()
        .map(
            |(id, name, state, entrants, starts_at, description, created_at)| {
                summary(
                    id,
                    name,
                    state,
                    entrants,
                    starts_at,
                    description,
                    created_at,
                )
            },
        )
        .collect::<Result<_, _>>()
        .map(Json)
}

/// `GET /v1/events/{id}`.
pub async fn view(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<EventView>, ApiError> {
    event_view(&state.db, id).await.map(Json)
}

/// `POST /v1/events/{id}/entrants`: enters the signing player, seeded in sign-up order.
pub async fn signup(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    player: Player,
) -> Result<StatusCode, ApiError> {
    let body: SignupReq = parse_body(&player.body)?;
    check_text("engine_build", &body.engine_build, MAX_BUILD_CHARS)?;

    let mut tx = begin_write(&state.db).await?;
    let event_state: Option<String> = sqlx::query_scalar("SELECT state FROM events WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    match event_state.as_deref() {
        None => return Err(LifecycleError::NoSuchEvent.into()),
        Some("signup") => {}
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "event is not open for sign-up",
            ))
        }
    }

    // The same rule as the verifier's: the whole build string, or its part before `+`.
    if !state.cfg.build_accepted(&body.engine_build) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            json!({ "error": "engine build not accepted", "accepted": &state.cfg.accepted_builds }),
        ));
    }

    let entered: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM entrants WHERE event_id = ? AND player_key = ?")
            .bind(id)
            .bind(&player.key)
            .fetch_optional(&mut *tx)
            .await?;
    if entered.is_some() {
        return Err(ApiError::new(StatusCode::CONFLICT, "already entered"));
    }

    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entrants WHERE event_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_ENTRANTS {
        return Err(ApiError::new(StatusCode::CONFLICT, "event is full"));
    }

    sqlx::query(
        "INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, ?, ?, ?)",
    )
    .bind(id)
    .bind(&player.key)
    .bind(count)
    .bind(&body.engine_build)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(
        event = id,
        tag = %label(&player.tag),
        seed = count,
        engine_build = %label(&body.engine_build),
        "signed up"
    );
    Ok(StatusCode::CREATED)
}

/// The engine build a website sign-up records: the site has no game build to name. The build
/// is the game's to prove when its replays reach the server.
pub const WEB_SIGNUP_BUILD: &str = "web";

/// `GET /v1/events/{id}/signup`: `{signed_in, entered, player, checkin, checked_in}`: whether a
/// visitor is signed in, whether the account's player is entered, whether the account has a
/// player at all, the event's check-in window (`{opens_at, closes_at}`, or `null` for an event
/// without check-in) and whether the player has checked in.
pub async fn web_signup_status(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: Result<WebUser, ApiError>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let window: Option<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT starts_at, checkin_mins FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    let checkin = match window {
        Some((Some(starts_at), Some(mins))) => json!({
            "opens_at": crate::series::checkin_opens_at(starts_at, mins),
            "closes_at": starts_at,
        }),
        _ => serde_json::Value::Null,
    };
    let Ok(user) = user else {
        return Ok(Json(json!({
            "signed_in": false, "entered": false, "player": false,
            "checkin": checkin, "checked_in": false,
        })));
    };
    let player = account_player(&mut conn, user.account_id).await?;
    let entry: Option<Option<i64>> = match &player {
        Some((key, _)) => sqlx::query_scalar(
            "SELECT checked_in_at FROM entrants WHERE event_id = ? AND player_key = ?",
        )
        .bind(id)
        .bind(key)
        .fetch_optional(&mut *conn)
        .await?,
        None => None,
    };
    Ok(Json(json!({
        "signed_in": true,
        "entered": entry.is_some(),
        "player": player.is_some(),
        "checkin": checkin,
        "checked_in": entry.flatten().is_some(),
    })))
}

/// `POST /v1/events/{id}/checkin`: the signed-in account's entered player checks in, while the
/// event's check-in is open (from `checkin_mins` before `starts_at` until `starts_at`). Again:
/// 204. Refusals carry a `code`: `no_player`, `not_entered`, `no_checkin` (the event has
/// none), `not_open` (before or after the window, or the bracket is drawn).
pub async fn web_checkin(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: WebUser,
) -> Result<StatusCode, ApiError> {
    let now = crate::db::now_unix();
    let mut tx = begin_write(&state.db).await?;
    let Some((key, tag)) = account_player(&mut tx, user.account_id).await? else {
        return Err(ApiError::coded(StatusCode::CONFLICT, "no_player", "the account has no player yet"));
    };
    let row: Option<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT state, starts_at, checkin_mins FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((event_state, starts_at, mins)) = row else {
        return Err(LifecycleError::NoSuchEvent.into());
    };
    let (Some(starts_at), Some(mins)) = (starts_at, mins) else {
        return Err(ApiError::coded(StatusCode::CONFLICT, "no_checkin", "this event has no check-in"));
    };
    if event_state != "signup" || now < crate::series::checkin_opens_at(starts_at, mins) || now >= starts_at {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_open", "check-in is not open"));
    }
    let done = sqlx::query(
        "UPDATE entrants SET checked_in_at = COALESCE(checked_in_at, ?) WHERE event_id = ? AND player_key = ?",
    )
    .bind(now)
    .bind(id)
    .bind(&key)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if done == 0 {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_entered", "not entered"));
    }
    tx.commit().await?;
    tracing::info!(event = id, tag = %label(&tag), "checked in");
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/events/{id}/signup`: the signed-in account enters its player from the website, in
/// sign-up order, as the client's sign-up does. Refusals carry a `code`: `no_player`,
/// `not_open`, `entered` or `full`.
pub async fn web_signup(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: WebUser,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let Some((key, tag)) = account_player(&mut tx, user.account_id).await? else {
        return Err(ApiError::coded(StatusCode::CONFLICT, "no_player", "the account has no player yet"));
    };
    let event_state: Option<String> = sqlx::query_scalar("SELECT state FROM events WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    match event_state.as_deref() {
        None => return Err(LifecycleError::NoSuchEvent.into()),
        Some("signup") => {}
        Some(_) => {
            return Err(ApiError::coded(StatusCode::CONFLICT, "not_open", "event is not open for sign-up"))
        }
    }
    let entered: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM entrants WHERE event_id = ? AND player_key = ?")
            .bind(id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?;
    if entered.is_some() {
        return Err(ApiError::coded(StatusCode::CONFLICT, "entered", "already entered"));
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entrants WHERE event_id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_ENTRANTS {
        return Err(ApiError::coded(StatusCode::CONFLICT, "full", "event is full"));
    }
    sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (?, ?, ?, ?)")
        .bind(id)
        .bind(&key)
        .bind(count)
        .bind(WEB_SIGNUP_BUILD)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(event = id, tag = %label(&tag), seed = count, "signed up on the website");
    Ok(StatusCode::CREATED)
}

/// `DELETE /v1/events/{id}/signup`: the signed-in account withdraws its player from a bracket
/// still open for sign-up; the entrants after them move up one seed, as an organiser's removal
/// does. Refusals carry a `code`: `no_player`, `not_open` (drawn or started) or `not_entered`.
pub async fn web_withdraw(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: WebUser,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let Some((key, tag)) = account_player(&mut tx, user.account_id).await? else {
        return Err(ApiError::coded(StatusCode::CONFLICT, "no_player", "the account has no player yet"));
    };
    let event_state: Option<String> = sqlx::query_scalar("SELECT state FROM events WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    match event_state.as_deref() {
        None => return Err(LifecycleError::NoSuchEvent.into()),
        Some("signup") => {}
        Some(_) => {
            return Err(ApiError::coded(StatusCode::CONFLICT, "not_open", "event is not open for sign-up"))
        }
    }
    let seed: Option<i64> =
        sqlx::query_scalar("SELECT seed FROM entrants WHERE event_id = ? AND player_key = ?")
            .bind(id)
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(seed) = seed else {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_entered", "not entered"));
    };
    remove_entrant_on(&mut tx, id, &key, seed).await?;
    tx.commit().await?;
    tracing::info!(event = id, tag = %label(&tag), seed, "withdrew on the website");
    Ok(StatusCode::NO_CONTENT)
}

/// The full view of one event; 404 if it does not exist. Read in one transaction, so the
/// bracket, the scores and `decided_by` are of one moment.
pub(super) async fn event_view(db: &SqlitePool, id: i64) -> Result<EventView, ApiError> {
    // Read-only, so a deferred transaction: one consistent snapshot.
    let mut tx = db.begin().await?;
    let row: Option<EventRow> = sqlx::query_as(
        "SELECT name, state, ruleset_json, starts_at, description, created_at
         FROM events WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (name, state, ruleset_json, starts_at, description, created_at) =
        row.ok_or(LifecycleError::NoSuchEvent)?;
    let ruleset: Ruleset = serde_json::from_str(&ruleset_json)
        .map_err(|e| ApiError::internal(format_args!("event {id} ruleset_json: {e}")))?;

    let entered: Vec<(String, Option<i64>)> = sqlx::query_as(
        "SELECT p.tag, p.account_id FROM entrants n JOIN players p ON p.key = n.player_key
         WHERE n.event_id = ? ORDER BY n.seed",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let owners: Vec<i64> = entered.iter().filter_map(|e| e.1).collect();
    let hidden = crate::anonymise::anonymised_among(&mut tx, &owners).await?;
    let accounts: Vec<Option<i64>> =
        entered.iter().map(|e| e.1.filter(|a| !hidden.contains(a))).collect();
    let tags: Vec<String> = entered.into_iter().map(|e| e.0).collect();

    let bracket = match load_bracket_on(&mut tx, id).await {
        Ok(b) => Some(b),
        Err(LifecycleError::NotStarted) => None,
        Err(e) => return Err(e.into()),
    };

    let rows: Vec<(i64, i64, i64)> =
        sqlx::query_as("SELECT set_id, wins0, wins1 FROM sets WHERE event_id = ? ORDER BY set_id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let scores = rows
        .into_iter()
        .map(|(set_id, w0, w1)| Ok((to_int(set_id)?, [to_int(w0)?, to_int(w1)?])))
        .collect::<Result<_, ApiError>>()?;

    let decided: Vec<(i64, String)> = sqlx::query_as(
        "SELECT set_id, decided_by FROM sets
         WHERE event_id = ? AND decided_by IS NOT NULL ORDER BY set_id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let unverified_games = crate::lifecycle::unverified_games(&mut *tx, id).await?;
    tx.commit().await?;
    let decided_by = decided
        .into_iter()
        .map(|(set_id, how)| Ok((to_int(set_id)?, how)))
        .collect::<Result<_, ApiError>>()?;

    let entrants = i64::try_from(tags.len()).unwrap_or(i64::MAX);
    Ok(EventView {
        summary: summary(
            id,
            name,
            state,
            entrants,
            starts_at,
            description,
            created_at,
        )?,
        ruleset,
        tags,
        accounts,
        bracket,
        scores,
        decided_by,
        unverified_games,
    })
}

/// One `events` row as `list` reads it: id, name, state, entrant count, `starts_at`,
/// `description`, `created_at`.
type SummaryRow = (i64, String, String, i64, Option<i64>, Option<String>, i64);

/// One `events` row as `event_view` reads it: name, state, `ruleset_json`, `starts_at`,
/// `description`, `created_at`.
type EventRow = (String, String, String, Option<i64>, Option<String>, i64);

pub(super) fn summary(
    id: i64,
    name: String,
    state: String,
    entrants: i64,
    starts_at: Option<i64>,
    description: Option<String>,
    created_at: i64,
) -> Result<EventSummary, ApiError> {
    Ok(EventSummary {
        id,
        name,
        state,
        entrants: to_int(entrants)?,
        starts_at,
        description,
        created_at,
    })
}

/// Narrows a stored integer, treating an out-of-range value as corrupt data.
fn to_int<T: TryFrom<i64>>(v: i64) -> Result<T, ApiError> {
    T::try_from(v).map_err(|_| ApiError::internal(format_args!("stored integer {v} out of range")))
}
