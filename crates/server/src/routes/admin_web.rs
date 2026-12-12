//! The organiser page (`/admin/`) and its API (`/admin/api/...`): every route but the page
//! itself takes an [`AdminUser`] (the organiser group and a recent second factor), and every
//! change is written to the audit log with the account as its actor. The work is done by the
//! same functions as the signed `/v1/admin/...` routes and the ladder's admin routes.
//!
//! nginx sends `/admin` to `/admin/` and lets only the organiser group through; the page
//! (static, like every page) is served to anyone who gets here, and its data only to an
//! [`AdminUser`]. Without `[identity]` every route here is 404.

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use super::admin::{self as signed, check_checkin, EventFields};
use super::{check_schedule, check_text, ApiError, MAX_EVENT_DESCRIPTION_CHARS, MAX_EVENT_NAME_CHARS};
use crate::audit::{self, Actor};
use crate::db::{begin_write, now_unix};
use crate::identity::AdminUser;
use crate::ladder::relay::LADDER_EVENT;
use crate::lifecycle::{self, LifecycleError};
use crate::series::{self, Cadence, Rule};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin", get(page))
        .route("/admin/", get(page))
        .route("/admin/api/series", get(list_series).post(create_series))
        .route("/admin/api/series/{id}", post(edit_series).delete(delete_series))
        .route("/admin/api/series/{id}/pause", post(pause_series))
        .route("/admin/api/events", get(list_events).post(create_event))
        .route("/admin/api/events/{id}", post(edit_event).delete(delete_event))
        .route("/admin/api/events/{id}/cancel", post(cancel_event))
        .route("/admin/api/events/{id}/start", post(start_event))
        .route("/admin/api/queue", get(queue))
        .route("/admin/api/queue/{id}/resolve", post(resolve_item))
        .route("/admin/api/ladder/disputes", get(disputes))
        .route("/admin/api/ladder/live", get(live_sets))
        .route("/admin/api/ladder/sets/{id}/onair", post(put_on_air))
        .route("/admin/api/channel/onair/auto", post(on_air_auto))
        .route("/admin/api/ladder/sets/{id}/resolve", post(resolve_set))
        .route("/admin/api/ladder/sets/{id}/procedure", post(procedure_override))
        .route("/admin/api/ladder/procedures", get(procedures))
        .route("/admin/api/ladder/replays/{set}/{file}", get(replay))
        .route("/admin/api/ladder/seasons", get(seasons).post(start_season))
        .route("/admin/api/ladder/reports", get(reports))
        .route("/admin/api/ladder/reports/{id}/close", post(close_report))
        .route("/admin/api/players", get(players))
        .route("/admin/api/players/{old_key}/rekey", post(rekey))
        .route("/admin/api/accounts/{id}/disable", post(disable_account))
        .route("/admin/api/accounts/{id}/keys", get(account_keys))
        .route("/admin/api/accounts/{id}/keys/{key}", axum::routing::delete(revoke_key))
        .route("/admin/api/ruleset", get(ruleset).post(set_ruleset).delete(reset_ruleset))
        .route("/admin/api/test-data", get(test_data))
        .route("/admin/api/test-data/seed", post(seed_test_data))
        .route("/admin/api/test-data/remove", post(remove_test_data))
        .merge(crate::highlights::admin::router())
}

/// `GET /admin`: the organiser page; 404 on a server without sign-in.
async fn page(State(state): State<AppState>) -> Result<Response, ApiError> {
    if state.cfg.identity.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    // The Highlights section previews clips.
    Ok(crate::routes::view::media_page("admin", ""))
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, msg)
}

pub(super) fn actor(admin: &AdminUser) -> Actor {
    Actor::from(&admin.0)
}

/// `"single_elim"` or `"double_elim"`.
fn format_of(s: &str) -> Result<bracket::Format, ApiError> {
    lifecycle::format_from_str(s).ok_or_else(|| bad("format must be single_elim or double_elim"))
}

// ---- series -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct SeriesReq {
    name_pattern: String,
    format: String,
    #[serde(default)]
    best_of: Option<u8>,
    cadence: String,
    #[serde(default = "one")]
    every: i64,
    #[serde(default)]
    weekday: Option<i64>,
    #[serde(default)]
    monthday: Option<i64>,
    time_mins: i64,
    tz: String,
    #[serde(default = "default_checkin")]
    checkin_mins: i64,
    #[serde(default)]
    description: Option<String>,
}

fn one() -> i64 {
    1
}

fn default_checkin() -> i64 {
    series::DEFAULT_CHECKIN_MINS
}

/// A checked series request: the rule, and the description to store.
struct Checked {
    rule: Rule,
    description: Option<String>,
    format: bracket::Format,
}

async fn check_series(state: &AppState, req: &SeriesReq) -> Result<Checked, ApiError> {
    check_text("name_pattern", &req.name_pattern, series::MAX_PATTERN_CHARS)?;
    if req.name_pattern.trim().is_empty() {
        return Err(bad("name_pattern must not be empty"));
    }
    let format = format_of(&req.format)?;
    let cadence = Cadence::parse(&req.cadence).ok_or_else(|| bad("cadence must be daily, weekly or monthly"))?;
    let rule = Rule {
        cadence,
        every: req.every,
        weekday: (cadence == Cadence::Weekly).then_some(req.weekday).flatten(),
        monthday: (cadence == Cadence::Monthly).then_some(req.monthday).flatten(),
        time_mins: req.time_mins,
        tz: req.tz.trim().to_owned(),
    };
    rule.validate().map_err(bad)?;
    check_checkin(Some(req.checkin_mins))?;
    // The best-of must make a valid ruleset with the site's.
    signed::event_ruleset(state, None, req.best_of).await?;
    let description = match &req.description {
        Some(d) => {
            check_text("description", d, MAX_EVENT_DESCRIPTION_CHARS)?;
            (!d.trim().is_empty()).then(|| d.clone())
        }
        None => None,
    };
    Ok(Checked { rule, description, format })
}

