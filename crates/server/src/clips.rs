//! Clips of moment cards (spec `2026-12-07-card-inspect-page-design.md`): one `card_clips` job per
//! moment card that someone holds or a pack has given out, rendered by a clip worker from the
//! game's replay.
//!
//! [`queue`] adds (or, when the moment changed, resets) a job; [`packs::grant`](crate::packs::grant)
//! calls it for a pack's moment slot. [`sweep`] runs after each move-stats tick
//! ([`crate::moments::after_tick`]): it queues every granted or held moment, then reads each new
//! job's replay for its frame [`window`]; a job whose replay is missing or unreadable waits as
//! `none`/`no_replay` until the replay is back.

use axum::extract::{FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use crate::audit::{self, Actor};
use crate::auth::To;
use crate::db::{begin_write, now_unix};
use crate::identity::sha256_hex;
use crate::moments::hit_at;
use crate::routes::ApiError;
use crate::state::AppState;

/// Frames of lead-in before the moment's move starts (~1 s).
pub const LEAD: i32 = 60;
/// Frames after the kill hit (~1.5 s).
pub const TAIL: i32 = 90;
/// The longest clip, in frames (8 s).
pub const CAP: i32 = 480;
/// A game's first Slippi frame.
pub const FIRST_FRAME: i32 = -123;

/// Why a job is `none` with no replay to render from.
pub const NO_REPLAY: &str = "no_replay";

/// The Slippi frames a clip covers, `(from, to)` inclusive: from [`LEAD`] frames before the move
/// starts (`start`) to [`TAIL`] frames after its hit (`hit`), at most [`CAP`] frames, within the
/// game (`FIRST_FRAME ..= last_frame`).
pub fn window(start: i32, hit: i32, last_frame: i32) -> (i32, i32) {
    let from = start.saturating_sub(LEAD).max(FIRST_FRAME);
    let to = hit.saturating_add(TAIL).min(from.saturating_add(CAP)).min(last_frame);
    (from, to)
}

/// A clip job's state (`card_clips.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipState {
    Queued,
    Rendering,
    Ready,
    /// No clip (`reason` says why).
    None,
}

impl ClipState {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipState::Queued => "queued",
            ClipState::Rendering => "rendering",
            ClipState::Ready => "ready",
            ClipState::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<ClipState> {
        [ClipState::Queued, ClipState::Rendering, ClipState::Ready, ClipState::None]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// Queues moment `moment`'s clip. Idempotent: a new job is inserted `queued` (→ true); an existing
/// one is left alone (→ false) unless the moment's `(game_id, side, frame)` is no longer the one it
/// was queued for, when it is reset to `queued` with no window, no attempts, no claim and no file
/// (→ true). An unknown moment → false.
pub async fn queue(conn: &mut SqliteConnection, moment: i64, now: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i64, i64, i64, i64, i64)> =
        sqlx::query_as("SELECT account_id, season_id, game_id, side, frame FROM card_moments WHERE id = ?")
            .bind(moment)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((account, season, game, side, frame)) = row else { return Ok(false) };
    let added = sqlx::query(
        "INSERT INTO card_clips (moment_id, card_account, season_id, game_id, side, event_frame, state,
             created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, 'queued', ?, ?)
         ON CONFLICT (moment_id) DO NOTHING",
    )
    .bind(moment)
    .bind(account)
    .bind(season)
    .bind(game)
    .bind(side)
    .bind(frame)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    if added.rows_affected() == 1 {
        return Ok(true);
    }
    let reset = sqlx::query(
        "UPDATE card_clips SET card_account = ?, season_id = ?, game_id = ?, side = ?, event_frame = ?,
             from_frame = NULL, to_frame = NULL, state = 'queued', reason = NULL, attempts = 0, engine = NULL,
             claimed_by = NULL, claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL, updated_at = ?
         WHERE moment_id = ? AND (game_id <> ? OR side <> ? OR event_frame <> ?)",
    )
    .bind(account)
    .bind(season)
    .bind(game)
    .bind(side)
    .bind(frame)
    .bind(now)
    .bind(moment)
    .bind(game)
    .bind(side)
    .bind(frame)
    .execute(&mut *conn)
    .await?;
    Ok(reset.rows_affected() == 1)
}

