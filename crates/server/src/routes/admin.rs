//! Organiser routes: creating events and invites, starting events, the review queue, and
//! moving a player to a new key.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use std::collections::HashMap;

use axum::Json;
use bracket::Bracket;
use bracket::Format;
use proto::{
    EventCreateReq, EventScheduleReq, EventSummary, EventView, QueueItem, RekeyReq, Resolve,
    Ruleset,
};
use rand::rngs::OsRng;
use rand::Rng;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use super::events::{event_view, summary};
use super::{check_schedule, check_text, parse_body, ApiError, MAX_EVENT_NAME_CHARS};
use crate::audit::{self, Actor};
use crate::auth::To;
use crate::series;
use crate::db::{begin_write, now_unix};
use crate::lifecycle::{self, format_to_str};
use crate::logging::key_prefix;
use crate::review;
use crate::state::AppState;

/// RFC 4648 base32 alphabet.
const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const INVITE_LEN: usize = 12;

/// `POST /v1/admin/events`: a new event open for sign-up. The ruleset is the supplied one,
/// or else `cfg.ruleset`, with `best_of` overridden when the request gives it. The result
/// must pass [`proto::Ruleset::validate`] (400 naming the field otherwise).
pub async fn create_event(
    State(state): State<AppState>,
    to: To,
) -> Result<(StatusCode, Json<EventSummary>), ApiError> {
    let req: EventCreateReq = parse_body(&to.body)?;
    let created = new_event(
        &state,
        &Actor::Key(to.key.clone()),
        EventFields {
            name: req.name,
            format: req.format,
            ruleset: req.ruleset,
            best_of: req.best_of,
            starts_at: req.starts_at,
            description: req.description,
            checkin_mins: None,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// What an organiser gives for a new event (the signed API or the web page).
pub(crate) struct EventFields {
    pub name: String,
    pub format: Format,
    pub ruleset: Option<Ruleset>,
    pub best_of: Option<u8>,
    pub starts_at: Option<i64>,
    pub description: Option<String>,
    /// Check-in window, minutes; `None` for an event without check-in.
    pub checkin_mins: Option<i64>,
}

/// The ruleset of a new event: `ruleset`, or else the site's, with `best_of` overridden when
/// given. It must pass [`proto::Ruleset::validate`] (400 naming the field otherwise).
pub(crate) async fn event_ruleset(
    state: &AppState,
    ruleset: Option<Ruleset>,
    best_of: Option<u8>,
) -> Result<Ruleset, ApiError> {
    let mut ruleset = match ruleset {
        Some(r) => r,
        None => {
            let mut conn = state.db.acquire().await?;
            crate::rules::current(&mut conn, &state.cfg).await?
        }
    };
    ruleset
        .validate()
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    if let Some(best_of) = best_of {
        ruleset.best_of = best_of;
        ruleset
            .validate()
            .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e))?;
    }
    Ok(ruleset)
}

/// 400 unless a check-in window is 1 to [`series::MAX_CHECKIN_MINS`] minutes.
pub(crate) fn check_checkin(mins: Option<i64>) -> Result<(), ApiError> {
    match mins {
        Some(m) if !(1..=series::MAX_CHECKIN_MINS).contains(&m) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            format!("checkin_mins must be 1 to {}", series::MAX_CHECKIN_MINS),
        )),
        _ => Ok(()),
    }
}

/// Validates and creates a one-off event open for sign-up, recorded in the audit log as
/// `actor`'s. Shared by `POST /v1/admin/events` and `POST /admin/api/events`.
pub(crate) async fn new_event(
    state: &AppState,
    actor: &Actor,
    f: EventFields,
) -> Result<EventSummary, ApiError> {
    check_text("name", &f.name, MAX_EVENT_NAME_CHARS)?;
    if f.name.trim().is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "name must not be empty"));
    }
    check_checkin(f.checkin_mins)?;
    let ruleset = event_ruleset(state, f.ruleset, f.best_of).await?;
    let description = check_schedule(f.starts_at, f.description)?;
    let best_of = ruleset.best_of;
    let created_at = now_unix();
    let ev = series::NewEvent {
        name: f.name,
        format: f.format,
        ruleset,
        starts_at: f.starts_at,
        description,
        series_id: None,
        checkin_mins: f.checkin_mins,
    };
    let mut tx = begin_write(&state.db).await?;
    let id = series::insert_event(&mut tx, actor, &ev, created_at).await?;
    tx.commit().await?;
    tracing::info!(
        event = id,
        name = %crate::logging::detail(&ev.name),
        format = %format_to_str(ev.format),
        best_of,
        starts_at = ev.starts_at,
        "event created"
    );
    summary(
        id,
        ev.name,
        "signup".into(),
        0,
        ev.starts_at,
        ev.description,
        created_at,
    )
}