/// `GET /admin/api/series`: every series, oldest first, each with its open event (`next`).
async fn list_series(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    type Row = (i64, String, String, Option<i64>, String, i64, Option<i64>, Option<i64>, i64, String, i64, Option<String>, i64, Option<i64>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name_pattern, format, best_of, cadence, every, weekday, monthday, time_mins, tz,
                checkin_mins, description, next_n, paused_at
         FROM event_series ORDER BY id",
    )
    .fetch_all(&state.db)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let next: Option<(i64, String, String, Option<i64>)> = sqlx::query_as(
            "SELECT id, name, state, starts_at FROM events
             WHERE series_id = ? AND state IN ('signup', 'running') ORDER BY id DESC LIMIT 1",
        )
        .bind(r.0)
        .fetch_optional(&state.db)
        .await?;
        out.push(json!({
            "id": r.0, "name_pattern": r.1, "format": r.2, "best_of": r.3, "cadence": r.4,
            "every": r.5, "weekday": r.6, "monthday": r.7, "time_mins": r.8, "tz": r.9,
            "checkin_mins": r.10, "description": r.11, "next_n": r.12, "paused": r.13.is_some(),
            "next": next.map(|(id, name, state, starts_at)| json!({
                "id": id, "name": name, "state": state, "starts_at": starts_at,
            })),
        }));
    }
    Ok(Json(json!({ "series": out })))
}

/// `POST /admin/api/series`: a new series; its first event is made at once (signups open).
/// → `201 {"id", "event"}`.
async fn create_series(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<SeriesReq>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let c = check_series(&state, &req).await?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO event_series (name_pattern, format, best_of, cadence, every, weekday, monthday,
                                   time_mins, tz, checkin_mins, description, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(req.name_pattern.trim())
    .bind(lifecycle::format_to_str(c.format))
    .bind(req.best_of.map(i64::from))
    .bind(c.rule.cadence.as_str())
    .bind(c.rule.every)
    .bind(c.rule.weekday)
    .bind(c.rule.monthday)
    .bind(c.rule.time_mins)
    .bind(&c.rule.tz)
    .bind(req.checkin_mins)
    .bind(&c.description)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    audit::record(&mut tx, &actor(&admin), "series.create", Some(&id.to_string()), Some(json!({"name_pattern": req.name_pattern}))).await?;
    let event = series::make_next(&mut tx, &state, id, now).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "event": event }))))
}

/// `POST /admin/api/series/{id}`: replaces the series' settings (the same body as creating
/// one). Events already made keep theirs; the next one is made from these.
async fn edit_series(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<SeriesReq>,
) -> Result<StatusCode, ApiError> {
    let c = check_series(&state, &req).await?;
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query(
        "UPDATE event_series SET name_pattern = ?, format = ?, best_of = ?, cadence = ?, every = ?,
                weekday = ?, monthday = ?, time_mins = ?, tz = ?, checkin_mins = ?, description = ?
         WHERE id = ?",
    )
    .bind(req.name_pattern.trim())
    .bind(lifecycle::format_to_str(c.format))
    .bind(req.best_of.map(i64::from))
    .bind(c.rule.cadence.as_str())
    .bind(c.rule.every)
    .bind(c.rule.weekday)
    .bind(c.rule.monthday)
    .bind(c.rule.time_mins)
    .bind(&c.rule.tz)
    .bind(req.checkin_mins)
    .bind(&c.description)
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if done == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such series"));
    }
    audit::record(&mut tx, &actor(&admin), "series.edit", Some(&id.to_string()), Some(json!({"name_pattern": req.name_pattern}))).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PauseReq {
    paused: bool,
}