/// What one [`sweep`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Jobs queued (new, or reset for a changed moment).
    pub queued: usize,
    /// Jobs given their window (including ones whose replay came back).
    pub windowed: usize,
    /// Queued jobs set `none`/`no_replay` this sweep.
    pub no_replay: usize,
}

// A job [`sweep`] read is still the same one, still waiting for its window.
macro_rules! still {
    () => {
        "moment_id = ? AND game_id = ? AND side = ? AND event_frame = ?
         AND ((state = 'queued' AND from_frame IS NULL) OR (state = 'none' AND reason = 'no_replay'))"
    };
}

/// Queues the clip of every moment a pack has given out (`granted`) or someone holds
/// (`card_collection`), then reads the replay (`<replay_dir>/ladder/<set>/<sha>.slp`) of each
/// `queued` job with no window, and of each `none`/`no_replay` job, for its [`window`]. A missing
/// or unreadable replay, a game without ports, or a replay without the moment's frame →
/// `none`/`no_replay`; a `none`/`no_replay` job whose replay reads again → `queued` with its window.
pub async fn sweep(state: &AppState, now: i64) -> Result<SweepReport, ApiError> {
    let mut report = SweepReport::default();
    let mut tx = begin_write(&state.db).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT c.id FROM card_moments c WHERE c.granted = 1 OR EXISTS (
           SELECT 1 FROM card_collection h WHERE h.card_kind = 'moment' AND h.card_ref = CAST(c.id AS TEXT))
         ORDER BY c.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    for id in ids {
        if queue(&mut tx, id, now).await? {
            report.queued += 1;
        }
    }
    tx.commit().await?;

    // The replays are read outside any transaction; each update checks the job is still the one read.
    type Row = (i64, i64, i64, i64, String, i64, String, Option<i64>, Option<i64>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT j.moment_id, j.game_id, j.side, j.event_frame, j.state, g.set_id, g.replay_sha256, g.port_a,
             g.port_b, g.last_frame
         FROM card_clips j JOIN ladder_games g ON g.id = j.game_id
         WHERE (j.state = 'queued' AND j.from_frame IS NULL) OR (j.state = 'none' AND j.reason = 'no_replay')
         ORDER BY j.moment_id",
    )
    .fetch_all(&state.db)
    .await?;
    for (id, game, side, start, was, set_id, sha, port_a, port_b, last_frame) in rows {
        let path = state.cfg.replay_dir.join("ladder").join(set_id.to_string()).join(format!("{sha}.slp"));
        let start = i32::try_from(start).unwrap_or(i32::MAX);
        let last_frame = i32::try_from(last_frame).unwrap_or(i32::MAX);
        let hit = match (port_a, port_b) {
            (Some(pa), Some(pb)) => {
                let p = usize::from(if side == 0 { pa > pb } else { pb > pa });
                read_hit(&path, start, p).await
            }
            _ => None,
        };
        match hit {
            Some(hit) => {
                let (from, to) = window(start, hit, last_frame);
                let done = sqlx::query(concat!(
                    "UPDATE card_clips SET state = 'queued', reason = NULL, from_frame = ?, to_frame = ?,
                         updated_at = ? WHERE ",
                    still!()
                ))
                .bind(from)
                .bind(to)
                .bind(now)
                .bind(id)
                .bind(game)
                .bind(side)
                .bind(start)
                .execute(&state.db)
                .await?;
                report.windowed += done.rows_affected() as usize;
            }
            None if was == "queued" => {
                let done = sqlx::query(concat!(
                    "UPDATE card_clips SET state = 'none', reason = 'no_replay', updated_at = ? WHERE ",
                    still!()
                ))
                .bind(now)
                .bind(id)
                .bind(game)
                .bind(side)
                .bind(start)
                .execute(&state.db)
                .await?;
                report.no_replay += done.rows_affected() as usize;
            }
            None => {}
        }
    }
    Ok(report)
}