/// `POST /v1/admin/events/{id}/schedule` (`EventScheduleReq`): sets when the event starts and
/// what it is about, in any state. Both fields are replaced: an omitted or null one clears
/// it, as does an empty or all-whitespace description. 404 for an unknown event.
pub async fn schedule(
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    to: To,
) -> Result<StatusCode, ApiError> {
    let Path(event) = path.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let req: EventScheduleReq = parse_body(&to.body)?;
    let description = check_schedule(req.starts_at, req.description)?;
    let mut tx = begin_write(&state.db).await?;
    let changed = sqlx::query("UPDATE events SET starts_at = ?, description = ? WHERE id = ?")
        .bind(req.starts_at)
        .bind(&description)
        .bind(event)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if changed == 0 {
        return Err(lifecycle::LifecycleError::NoSuchEvent.into());
    }
    audit::record(
        &mut tx,
        &Actor::Key(to.key.clone()),
        "event.schedule",
        Some(&event.to_string()),
        Some(json!({"starts_at": req.starts_at})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(
        event,
        starts_at = req.starts_at,
        to = %key_prefix(&to.key),
        "event scheduled"
    );
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/admin/events/{id}/entrants/{tag}`: takes the player with `tag` out of an event
/// that is still open for sign-up. Entrants seeded after them move up one seed, so the seeds
/// stay contiguous. The tag matches in any case. `404` for an unknown event or a player not
/// entered, `409` once the event has started.
pub async fn remove_entrant(
    State(state): State<AppState>,
    path: Result<Path<(i64, String)>, PathRejection>,
    to: To,
) -> Result<StatusCode, ApiError> {
    let Path((event, tag)) =
        path.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let mut tx = begin_write(&state.db).await?;
    let event_state: Option<String> = sqlx::query_scalar("SELECT state FROM events WHERE id = ?")
        .bind(event)
        .fetch_optional(&mut *tx)
        .await?;
    match event_state.as_deref() {
        None => return Err(lifecycle::LifecycleError::NoSuchEvent.into()),
        Some("signup") => {}
        Some(_) => return Err(lifecycle::LifecycleError::AlreadyStarted.into()),
    }
    // Tags are unique whatever their case. Should an older database still hold case
    // variants, the exact spelling wins, then the one that is not a marked duplicate.
    let entrant: Option<(String, i64)> = sqlx::query_as(
        "SELECT n.player_key, n.seed FROM entrants n JOIN players p ON p.key = n.player_key
         WHERE n.event_id = ? AND p.tag = ? COLLATE NOCASE
         ORDER BY p.tag = ? DESC, p.tag_case_duplicate LIMIT 1",
    )
    .bind(event)
    .bind(&tag)
    .bind(&tag)
    .fetch_optional(&mut *tx)
    .await?;
    let (key, seed) =
        entrant.ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such entrant"))?;
    lifecycle::remove_entrant_on(&mut tx, event, &key, seed).await?;
    audit::record(
        &mut tx,
        &Actor::Key(to.key.clone()),
        "event.entrant_remove",
        Some(&event.to_string()),
        Some(json!({"tag": tag})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(
        event,
        tag = %crate::logging::label(&tag),
        seed,
        to = %key_prefix(&to.key),
        "entrant removed"
    );
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/admin/invites`: a fresh single-use registration code.
pub async fn create_invite(
    State(state): State<AppState>,
    _to: To,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let code: String = (0..INVITE_LEN)
        .map(|_| char::from(BASE32[OsRng.gen_range(0..BASE32.len())]))
        .collect();
    sqlx::query("INSERT INTO invites (code) VALUES (?)")
        .bind(&code)
        .execute(&state.db)
        .await?;
    Ok((StatusCode::CREATED, Json(json!({ "code": code }))))
}

/// `POST /v1/admin/events/{id}/start`: closes sign-up and builds the bracket.
pub async fn start_event(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    to: To,
) -> Result<Json<EventView>, ApiError> {
    start_as(&state, &Actor::Key(to.key), id).await.map(Json)
}

/// Starts event `id` for `actor`: an event with check-in whose window has opened drops the
/// entrants who did not check in first; then the bracket is drawn. Recorded in the audit log.
pub(crate) async fn start_as(state: &AppState, actor: &Actor, id: i64) -> Result<EventView, ApiError> {
    series::close_checkin(state, id, actor, now_unix()).await?;
    lifecycle::start_event(state, id).await?;
    let mut conn = state.db.acquire().await?;
    audit::record(&mut conn, actor, "event.start", Some(&id.to_string()), None).await?;
    drop(conn);
    event_view(&state.db, id).await
}

/// `GET /v1/admin/queue`: the open queue items, oldest first, with the judged verdict of the
/// game in question, the players' tags, who reported a no-show, and the evidence: that
/// game's, or for an item about the whole set, every game of the set that has some (see
/// [`QueueItem::evidence`]). Read in one transaction.
pub async fn queue(
    State(state): State<AppState>,
    _to: To,
) -> Result<Json<Vec<QueueItem>>, ApiError> {
    open_queue(&state).await.map(Json)
}

/// The open review queue (`GET /v1/admin/queue`, `GET /admin/api/queue`).
pub(crate) async fn open_queue(state: &AppState) -> Result<Vec<QueueItem>, ApiError> {
    let mut tx = state.db.begin().await?;
    let rows: Vec<QueueRow> = sqlx::query_as(
        "SELECT q.id, q.event_id, q.set_id, q.game_id, q.reason, g.verdict_json, g.resim_json,
                q.detail, q.reporter_slot
         FROM queue q LEFT JOIN games g ON g.id = q.game_id
         WHERE q.state = 'open' ORDER BY q.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut brackets: HashMap<i64, Option<Bracket>> = HashMap::new();
    let mut items = Vec::with_capacity(rows.len());
    for (id, event_id, set_id, game_id, reason, verdict, resim, detail, reporter_slot) in rows {
        let set = u32::try_from(set_id)
            .map_err(|_| ApiError::internal(format_args!("queue item {id} set_id {set_id}")))?;
        if let std::collections::hash_map::Entry::Vacant(e) = brackets.entry(event_id) {
            e.insert(lifecycle::load_bracket_on(&mut tx, event_id).await.ok());
        }
        let slots = brackets
            .get(&event_id)
            .and_then(Option::as_ref)
            .and_then(|b| b.sets.get(set as usize))
            .map(|s| s.slots);
        let tags = match slots {
            Some(slots) => lifecycle::slot_tags(&mut tx, event_id, slots).await?,
            None => None,
        };
        let reporter_tag = reporter_slot
            .and_then(|s| usize::try_from(s).ok())
            .and_then(|s| tags.as_ref().and_then(|t| t.get(s).cloned()));
        let evidence = match game_id {
            Some(game_id) => game_evidence(&mut tx, game_id).await?,
            None => {
                let games = game_evidence_of_set(&mut tx, event_id, set_id).await?;
                (!games.is_empty()).then_some(Value::Array(games))
            }
        };
        items.push(QueueItem {
            id,
            event_id,
            set_id: set,
            game_id,
            reason,
            verdict: parse_stored(verdict.as_deref())?,
            resim: parse_stored(resim.as_deref())?,
            detail,
            evidence,
            reporter_tag,
            tags,
        });
    }
    tx.commit().await?;
    Ok(items)
}

type QueueRow = (
    i64,
    i64,
    i64,
    Option<i64>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// The stored evidence of one game, with its `game_id` and current `state`; `None` when the
/// game has none.
async fn game_evidence(
    conn: &mut SqliteConnection,
    game_id: i64,
) -> Result<Option<Value>, ApiError> {
    let row: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT id, state, evidence_json FROM games WHERE id = ? AND evidence_json IS NOT NULL",
    )
    .bind(game_id)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(evidence_value).transpose()
}

/// [`game_evidence`] of every game of one set that has some, oldest first.
async fn game_evidence_of_set(
    conn: &mut SqliteConnection,
    event_id: i64,
    set_id: i64,
) -> Result<Vec<Value>, ApiError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, state, evidence_json FROM games
         WHERE event_id = ? AND set_id = ? AND evidence_json IS NOT NULL ORDER BY id",
    )
    .bind(event_id)
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(evidence_value).collect()
}

/// A stored evidence row as shown: the evidence object with `game_id` and `state` added.
fn evidence_value((game_id, state, json): (i64, String, String)) -> Result<Value, ApiError> {
    let mut ev: Value = serde_json::from_str(&json)
        .map_err(|e| ApiError::internal(format_args!("game {game_id} evidence_json: {e}")))?;
    if let Some(obj) = ev.as_object_mut() {
        obj.insert("game_id".into(), game_id.into());
        obj.insert("state".into(), state.into());
    }
    Ok(ev)
}

/// `POST /v1/admin/queue/{id}/resolve` (`Resolve`).
pub async fn resolve(
    State(state): State<AppState>,
    path: Result<Path<i64>, PathRejection>,
    to: To,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let r: Resolve = parse_body(&to.body)?;
    resolve_as(&state, &Actor::Key(to.key.clone()), &to.key, id, &r).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Resolves review queue item `id` for `actor` (`by` is what the item's resolution records),
/// in the audit log.
pub(crate) async fn resolve_as(
    state: &AppState,
    actor: &Actor,
    by: &str,
    id: i64,
    r: &Resolve,
) -> Result<(), ApiError> {
    review::resolve_queue_item(state, id, r, by).await?;
    let mut conn = state.db.acquire().await?;
    audit::record(&mut conn, actor, "queue.resolve", Some(&id.to_string()), Some(json!({"resolve": r}))).await?;
    Ok(())
}

/// `POST /v1/admin/players/{old_key}/rekey` (`RekeyReq`): moves a player, their entries and
/// the invite they used to a new key. The old key stops working.
pub async fn rekey(
    State(state): State<AppState>,
    Path(old_key): Path<String>,
    to: To,
) -> Result<StatusCode, ApiError> {
    let req: RekeyReq = parse_body(&to.body)?;
    rekey_as(&state, &Actor::Key(to.key.clone()), &old_key, &req.new_key).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Moves the player of `old_key`, its entries and the invite it used to `new_key` for `actor`,
/// in the audit log. 404 unknown player, 400 a key that is not 64 lowercase hex digits, 409 a
/// key already in use.
pub(crate) async fn rekey_as(
    state: &AppState,
    actor: &Actor,
    old_key: &str,
    new_key: &str,
) -> Result<(), ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let known: Option<i64> = sqlx::query_scalar("SELECT 1 FROM players WHERE key = ?")
        .bind(old_key)
        .fetch_optional(&mut *tx)
        .await?;
    if known.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such player"));
    }
    let valid = new_key.len() == 64
        && new_key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "new_key must be 64 lowercase hex characters",
        ));
    }
    let taken: Option<i64> = sqlx::query_scalar("SELECT 1 FROM players WHERE key = ?")
        .bind(new_key)
        .fetch_optional(&mut *tx)
        .await?;
    if taken.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "new_key is already registered",
        ));
    }
    for sql in [
        "UPDATE players SET key = ? WHERE key = ?",
        "UPDATE entrants SET player_key = ? WHERE player_key = ?",
        "UPDATE invites SET used_by = ? WHERE used_by = ?",
    ] {
        match sqlx::query(sql)
            .bind(new_key)
            .bind(old_key)
            .execute(&mut *tx)
            .await
        {
            Ok(_) => {}
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "new_key is already in use",
                ));
            }
            Err(e) => return Err(e.into()),
        }
    }
    audit::record(
        &mut tx,
        actor,
        "player.rekey",
        Some(&key_prefix(old_key).to_string()),
        Some(json!({"new": key_prefix(new_key).to_string()})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(
        old = %key_prefix(old_key),
        new = %key_prefix(new_key),
        "player rekeyed"
    );
    Ok(())
}

/// Parses an optional stored JSON column; a bad value is corrupt data.
pub(super) fn parse_stored<T: serde::de::DeserializeOwned>(
    json: Option<&str>,
) -> Result<Option<T>, ApiError> {
    json.map(|j| {
        serde_json::from_str(j)
            .map_err(|e| ApiError::internal(format_args!("stored JSON {j:?}: {e}")))
    })
    .transpose()
}

/// `POST /v1/admin/test-data/seed` (`autobracket admin test-data seed`): the staging test data
/// (`crate::testdata`), as the organiser page's Seed. → `201` with the counts made; 409 when it
/// is already there; 403 `test_data_off` unless the server sets `allow_test_data`.
pub async fn seed_test_data(
    State(state): State<AppState>,
    to: To,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let made = crate::testdata::seed(&state, &Actor::Key(to.key.clone()), now_unix()).await?;
    Ok((StatusCode::CREATED, Json(made)))
}

/// `POST /v1/admin/test-data/remove` (`autobracket admin test-data remove`): deletes exactly the
/// test data. → `200` with the counts removed.
pub async fn remove_test_data(
    State(state): State<AppState>,
    to: To,
) -> Result<Json<Value>, ApiError> {
    crate::testdata::remove(&state, &Actor::Key(to.key.clone())).await.map(Json)
}