/// `POST /admin/api/series/{id}/pause {"paused"}`: a paused series makes no new event (its
/// open one stays); resuming makes the next one if it has none.
async fn pause_series(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<PauseReq>,
) -> Result<StatusCode, ApiError> {
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query("UPDATE event_series SET paused_at = CASE WHEN ? THEN COALESCE(paused_at, ?) END WHERE id = ?")
        .bind(req.paused)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if done == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such series"));
    }
    let action = if req.paused { "series.pause" } else { "series.resume" };
    audit::record(&mut tx, &actor(&admin), action, Some(&id.to_string()), None).await?;
    if !req.paused {
        series::make_next(&mut tx, &state, id, now).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- events -----------------------------------------------------------------------------

/// How many ended events `GET /admin/api/events` lists.
const RECENT_EVENTS: i64 = 20;

type EventRow = (i64, String, String, Option<i64>, i64, Option<String>, Option<i64>, Option<i64>, String, String, i64, i64);

fn event_json(r: EventRow) -> Value {
    let best_of = serde_json::from_str::<Value>(&r.9).ok().and_then(|v| v.get("best_of").cloned());
    json!({
        "id": r.0, "name": r.1, "state": r.2, "starts_at": r.3, "created_at": r.4,
        "description": r.5, "series_id": r.6, "checkin_mins": r.7, "format": r.8,
        "best_of": best_of, "entrants": r.10, "checked_in": r.11,
    })
}

async fn events_where(conn: &mut SqliteConnection, filter: &str, order: &str, limit: i64) -> Result<Vec<Value>, sqlx::Error> {
    let sql = format!(
        "SELECT e.id, e.name, e.state, e.starts_at, e.created_at, e.description, e.series_id,
                e.checkin_mins, e.format, e.ruleset_json,
                (SELECT COUNT(*) FROM entrants n WHERE n.event_id = e.id),
                (SELECT COUNT(*) FROM entrants n WHERE n.event_id = e.id AND n.checked_in_at IS NOT NULL)
         FROM events e WHERE {filter} ORDER BY {order} LIMIT ?"
    );
    let rows: Vec<EventRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(limit).fetch_all(&mut *conn).await?;
    Ok(rows.into_iter().map(event_json).collect())
}

/// `GET /admin/api/events`: `upcoming` (open for sign-up or running, soonest first) and
/// `recent` (the last ended ones, complete or cancelled, newest first), each with its entrant
/// and checked-in counts.
async fn list_events(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let upcoming = events_where(
        &mut conn,
        "e.state IN ('signup', 'running')",
        "COALESCE(e.starts_at, e.created_at), e.id",
        1000,
    )
    .await?;
    let recent = events_where(
        &mut conn,
        "e.state IN ('complete', 'cancelled')",
        "e.id DESC",
        RECENT_EVENTS,
    )
    .await?;
    Ok(Json(json!({ "upcoming": upcoming, "recent": recent, "now": now_unix() })))
}

#[derive(Deserialize)]
struct EventReq {
    name: String,
    #[serde(default = "single_elim")]
    format: String,
    #[serde(default)]
    best_of: Option<u8>,
    starts_at: i64,
    #[serde(default)]
    description: Option<String>,
    #[serde(default = "default_checkin")]
    checkin_mins: i64,
}

fn single_elim() -> String {
    "single_elim".into()
}

/// `POST /admin/api/events`: a one-off event, open for sign-up at once, with check-in.
/// → `201` and the event's summary.
async fn create_event(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<EventReq>,
) -> Result<(StatusCode, Json<proto::EventSummary>), ApiError> {
    let created = signed::new_event(
        &state,
        &actor(&admin),
        EventFields {
            name: req.name,
            format: format_of(&req.format)?,
            ruleset: None,
            best_of: req.best_of,
            starts_at: Some(req.starts_at),
            description: req.description,
            checkin_mins: Some(req.checkin_mins),
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[derive(Deserialize)]
struct EventEditReq {
    name: String,
    starts_at: Option<i64>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    checkin_mins: Option<i64>,
}

/// `POST /admin/api/events/{id}`: name, start, description and check-in window of an event
/// that has not started. A new start announces check-in again when it opens.
async fn edit_event(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<EventEditReq>,
) -> Result<StatusCode, ApiError> {
    check_text("name", &req.name, MAX_EVENT_NAME_CHARS)?;
    if req.name.trim().is_empty() {
        return Err(bad("name must not be empty"));
    }
    check_checkin(req.checkin_mins)?;
    let description = check_schedule(req.starts_at, req.description)?;
    let mut tx = begin_write(&state.db).await?;
    let row: Option<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT state, starts_at, checkin_mins FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((st, old_start, old_checkin)) = row else {
        return Err(LifecycleError::NoSuchEvent.into());
    };
    if st != "signup" {
        return Err(LifecycleError::AlreadyStarted.into());
    }
    // An event with check-in keeps it: its start is what closes check-in.
    let checkin = req.checkin_mins.or(old_checkin);
    if checkin.is_some() && req.starts_at.is_none() {
        return Err(bad("starts_at is needed for check-in"));
    }
    let moved = old_start != req.starts_at || old_checkin != checkin;
    sqlx::query(
        "UPDATE events SET name = ?, starts_at = ?, description = ?, checkin_mins = ?,
                checkin_posted_at = CASE WHEN ? THEN NULL ELSE checkin_posted_at END
         WHERE id = ?",
    )
    .bind(req.name.trim())
    .bind(req.starts_at)
    .bind(&description)
    .bind(checkin)
    .bind(moved)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut tx,
        &actor(&admin),
        "event.edit",
        Some(&id.to_string()),
        Some(json!({"name": req.name, "starts_at": req.starts_at, "checkin_mins": checkin})),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/api/events/{id}/cancel`: an event still open for sign-up is cancelled (its
/// series, if any, makes the next one). 409 once it has started.
async fn cancel_event(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let st: Option<String> = sqlx::query_scalar("SELECT state FROM events WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    match st.as_deref() {
        None => return Err(LifecycleError::NoSuchEvent.into()),
        Some("signup") => {}
        Some(_) => return Err(LifecycleError::AlreadyStarted.into()),
    }
    series::cancel_on(&mut tx, &actor(&admin), id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/api/events/{id}/start`: as `POST /v1/admin/events/{id}/start` (check-in
/// closes first when it has opened).
async fn start_event(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<Json<proto::EventView>, ApiError> {
    signed::start_as(&state, &actor(&admin), id).await.map(Json)
}

// ---- disputes and game review -----------------------------------------------------------

/// `GET /admin/api/queue`: the bracket review queue, as `GET /v1/admin/queue`.
async fn queue(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Vec<proto::QueueItem>>, ApiError> {
    signed::open_queue(&state).await.map(Json)
}

/// `POST /admin/api/queue/{id}/resolve` ([`proto::Resolve`]), as the signed route.
async fn resolve_item(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(r): Json<proto::Resolve>,
) -> Result<StatusCode, ApiError> {
    let by = format!("account:{}", admin.0.account_id);
    signed::resolve_as(&state, &actor(&admin), &by, id, &r).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A stored ladder replay's address on this page's API, when `sha` is a safe name.
fn replay_link(set: i64, sha: &str) -> Option<String> {
    is_sha(sha).then(|| format!("/admin/api/ladder/replays/{set}/{sha}.slp"))
}

fn is_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `GET /admin/api/ladder/disputes`: the ladder sets an organiser has to look at: disputed
/// ones, and active ones with a game held or disputed; oldest first. Each with its players,
/// its games and, per game, every copy the server has: the uploads (side, uploader, replay,
/// how the game ended, whom the uploader saw as the opponent) and which broadcasts delivered
/// it; links to each replay (`replay`, `/admin/api/ladder/replays/...`) and the set's page
/// with its recap (`page`). Empty on a server without the ladder.
async fn disputes(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    if state.cfg.ladder.is_none() {
        return Ok(Json(json!({ "sets": [] })));
    }
    let mut conn = state.db.acquire().await?;
    type SetRow = (i64, i64, i64, String, String, i64, String, i64, i64, Option<String>, i64, i64);
    let sets: Vec<SetRow> = sqlx::query_as(
        "SELECT s.id, s.a, s.b, s.code_a, s.code_b, s.best_of, s.state, s.wins_a, s.wins_b, s.reason,
                s.created_at, s.last_activity_at
         FROM ladder_sets s
         WHERE s.event_id IS NULL AND (s.state = 'disputed' OR (s.state = 'active' AND EXISTS
             (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id AND (g.held = 1 OR g.state = 'disputed'))))

         ORDER BY s.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(sets.len());
    for (id, a, b, code_a, code_b, best_of, st, wins_a, wins_b, reason, created_at, last) in sets {
        type GameRow = (i64, Option<i64>, String, Option<String>, i64, Option<String>, i64, i64, i64, Option<i64>, String, i64, i64, String, Option<i64>);
        let games: Vec<GameRow> = sqlx::query_as(
            "SELECT id, game_no, state, reason, held, verify, stage, char_a, char_b, winner_side,
                    replay_sha256, seen_a, seen_b, end_kind, left_side
             FROM ladder_games WHERE set_id = ? ORDER BY COALESCE(game_no, 1000000), id",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let mut gs = Vec::with_capacity(games.len());
        for g in games {
            type UploadRow = (i64, i64, String, String, String, String, i64);
            let uploads: Vec<UploadRow> = sqlx::query_as(
                "SELECT side, account_id, replay_sha256, end_kind, opp_code, own_uid, created_at
                 FROM ladder_uploads WHERE game_id = ? ORDER BY side",
            )
            .bind(g.0)
            .fetch_all(&mut *conn)
            .await?;
            let mut copies = Vec::new();
            for (side, account, sha, end, opp_code, own_uid, at) in uploads {
                copies.push(json!({
                    "kind": "upload", "side": if side == 0 { "a" } else { "b" },
                    "name": crate::ladder::display_name(&mut conn, account).await?,
                    "sha256": sha, "replay": replay_link(id, &sha), "end": end,
                    "opp_code": opp_code, "uid": own_uid, "at": at,
                }));
            }
            for (side, seen) in [("a", g.11), ("b", g.12)] {
                if seen > 0 {
                    copies.push(json!({
                        "kind": "broadcast", "side": side, "sha256": g.10, "replay": replay_link(id, &g.10),
                    }));
                }
            }
            gs.push(json!({
                "id": g.0, "game_no": g.1, "state": g.2, "reason": g.3, "held": g.4 != 0, "verify": g.5,
                "stage": g.6, "char_a": g.7, "char_b": g.8,
                "winner": g.9.map(|w| if w == 0 { "a" } else { "b" }),
                "replay": replay_link(id, &g.10),
                "end": g.13, "left": g.14.map(|w| if w == 0 { "a" } else { "b" }), "copies": copies,
            }));
        }
        out.push(json!({
            "id": id, "state": st, "reason": reason, "best_of": best_of,
            "a": {"account_id": a, "name": crate::ladder::display_name(&mut conn, a).await?, "code": code_a, "wins": wins_a},
            "b": {"account_id": b, "name": crate::ladder::display_name(&mut conn, b).await?, "code": code_b, "wins": wins_b},
            "created_at": created_at, "last_activity_at": last,
            "page": format!("/ladder/sets/{id}"),
            "games": gs,
        }));
    }
    Ok(Json(json!({ "sets": out })))
}

/// `GET /admin/api/ladder/live`: every ladder set not over (`pending`, `active`, `disputed`),
/// newest first, for the Live sets tab. Per set: its players (name, code, wins), best of, the
/// current game number, its games (state, how each ended, winner, which sides uploaded, held),
/// `held` (a game held or disputed), `idle_secs` (since the latest of: the set's start, its last
/// game or upload, the relay's last message), `seen_secs` (since each side was last seen,
/// `null` for not since the set started), `live` (on the relay now: game, ended, source
/// `viewer` | `push` | `host`, viewers, and the public live view's address) and whether the
/// channel has it on air and pinned. `channel`: whether channel overlays are configured, and
/// what is on air. Empty on a server without the ladder.
async fn live_sets(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (on, pinned, _) = super::channel::resolve(&state, &mut conn).await?;
    let channel = json!({
        "configured": state.channel.has_key(),
        "on_air": on.map(|(event, set)| json!({"event": event, "set": set})),
        "pinned": pinned,
    });
    if state.cfg.ladder.is_none() {
        return Ok(Json(json!({ "sets": [], "channel": channel })));
    }
    let now = now_unix();
    let relay = if state.cfg.live_relay { state.live.list(Some(LADDER_EVENT)) } else { Vec::new() };
    type SetRow = (i64, i64, i64, String, String, i64, String, i64, i64, Option<String>, i64, i64, i64, i64, Option<i64>);
    let sets: Vec<SetRow> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, best_of, state, wins_a, wins_b, reason, created_at, last_activity_at,
                alive_a, alive_b, ready_by
         FROM ladder_sets WHERE event_id IS NULL AND state IN ('pending', 'active', 'disputed')
         ORDER BY created_at DESC, id DESC",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(sets.len());
    for (id, a, b, code_a, code_b, best_of, st, wins_a, wins_b, reason, created, last, alive_a, alive_b, ready_by) in sets {
        type GameRow = (Option<i64>, String, Option<String>, Option<i64>, i64, i64, i64, i64);
        let games: Vec<GameRow> = sqlx::query_as(
            "SELECT game_no, state, end_kind, winner_side, uploaded_a, uploaded_b, held, first_seen_at
             FROM ladder_games WHERE set_id = ? ORDER BY first_seen_at, id",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let upload: Option<i64> = sqlx::query_scalar("SELECT MAX(created_at) FROM ladder_uploads WHERE set_id = ?")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
        let side = |w: i64| if w == 0 { "a" } else { "b" };
        let held = games.iter().any(|g| g.6 != 0 || g.1 == "disputed");
        let counted = games.iter().filter(|g| g.1 == "counted").count() as i64;
        let info = relay.iter().find(|i| i.set_id == id);
        let stream = state.live.get(LADDER_EVENT, id);
        let quiet = info.and(stream.as_ref()).and_then(|l| l.quiet_secs());
        let source = info.and(stream.as_ref()).and_then(|l| l.source()).map(|s| match s {
            crate::live::Source::Viewer => "viewer",
            crate::live::Source::Push(_) => "push",
            crate::live::Source::Host => "host",
        });
        let mut latest = created.max(last).max(upload.unwrap_or(0));
        if let Some(q) = quiet {
            latest = latest.max(now - i64::try_from(q).unwrap_or(i64::MAX / 2));
        }
        let seen = |t: i64| (t > 0).then(|| (now - t).max(0));
        let game_no = match info {
            Some(i) => i.game_no,
            None => (counted + 1).min(best_of.max(1)),
        };
        let on_air = on == Some((LADDER_EVENT, id));
        out.push(json!({
            "id": id, "state": st, "reason": reason, "held": held, "best_of": best_of,
            "created_at": created, "ready_by": ready_by,
            "a": {"account_id": a, "name": crate::ladder::display_name(&mut conn, a).await?, "code": code_a, "wins": wins_a},
            "b": {"account_id": b, "name": crate::ladder::display_name(&mut conn, b).await?, "code": code_b, "wins": wins_b},
            "wins": [wins_a, wins_b],
            "game_no": game_no,
            "games": games.iter().map(|g| json!({
                "game_no": g.0, "state": g.1, "end": g.2, "winner": g.3.map(side),
                "uploaded_a": g.4 != 0, "uploaded_b": g.5 != 0, "held": g.6 != 0,
            })).collect::<Vec<_>>(),
            "idle_secs": (now - latest).max(0),
            "seen_secs": [seen(alive_a), seen(alive_b)],
            "live": info.map(|i| json!({
                "game_no": i.game_no, "ended": i.ended, "source": source, "viewers": i.viewers,
                "quiet_secs": quiet, "href": format!("/live/{LADDER_EVENT}/{id}"),
            })),
            "on_air": on_air,
            "pinned": on_air && pinned,
            "page": format!("/ladder/sets/{id}"),
        }));
    }
    Ok(Json(json!({ "sets": out, "channel": channel })))
}

/// `POST /admin/api/ladder/sets/{id}/onair`: the channel shows ladder set `id` (pinned, as the
/// channel key's `POST onair` does; 404 unless it is on the relay now). Audited.
async fn put_on_air(State(state): State<AppState>, admin: AdminUser, Path(id): Path<i64>) -> Result<StatusCode, ApiError> {
    // Checked, then audited, then applied: a failed audit pins nothing.
    super::channel::check_live(&state, (LADDER_EVENT, id))?;
    let mut tx = begin_write(&state.db).await?;
    audit::record(&mut tx, &actor(&admin), "channel.onair.pin", Some(&id.to_string()), None).await?;
    tx.commit().await?;
    super::channel::pin_set(&state, Some((LADDER_EVENT, id)))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/api/channel/onair/auto`: the channel goes back to its automatic choice. Audited.
async fn on_air_auto(State(state): State<AppState>, admin: AdminUser) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    audit::record(&mut tx, &actor(&admin), "channel.onair.auto", None, None).await?;
    tx.commit().await?;
    super::channel::pin_set(&state, None)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SetResolveReq {
    outcome: String,
}

/// `POST /admin/api/ladder/sets/{id}/resolve {"outcome": "a" | "b" | "void"}`, as the ladder's
/// admin route.
async fn resolve_set(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<SetResolveReq>,
) -> Result<StatusCode, ApiError> {
    crate::ladder::routes::resolve_set(&state, &actor(&admin), id, &req.outcome).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/api/ladder/sets/{id}/procedure {action, ...}`, as the ladder's admin route.
async fn procedure_override(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<crate::ladder::routes::ProcedureOverride>,
) -> Result<StatusCode, ApiError> {
    crate::ladder::routes::procedure_override(&state, &actor(&admin), id, &req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/api/ladder/procedures`: the live bracket sets with a procedure, for the Review
/// panel's overrides: the ladder set, its event and bracket set, the players' names, the game,
/// the step, the chosen stage, whether an organiser paused it, and the stage ids it may be set
/// to. Empty without the ladder.
async fn procedures(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    if state.cfg.ladder.is_none() {
        return Ok(Json(json!({ "sets": [] })));
    }
    let mut conn = state.db.acquire().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE event_id IS NOT NULL AND state = 'active' AND proc_game > 0 ORDER BY id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for id in ids {
        let Some(l) = crate::ladder::procedure::load(&mut conn, id).await? else { continue };
        let Some(link) = l.link.clone() else { continue };
        let Ok(st) = l.state() else { continue };
        out.push(json!({
            "id": id,
            "event_id": link.event_id,
            "set": link.set,
            "a": crate::ladder::display_name(&mut conn, l.row.a).await?,
            "b": crate::ladder::display_name(&mut conn, l.row.b).await?,
            "game_no": l.row.game,
            "step": st.step.map(|s| s.kind.as_str()),
            "chosen_stage": st.chosen_stage,
            "paused": l.row.org_pause,
            "stages": st.stages.iter().map(|s| s.id).collect::<Vec<_>>(),
        }));
    }
    Ok(Json(json!({ "sets": out })))
}

/// `GET /admin/api/ladder/replays/{set}/{sha}.slp`: a stored copy of a ladder game, as a
/// download. 404 for a name that is not a SHA-256 or a file the server does not hold.
async fn replay(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path((set, file)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such replay");
    let sha = file.strip_suffix(".slp").filter(|s| is_sha(s)).ok_or_else(none)?;
    let path = state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{sha}.slp"));
    let bytes = tokio::fs::read(&path).await.map_err(|_| none())?;
    let name = format!("attachment; filename=\"set{set}-{}.slp\"", &sha[..12]);
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_DISPOSITION, name),
            (header::CACHE_CONTROL, "private, no-store".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

// ---- seasons, reports, players ----------------------------------------------------------

/// `GET /admin/api/ladder/seasons`: every season, newest first. Empty without the ladder.
async fn seasons(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let rows: Vec<(i64, String, i64, Option<i64>)> =
        sqlx::query_as("SELECT id, name, started_at, ended_at FROM ladder_seasons ORDER BY id DESC")
            .fetch_all(&state.db)
            .await?;
    let seasons: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, started_at, ended_at)| json!({"id": id, "name": name, "started_at": started_at, "ended_at": ended_at}))
        .collect();
    Ok(Json(json!({ "ladder": state.cfg.ladder.is_some(), "seasons": seasons })))
}

#[derive(Deserialize)]
struct SeasonReq {
    name: String,
    /// The new season's name typed again: starting a season ends the open one for everybody,
    /// so a stray click must not do it.
    #[serde(default)]
    confirm: String,
}

/// `POST /admin/api/ladder/seasons {"name"}`: ends the open season and starts `name`, as
/// `POST /ladder/api/admin/seasons`. → `201 {"id"}`.
async fn start_season(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<SeasonReq>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if req.confirm.trim() != req.name.trim() || req.name.trim().is_empty() {
        return Err(bad("confirm must repeat the season's name"));
    }
    let id = crate::ladder::routes::start_season_as(&state, &actor(&admin), &req.name).await?;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

/// `GET /admin/api/ladder/reports`: the open game reports, as `GET /ladder/api/admin/reports`,
/// each with the set's page (`page`). Empty without the ladder.
async fn reports(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    if state.cfg.ladder.is_none() {
        return Ok(Json(json!({ "reports": [] })));
    }
    let mut v = crate::ladder::routes::open_reports_json(&state).await?;
    if let Some(list) = v["reports"].as_array_mut() {
        for r in list {
            let page = r["set_id"].as_i64().map(|s| format!("/ladder/sets/{s}"));
            r["page"] = json!(page);
        }
    }
    Ok(Json(v))
}

/// `POST /admin/api/ladder/reports/{id}/close`: an organiser has looked at a report (the game
/// itself is settled on the Disputes tab, if at all). Again: 204.
async fn close_report(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query("UPDATE game_reports SET resolved_at = COALESCE(resolved_at, ?) WHERE id = ?")
        .bind(now_unix())
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if done == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such report"));
    }
    audit::record(&mut tx, &actor(&admin), "ladder.report.close", Some(&id.to_string()), None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Most rows `GET /admin/api/players` answers.
const PLAYER_ROWS: i64 = 50;

#[derive(Deserialize)]
struct PlayersQuery {
    #[serde(default)]
    q: String,
}

/// `GET /admin/api/players?q=`: accounts and players whose tag, connect code, Discord name or
/// account id matches `q` (all, most recently seen first, when empty), at most 50 of each:
/// `{accounts: [{account_id, name, tag, key, code, disabled, last_seen_at, keys}],
/// players: [{tag, key}]}` (`players`: registered by the game client, no account).
async fn players(
    State(state): State<AppState>,
    _admin: AdminUser,
    Query(q): Query<PlayersQuery>,
) -> Result<Json<Value>, ApiError> {
    let q = q.q.trim().chars().take(64).collect::<String>();
    let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut conn = state.db.acquire().await?;
    type Row = (i64, Option<String>, Option<String>, Option<String>, Option<i64>, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT a.id, p.key, p.tag, l.code, a.disabled_at, a.last_seen_at,
                (SELECT COUNT(*) FROM ladder_client_keys k WHERE k.account_id = a.id AND k.revoked_at IS NULL)
         FROM accounts a
         LEFT JOIN players p ON p.account_id = a.id
         LEFT JOIN ladder_links l ON l.account_id = a.id
         LEFT JOIN discord_profiles d ON d.discord_id = a.discord_id
         WHERE a.sub NOT LIKE 'removed:%' AND (?1 = '' OR CAST(a.id AS TEXT) = ?1
               OR p.tag LIKE ?2 ESCAPE '\\' OR l.code LIKE ?2 ESCAPE '\\'
               OR d.username LIKE ?2 ESCAPE '\\' OR d.global_name LIKE ?2 ESCAPE '\\')
         ORDER BY a.last_seen_at DESC, a.id DESC LIMIT ?3",
    )
    .bind(&q)
    .bind(&like)
    .bind(PLAYER_ROWS)
    .fetch_all(&mut *conn)
    .await?;
    let mut accounts = Vec::with_capacity(rows.len());
    for (id, key, tag, code, disabled, seen, keys) in rows {
        accounts.push(json!({
            "account_id": id, "name": crate::ladder::display_name(&mut conn, id).await?,
            "tag": tag, "key": key, "code": code, "disabled": disabled.is_some(),
            "last_seen_at": seen, "keys": keys,
        }));
    }
    let loose: Vec<(String, String)> = sqlx::query_as(
        "SELECT tag, key FROM players WHERE account_id IS NULL AND (?1 = '' OR tag LIKE ?2 ESCAPE '\\')
         ORDER BY created_at DESC LIMIT ?3",
    )
    .bind(&q)
    .bind(&like)
    .bind(PLAYER_ROWS)
    .fetch_all(&mut *conn)
    .await?;
    let players: Vec<Value> = loose.into_iter().map(|(tag, key)| json!({"tag": tag, "key": key})).collect();
    Ok(Json(json!({ "accounts": accounts, "players": players })))
}

#[derive(Deserialize)]
struct RekeyWebReq {
    new_key: String,
    /// The player's tag typed again: a rekey moves a player's whole record and cannot be undone
    /// from the page.
    #[serde(default)]
    confirm: String,
}

/// `POST /admin/api/players/{old_key}/rekey {"new_key"}`, as `POST /v1/admin/players/{old_key}/rekey`:
/// the player (its results and entries) moves to the new key, the old one stops working.
async fn rekey(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(old_key): Path<String>,
    Json(req): Json<RekeyWebReq>,
) -> Result<StatusCode, ApiError> {
    let tag: Option<String> = sqlx::query_scalar("SELECT tag FROM players WHERE key = ?")
        .bind(&old_key)
        .fetch_optional(&state.db)
        .await?;
    if let Some(tag) = tag {
        if !req.confirm.trim().eq_ignore_ascii_case(tag.trim()) {
            return Err(bad("confirm must repeat the player's tag"));
        }
    }
    signed::rekey_as(&state, &actor(&admin), &old_key, req.new_key.trim()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct DisableReq {
    disabled: bool,
}

/// `POST /admin/api/accounts/{id}/disable {"disabled"}`: a disabled account is refused everywhere
/// (`accounts.disabled_at`, as a Zitadel deactivation sets it); enabling clears it. An
/// organiser cannot disable their own account (409).
async fn disable_account(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<DisableReq>,
) -> Result<StatusCode, ApiError> {
    if req.disabled && id == admin.0.account_id {
        return Err(ApiError::new(StatusCode::CONFLICT, "own account"));
    }
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query(
        "UPDATE accounts SET disabled_at = CASE WHEN ? THEN COALESCE(disabled_at, ?) END
         WHERE id = ? AND sub NOT LIKE 'removed:%'",
    )
    .bind(req.disabled)
    .bind(now_unix())
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if done == 0 {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such account"));
    }
    let action = if req.disabled { "account.disable" } else { "account.enable" };
    audit::record(&mut tx, &actor(&admin), action, Some(&id.to_string()), None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/api/accounts/{id}/keys`: the account's game install keys, as `GET /ladder/api/keys`.
async fn account_keys(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    crate::ladder::upload::keys_of(&state, id).await.map(Json)
}

/// `DELETE /admin/api/accounts/{id}/keys/{key}`: revokes one of the account's install keys (it
/// signs nothing more; the game signs in again to register a new one).
async fn revoke_key(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((id, key)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    crate::ladder::upload::revoke_key_of(&state, id, key).await?;
    let mut conn = state.db.acquire().await?;
    audit::record(&mut conn, &actor(&admin), "account.key_revoke", Some(&id.to_string()), Some(json!({"key": key}))).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- ruleset ----------------------------------------------------------------------------

/// `GET /admin/api/ruleset`: `{ruleset, default, custom, updated_at}`: what new events get,
/// the config file's (the fallback), whether an organiser has set one and when.
async fn ruleset(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let stored = crate::rules::stored(&mut conn).await?;
    let custom = stored.is_some();
    let (current, updated_at) = match stored {
        Some((r, at)) => (r, Some(at)),
        None => (state.cfg.ruleset.clone(), None),
    };
    Ok(Json(json!({
        "ruleset": current, "default": state.cfg.ruleset, "custom": custom, "updated_at": updated_at,
    })))
}

/// `POST /admin/api/ruleset` (a [`proto::Ruleset`], unknown fields refused): validated with
/// `Ruleset::validate` and stored; events made from now on get it (ones already made keep theirs).
async fn set_ruleset(
    State(state): State<AppState>,
    admin: AdminUser,
    body: axum::body::Bytes,
) -> Result<StatusCode, ApiError> {
    let r: proto::Ruleset = serde_json::from_slice(&body)
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, format!("ruleset: {e}")))?;
    r.validate().map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    let mut tx = begin_write(&state.db).await?;
    crate::rules::store(&mut tx, &r, now_unix()).await?;
    audit::record(&mut tx, &actor(&admin), "ruleset.set", None, Some(json!(r))).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /admin/api/ruleset`: back to the config file's ruleset for new events.
async fn reset_ruleset(State(state): State<AppState>, admin: AdminUser) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    if crate::rules::reset(&mut tx).await? {
        audit::record(&mut tx, &actor(&admin), "ruleset.reset", None, None).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- deleting series and events -----------------------------------------------------------

/// `DELETE /admin/api/series/{id}`: the series goes, and with it its events that have not
/// started and have no entrants; its past and live events (and any upcoming one with entrants)
/// stay, as one-off events. → `200 {"events_removed"}`.
async fn delete_series(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let name: Option<String> = sqlx::query_scalar("SELECT name_pattern FROM event_series WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(name) = name else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such series"));
    };
    let gone: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM events WHERE series_id = ? AND state = 'signup'
           AND NOT EXISTS (SELECT 1 FROM entrants n WHERE n.event_id = events.id)",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for ev in &gone {
        sqlx::query("DELETE FROM events WHERE id = ?").bind(ev).execute(&mut *tx).await?;
        crate::testdata::unmark(&mut tx, "event", *ev).await?;
    }
    // The events kept of a test series stay test data on their own.
    let test = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM test_data WHERE kind = 'series' AND id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?
        > 0;
    if test {
        sqlx::query("INSERT OR IGNORE INTO test_data (kind, id) SELECT 'event', id FROM events WHERE series_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE events SET series_id = NULL WHERE series_id = ?").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM event_series WHERE id = ?").bind(id).execute(&mut *tx).await?;
    crate::testdata::unmark(&mut tx, "series", id).await?;
    audit::record(
        &mut tx,
        &actor(&admin),
        "series.delete",
        Some(&id.to_string()),
        Some(json!({"name": name, "events_removed": gone})),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "events_removed": gone.len() })))
}

/// `DELETE /admin/api/events/{id}`: a one-off event that has not started (or was cancelled) and
/// has no entrants goes. 409 for an event with entrants or one of a series (delete the series,
/// or cancel the event); 409 `event has already started` for one that started.
async fn delete_event(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let row: Option<(String, String, Option<i64>, i64)> = sqlx::query_as(
        "SELECT name, state, series_id, (SELECT COUNT(*) FROM entrants WHERE event_id = events.id)
         FROM events WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((name, st, series, entrants)) = row else {
        return Err(LifecycleError::NoSuchEvent.into());
    };
    if series.is_some() {
        return Err(ApiError::new(StatusCode::CONFLICT, "series event"));
    }
    if entrants > 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, "has entrants"));
    }
    if st != "signup" && st != "cancelled" {
        return Err(LifecycleError::AlreadyStarted.into());
    }
    sqlx::query("DELETE FROM events WHERE id = ?").bind(id).execute(&mut *tx).await?;
    crate::testdata::unmark(&mut tx, "event", id).await?;
    audit::record(&mut tx, &actor(&admin), "event.delete", Some(&id.to_string()), Some(json!({"name": name}))).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- staging test data --------------------------------------------------------------------

/// `GET /admin/api/test-data`: `{present, allowed}`: whether seeded test data is on the site,
/// and whether this server may seed it (`allow_test_data`).
async fn test_data(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(json!({
        "present": crate::testdata::present(&mut conn).await?,
        "allowed": state.cfg.allow_test_data,
    })))
}

/// `POST /admin/api/test-data/seed {"confirm": "seed"}`: seeds the staging test data
/// (`crate::testdata`). → `201` with the counts made; 409 when it is already there; 403
/// `test_data_off` unless the server sets `allow_test_data`.
async fn seed_test_data(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<RemoveReq>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    if !req.confirm.trim().eq_ignore_ascii_case("seed") {
        return Err(bad("confirm must be \"seed\""));
    }
    let made = crate::testdata::seed(&state, &actor(&admin), now_unix()).await?;
    Ok((StatusCode::CREATED, Json(made)))
}

#[derive(Deserialize)]
struct RemoveReq {
    #[serde(default)]
    confirm: String,
}

/// `POST /admin/api/test-data/remove {"confirm": "remove"}`: deletes exactly the test data.
/// → `200` with the counts removed.
async fn remove_test_data(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<RemoveReq>,
) -> Result<Json<Value>, ApiError> {
    if !req.confirm.trim().eq_ignore_ascii_case("remove") {
        return Err(bad("confirm must be \"remove\""));
    }
    crate::testdata::remove(&state, &actor(&admin)).await.map(Json)
}