/// The Slippi frame of the hit of the move player `p` (0 the lower port) started on `start`, from
/// the replay at `path` ([`hit_at`]); `None` when it cannot be read or lacks that frame.
async fn read_hit(path: &std::path::Path, start: i32, p: usize) -> Option<i32> {
    let bytes = tokio::fs::read(path).await.ok()?;
    tokio::task::spawn_blocking(move || replay::frames(&bytes).ok().and_then(|f| hit_at(&f, start, p)))
        .await
        .ok()
        .flatten()
        .map(|(hit, _facing)| hit)
}

// --- Worker keys ---

/// What every worker key starts with.
pub const KEY_PREFIX: &str = "cw_";
/// Longest worker key label, in characters.
pub const MAX_LABEL_CHARS: usize = 40;

fn off() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such route")
}

/// Every clip route answers 404 without `[ladder]`. An extractor, so the check comes before any
/// key check (a server without the ladder has no clip routes at all).
pub struct LadderOn;

impl FromRequestParts<AppState> for LadderOn {
    type Rejection = ApiError;

    async fn from_request_parts(_parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        state.cfg.ladder.as_ref().map(|_| LadderOn).ok_or_else(off)
    }
}

/// A clip render worker: `Authorization: Bearer cw_<64 hex>`, a live (unrevoked) key of
/// `clip_worker_keys`, whose `last_used_at` is set. 404 without `[ladder]`; 401 `{"error"}` for
/// anything else. The organiser's signature headers are never looked at: an organiser key is not
/// a worker key.
pub struct ClipWorker {
    pub key_id: i64,
}

/// The secret of `Authorization: Bearer cw_<64 lowercase hex>`, or `None`.
fn bearer_key(parts: &Parts) -> Option<&str> {
    let key = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")?;
    let hex = key.strip_prefix(KEY_PREFIX)?;
    (hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then_some(key)
}

impl FromRequestParts<AppState> for ClipWorker {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        LadderOn::from_request_parts(parts, state).await?;
        let refused = || ApiError::new(StatusCode::UNAUTHORIZED, "a clip worker key is required");
        let Some(key) = bearer_key(parts) else {
            if let Some(dropped) = crate::logging::throttle("clips.no_worker_key") {
                tracing::info!(path = %parts.uri.path(), dropped, "clip worker route without a worker key");
            }
            return Err(refused());
        };
        let id: Option<i64> = sqlx::query_scalar(
            "UPDATE clip_worker_keys SET last_used_at = ? WHERE key_sha256 = ? AND revoked_at IS NULL RETURNING id",
        )
        .bind(now_unix())
        .bind(sha256_hex(key))
        .fetch_optional(&state.db)
        .await?;
        match id {
            Some(key_id) => Ok(ClipWorker { key_id }),
            None => {
                if let Some(dropped) = crate::logging::throttle("clips.bad_worker_key") {
                    tracing::warn!(path = %parts.uri.path(), dropped, "unknown or revoked clip worker key");
                }
                Err(refused())
            }
        }
    }
}

#[derive(Deserialize)]
struct KeyReq {
    label: String,
}

/// `POST /v1/admin/clips/keys {"label"}` (organiser; `autobracket admin clips key add <label>`) →
/// `{"id", "key": "cw_<64 hex>"}`. The key is shown this once and kept as its SHA-256. The label
/// (trimmed) is 1–[`MAX_LABEL_CHARS`] characters with no control characters, else 400 `bad_label`.
pub async fn add_key_route(
    State(state): State<AppState>,
    _on: LadderOn,
    to: To,
) -> Result<Json<Value>, ApiError> {
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_label", "label: 1 to 40 characters");
    let req: KeyReq = serde_json::from_slice(&to.body).map_err(|_| bad())?;
    let label = req.label.trim();
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS || label.chars().any(char::is_control) {
        return Err(bad());
    }
    let mut secret = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let key = format!("{KEY_PREFIX}{}", hex::encode(secret));
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO clip_worker_keys (label, key_sha256, created_at) VALUES (?, ?, ?) RETURNING id",
    )
    .bind(label)
    .bind(sha256_hex(&key))
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    let target = id.to_string();
    audit::record(&mut tx, &Actor::Key(to.key), "clips.key.add", Some(&target), Some(json!({ "label": label })))
        .await?;
    tx.commit().await?;
    tracing::info!(key_id = id, "clip worker key added");
    Ok(Json(json!({ "id": id, "key": key })))
}

/// `DELETE /v1/admin/clips/keys/{id}` (organiser; `autobracket admin clips key revoke <id>`) →
/// `{"id", "revoked": true}`; revoking again keeps (and audits) only the first time. 404 no such key.
pub async fn revoke_key_route(
    State(state): State<AppState>,
    _on: LadderOn,
    Path(id): Path<i64>,
    to: To,
) -> Result<Json<Value>, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let revoked = sqlx::query("UPDATE clip_worker_keys SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
        .bind(now_unix())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if revoked.rows_affected() == 0 {
        let known: Option<i64> = sqlx::query_scalar("SELECT id FROM clip_worker_keys WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        if known.is_none() {
            return Err(ApiError::new(StatusCode::NOT_FOUND, "no such worker key"));
        }
        // Already revoked: the first time stands, and is the one audited.
        return Ok(Json(json!({ "id": id, "revoked": true })));
    }
    audit::record(&mut tx, &Actor::Key(to.key), "clips.key.revoke", Some(&id.to_string()), None).await?;
    tx.commit().await?;
    tracing::info!(key_id = id, "clip worker key revoked");
    Ok(Json(json!({ "id": id, "revoked": true })))
}

/// `POST /v1/admin/clips/backfill` (organiser; `autobracket admin clips backfill`): runs [`sweep`]
/// now → `{"queued", "windowed", "no_replay"}`. Workers claim moment cards of the newest season
/// first (Task 4's claim order), so a backfill of old seasons waits behind new cards.
pub async fn backfill_route(
    State(state): State<AppState>,
    _on: LadderOn,
    to: To,
) -> Result<Json<Value>, ApiError> {
    let r = sweep(&state, now_unix()).await?;
    let out = json!({ "queued": r.queued, "windowed": r.windowed, "no_replay": r.no_replay });
    let mut conn = state.db.acquire().await?;
    audit::record(&mut conn, &Actor::Key(to.key), "clips.backfill", None, Some(out.clone())).await?;
    Ok(Json(out))
}

/// The clip worker routes (`/v1/clips/*`).
pub fn router() -> Router<AppState> {
    // TODO(Task 4): claim is a stub for the key check; Task 4 adds the real claim (slots, caps,
    // leases, order) and the heartbeat, replay, upload and fail routes.
    Router::new().route("/v1/clips/claim", post(claim_stub))
}

/// `POST /v1/clips/claim` until Task 4: a live worker key gets `{"jobs": []}`.
async fn claim_stub(_worker: ClipWorker) -> Json<Value> {
    Json(json!({ "jobs": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_leads_one_second_and_trails_one_and_a_half() {
        assert_eq!(window(1000, 1004, 5000), (940, 1094));
        assert_eq!(window(-100, -96, 5000), (-123, -6)); // clamped to the first frame
        assert_eq!(window(1000, 1600, 5000), (940, 1420)); // capped at 480 frames
        assert_eq!(window(1000, 1004, 1050), (940, 1050)); // clamped to the game's end
    }

    #[test]
    fn clip_states_round_trip() {
        for s in [ClipState::Queued, ClipState::Rendering, ClipState::Ready, ClipState::None] {
            assert_eq!(ClipState::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(ClipState::parse("done"), None);
    }
}
