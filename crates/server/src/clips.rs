//! Clip jobs (specs `2026-12-07-card-inspect-page-design.md` and `2026-12-11-ladder-highlights-design.md`;
//! operator notes in `docs/ladder.md` "Card pages and clips", routes in `docs/api.md` section 9): one
//! `clip_jobs` table for every clip a worker renders from a game's replay. A job's [`JobKind`] is `card`
//! (one per moment card that someone holds or a pack has given out; `ref_id` the moment) or `highlight`
//! (`ref_id` the highlight, [`crate::highlights`]). Migrated card jobs kept `id = moment` (migration
//! 0042), so their files kept their names. Move and whiff cards get no clip.
//!
//! - **Jobs.** [`queue`] adds (or, when the moment changed, resets) a card job;
//!   [`packs::grant`](crate::packs::grant) calls it for a pack's moment slot. [`sweep`] runs after
//!   each move-stats tick ([`crate::moments::after_tick`]) and on `clips backfill`: it queues every
//!   granted or held moment, then reads each new job's replay for its frame [`window`]; a job whose
//!   replay is missing or unreadable waits as `none`/`no_replay` until the replay is back.
//! - **Worker keys.** [`ClipWorker`] (`Bearer cw_<64 hex>`, `clip_worker_keys`), issued and
//!   revoked by the organiser ([`add_key_route`], [`revoke_key_route`]); never an organiser key.
//! - **Worker API** (many machines). [`claim_route`] (slots and caps, newest season first),
//!   [`heartbeat_route`] (a [`LEASE_SECS`] lease renewed every [`HEARTBEAT_SECS`]),
//!   [`replay_route`], [`upload_route`] (idempotent once `ready`; written to
//!   `<replay_dir>/`[`CLIP_DIR`]), [`fail_route`] (`not_exact` retried once per engine build via
//!   `clip_job_engines`; [`MAX_ATTEMPTS`]), and [`workers_route`] for organisers.
//! - **Serving.** [`clip_route`] (`/cards/clip/{moment}.mp4`): single byte ranges, `ETag` the
//!   sha, only while the job is `ready` for the moment's current game, side and frame, and
//!   [`visible`] (the recap rule) says so.
//!
//! The render worker itself lives in the workspace repo and is pending (plan Tasks 10-11).

use axum::body::{Body, Bytes};
use axum::extract::rejection::PathRejection;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use tokio::io::{AsyncReadExt, AsyncSeekExt};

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

/// What a clip job is of (`clip_jobs.job_kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// A moment card's clip; `ref_id` is the moment.
    Card,
    /// A ladder highlight; `ref_id` is the highlight.
    Highlight,
}

impl JobKind {
    pub fn as_str(self) -> &'static str {
        match self {
            JobKind::Card => "card",
            JobKind::Highlight => "highlight",
        }
    }

    pub fn parse(s: &str) -> Option<JobKind> {
        [JobKind::Card, JobKind::Highlight].into_iter().find(|k| k.as_str() == s)
    }
}

/// Claim priority (`clip_jobs.prio`, lowest first): a player's own clip.
pub const PRIO_PLAYER: i64 = 0;
/// Claim priority: an automatic highlight.
pub const PRIO_AUTO: i64 = 1;
/// Claim priority: a moment card's clip.
pub const PRIO_CARD: i64 = 2;

/// The id of moment `moment`'s card job, if it has one.
pub(crate) async fn card_job(conn: &mut SqliteConnection, moment: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM clip_jobs WHERE job_kind = 'card' AND ref_id = ?")
        .bind(moment)
        .fetch_optional(conn)
        .await
}

/// A clip job's state (`clip_jobs.state`).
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
/// was queued for, when it is reset to `queued` with no window, no attempts, no claim, no file and
/// no `not_exact` engines (`clip_job_engines`): a new job (→ true). An unknown moment → false.
pub async fn queue(conn: &mut SqliteConnection, moment: i64, now: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i64, i64, i64, i64, i64)> =
        sqlx::query_as("SELECT account_id, season_id, game_id, side, frame FROM card_moments WHERE id = ?")
            .bind(moment)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((account, season, game, side, frame)) = row else { return Ok(false) };
    let added = sqlx::query(
        "INSERT INTO clip_jobs (job_kind, ref_id, prio, card_account, season_id, game_id, side, event_frame, state,
             created_at, updated_at) VALUES ('card', ?, ?, ?, ?, ?, ?, ?, 'queued', ?, ?)
         ON CONFLICT (job_kind, ref_id) DO NOTHING",
    )
    .bind(moment)
    .bind(PRIO_CARD)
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
        "UPDATE clip_jobs SET card_account = ?, season_id = ?, game_id = ?, side = ?, event_frame = ?,
             from_frame = NULL, to_frame = NULL, state = 'queued', reason = NULL, attempts = 0, engine = NULL,
             claimed_by = NULL, claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL, poster = NULL,
             skin_map = json_object('v', 1, 'ports', json('[]')), retail_only = 0, updated_at = ?
         WHERE job_kind = 'card' AND ref_id = ? AND (game_id <> ? OR side <> ? OR event_frame <> ?)",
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
    if reset.rows_affected() != 1 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM clip_job_skins WHERE job_id = (SELECT id FROM clip_jobs WHERE job_kind = 'card' AND ref_id = ?)")
        .bind(moment)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "DELETE FROM clip_job_engines
         WHERE job_id = (SELECT id FROM clip_jobs WHERE job_kind = 'card' AND ref_id = ?)",
    )
    .bind(moment)
    .execute(&mut *conn)
    .await?;
    Ok(true)
}

/// Withdraw every render containing a revoked player's skin or a revoked skin (including
/// defaults). Called inside the consent/review write transaction. Clearing provenance makes
/// repeated revocations a no-op; retail_only keeps subsequent claims retail even if consent
/// or approval is restored before the replacement finishes.
pub async fn revoke_skins(
    conn: &mut SqliteConnection,
    account: Option<i64>,
    skin: Option<i64>,
    now: i64,
) -> Result<(), sqlx::Error> {
    let jobs: Vec<i64> = sqlx::query_scalar(
        "UPDATE clip_jobs SET state = 'queued', reason = NULL, attempts = 0, engine = NULL,
             claimed_by = NULL, claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL,
             poster = NULL, retail_only = 1, skin_map = json_object('v', 1, 'ports', json('[]')), updated_at = ?
         WHERE id IN (SELECT job_id FROM clip_job_skins WHERE account_id = ? OR skin_id = ?)
         RETURNING id",
    )
    .bind(now)
    .bind(account)
    .bind(skin)
    .fetch_all(&mut *conn)
    .await?;
    for job in jobs {
        sqlx::query("DELETE FROM clip_job_engines WHERE job_id = ?").bind(job).execute(&mut *conn).await?;
        sqlx::query("DELETE FROM clip_job_skins WHERE job_id = ?").bind(job).execute(&mut *conn).await?;
    }
    Ok(())
}

/// Save both the public worker map and the actual port owner for player skins. Default skins
/// have no player provenance: only approval revocation invalidates those renders.
async fn render_skins(conn: &mut SqliteConnection, job: i64, game: i64) -> Result<Value, sqlx::Error> {
    let retail: bool = sqlx::query_scalar("SELECT retail_only FROM clip_jobs WHERE id = ?")
        .bind(job).fetch_one(&mut *conn).await?;
    let ports = if retail { Vec::new() } else {
        crate::skins::rules::for_game_id(conn, game).await?.unwrap_or_default()
    };
    let map = crate::skins::routes::map_json(&ports);
    sqlx::query("DELETE FROM clip_job_skins WHERE job_id = ?").bind(job).execute(&mut *conn).await?;
    for p in &ports {
        let Some(skin) = p.shown.skin() else { continue };
        let owner: Option<i64> = if matches!(&p.shown, crate::skins::rules::Shown::Player(_)) {
            sqlx::query_scalar(
                "SELECT CASE WHEN g.port_a = ? THEN s.a WHEN g.port_b = ? THEN s.b END
                 FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE g.id = ?",
            )
            .bind(p.port).bind(p.port).bind(game).fetch_one(&mut *conn).await?
        } else { None };
        sqlx::query("INSERT INTO clip_job_skins (job_id, port, skin_id, account_id) VALUES (?, ?, ?, ?)")
            .bind(job).bind(p.port).bind(skin.id).bind(owner).execute(&mut *conn).await?;
    }
    sqlx::query("UPDATE clip_jobs SET skin_map = ? WHERE id = ?")
        .bind(map.to_string()).bind(job).execute(conn).await?;
    Ok(map)
}

/// Queues highlight `highlight`'s render: a `highlight` job (`ref_id` the highlight) with its
/// set's season, its game, side and window, `prio` [`PRIO_PLAYER`] for a player clip and
/// [`PRIO_AUTO`] otherwise, `queued`. Idempotent: an existing job is left as it is. Returns the
/// job id.
pub async fn queue_highlight(conn: &mut SqliteConnection, highlight: i64, now: i64) -> Result<i64, sqlx::Error> {
    sqlx::query(
        "INSERT INTO clip_jobs (job_kind, ref_id, prio, season_id, game_id, side, from_frame, to_frame, state,
             created_at, updated_at)
         SELECT 'highlight', h.id, CASE h.kind WHEN 'player' THEN ? ELSE ? END, s.season_id, h.game_id,
             h.subject_side, h.from_frame, h.to_frame, 'queued', ?, ?
         FROM highlights h JOIN ladder_sets s ON s.id = h.set_id WHERE h.id = ?
         ON CONFLICT (job_kind, ref_id) DO NOTHING",
    )
    .bind(PRIO_PLAYER)
    .bind(PRIO_AUTO)
    .bind(now)
    .bind(now)
    .bind(highlight)
    .execute(&mut *conn)
    .await?;
    sqlx::query_scalar("SELECT id FROM clip_jobs WHERE job_kind = 'highlight' AND ref_id = ?")
        .bind(highlight)
        .fetch_one(conn)
        .await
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
        "job_kind = 'card' AND ref_id = ? AND game_id = ? AND side = ? AND event_frame = ?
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
        "SELECT j.ref_id, j.game_id, j.side, j.event_frame, j.state, g.set_id, g.replay_sha256, g.port_a,
             g.port_b, g.last_frame
         FROM clip_jobs j JOIN ladder_games g ON g.id = j.game_id
         WHERE j.job_kind = 'card'
           AND ((j.state = 'queued' AND j.from_frame IS NULL) OR (j.state = 'none' AND j.reason = 'no_replay'))
         ORDER BY j.ref_id",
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
                    "UPDATE clip_jobs SET state = 'queued', reason = NULL, from_frame = ?, to_frame = ?,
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
                    "UPDATE clip_jobs SET state = 'none', reason = 'no_replay', updated_at = ? WHERE ",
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
/// (trimmed) is 1–[`MAX_LABEL_CHARS`] printable characters
/// ([`is_printable_within`](crate::logging::is_printable_within): no controls, no bidi overrides),
/// else 400 `bad_label`.
pub async fn add_key_route(
    State(state): State<AppState>,
    _on: LadderOn,
    to: To,
) -> Result<Json<Value>, ApiError> {
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_label", "label: 1 to 40 characters");
    let req: KeyReq = serde_json::from_slice(&to.body).map_err(|_| bad())?;
    let label = req.label.trim();
    if label.is_empty() || !crate::logging::is_printable_within(label, MAX_LABEL_CHARS) {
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
/// first ([`claim_route`]), so a backfill of old seasons waits behind new cards.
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

// --- The worker API (many machines) ---

/// How long a claim lasts without a heartbeat, in seconds.
pub const LEASE_SECS: i64 = 120;
/// How often a worker sends its heartbeat, in seconds.
pub const HEARTBEAT_SECS: i64 = 30;
/// Failed renders (`encoder`, `error`) before a job is `none`/`failed`.
pub const MAX_ATTEMPTS: i64 = 3;
/// What a worker must advertise (`caps`) to be given a moment job: GPU rendering and NVENC.
pub const MOMENT_NEEDS: [&str; 2] = ["gpu", "nvenc"];
/// What a worker must advertise to be given a highlight job: [`MOMENT_NEEDS`] and `highlight`
/// (it knows the job routes, 1080p renders and posters). A worker without it is given card jobs
/// only, in the shape it knows (by moment).
pub const HIGHLIGHT_NEEDS: [&str; 3] = ["gpu", "nvenc", "highlight"];
/// Largest poster frame a worker may upload, in bytes.
pub const POSTER_MAX_BYTES: usize = 512 << 10;
/// Largest body the poster route reads; [`POSTER_MAX_BYTES`] is checked inside.
const POSTER_BODY_CAP: usize = POSTER_MAX_BYTES + (64 << 10);
/// Most render slots a worker may advertise.
pub const MAX_SLOTS: i64 = 8;
/// Largest body the upload route reads; the configured `clip_max_bytes` is checked inside.
pub const UPLOAD_BODY_CAP: usize = 64 << 20;
/// Where clips are kept, under `replay_dir` (beside the replays, kept as long as they are).
pub const CLIP_DIR: &str = "ladder-clips";
/// The kind of every job [`claim_route`] hands out today; a later full-game kind sorts after it.
pub const KIND_MOMENT: &str = "moment";

const MAX_CAPS: usize = 16;
const MAX_CAP_CHARS: usize = 32;
const MAX_HEARTBEAT_JOBS: usize = 32;

/// What a worker advertises on every claim and heartbeat.
#[derive(Deserialize)]
struct Advert {
    engine: String,
    slots: i64,
    caps: Vec<String>,
}

/// An [`Advert`] that passed [`Advert::check`]: the engine lowercased, the caps without repeats
/// (in the order sent) as JSON text.
struct Checked {
    engine: String,
    slots: i64,
    caps: Vec<String>,
    caps_json: String,
}

fn bad_request(msg: &str) -> ApiError {
    ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", msg)
}

fn lease_lost() -> ApiError {
    ApiError::coded(StatusCode::CONFLICT, "lease", "this worker does not hold the job's lease")
}

impl Advert {
    /// `engine` 12–64 hex digits; `slots` 0–[`MAX_SLOTS`]; at most 16 caps of 1–32 of `a-z 0-9 _ -`.
    fn check(self) -> Result<Checked, ApiError> {
        let e = &self.engine;
        if !(12..=64).contains(&e.len()) || !e.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(bad_request("engine: 12 to 64 hex digits"));
        }
        if !(0..=MAX_SLOTS).contains(&self.slots) {
            return Err(bad_request("slots: 0 to 8"));
        }
        let cap_ok = |c: &String| {
            (1..=MAX_CAP_CHARS).contains(&c.len())
                && c.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
        };
        if self.caps.len() > MAX_CAPS || !self.caps.iter().all(cap_ok) {
            return Err(bad_request("caps: at most 16 names of a-z, 0-9, _ and -"));
        }
        let mut caps: Vec<String> = Vec::with_capacity(self.caps.len());
        for c in self.caps {
            if !caps.contains(&c) {
                caps.push(c);
            }
        }
        let caps_json = serde_json::to_string(&caps).map_err(ApiError::internal)?;
        Ok(Checked { engine: self.engine.to_ascii_lowercase(), slots: self.slots, caps, caps_json })
    }
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|_| bad_request("invalid request body"))
}

/// A moment id from the path (the card routes); anything else is no such job (404).
fn moment_of(path: Result<Path<i64>, PathRejection>) -> Result<i64, ApiError> {
    path.map(|Path(m)| m).map_err(|_| no_job())
}

/// A job id from the path (the job routes); anything else is no such job (404).
fn job_of(path: Result<Path<i64>, PathRejection>) -> Result<i64, ApiError> {
    path.map(|Path(j)| j).map_err(|_| no_job())
}

fn no_job() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such clip job")
}

/// The card job of moment `moment`, if any.
async fn card_job_of(state: &AppState, moment: i64) -> Result<Option<i64>, ApiError> {
    let mut conn = state.db.acquire().await?;
    Ok(card_job(&mut conn, moment).await?)
}

/// Stores what the worker advertised and when (a claim or heartbeat is a heartbeat).
async fn advertise(conn: &mut SqliteConnection, key: i64, ad: &Checked, now: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE clip_worker_keys SET caps = ?, slots = ?, engine = ?, last_heartbeat_at = ? WHERE id = ?",
    )
    .bind(&ad.caps_json)
    .bind(ad.slots)
    .bind(&ad.engine)
    .bind(now)
    .bind(key)
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether worker `key` holds the live lease on job `job` (`rendering`, claimed by it, claimed
/// or last heartbeat within [`LEASE_SECS`]).
async fn holds(conn: &mut SqliteConnection, key: i64, job: i64, now: i64) -> Result<bool, sqlx::Error> {
    let held: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM clip_jobs WHERE id = ? AND state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
    )
    .bind(job)
    .bind(key)
    .bind(now - LEASE_SECS)
    .fetch_optional(conn)
    .await?;
    Ok(held.is_some())
}

// A highlight job (alias `j`) neither of whose players would let any use show it
// ([`crate::highlights::Prefs::renders`]): it is not rendered.
macro_rules! nothing_renders {
    () => {
        "SELECT 1 FROM highlights h JOIN ladder_sets s ON s.id = h.set_id JOIN accounts x ON x.id IN (s.a, s.b)
         WHERE j.job_kind = 'highlight' AND h.id = j.ref_id
           AND x.hl_list = 0 AND x.hl_share = 0 AND x.hl_feature = 0 AND x.hl_twitch = 0"
    };
}

/// `POST /v1/clips/claim {"engine", "slots", "caps"}` (clip worker) → `{"jobs": [...]}`. A worker
/// with every one of [`HIGHLIGHT_NEEDS`] gets card and highlight jobs as `{"job", "job_kind",
/// "moment" (a card's moment, else null), "game_id", "port", "from", "to", "kind", "replay"
/// (`/v1/clips/jobs/{job}/replay`), "skins", "lease_secs", "heartbeat_secs"}`; any other worker gets
/// card jobs only, as `{"moment", "game_id", "port", "from", "to", "kind", "replay"
/// (`/v1/clips/{moment}/replay`), "skins", "lease_secs", "heartbeat_secs"}`. `skins` is the game's
/// skin render map (`skins::routes::map_json`, verified reports only; `ports` is empty when every
/// port is retail). The advert is stored first (a
/// claim is a heartbeat, `slots: 0` too).
/// Hands out at most `slots` minus the leases this key holds, none to a worker lacking any of
/// [`MOMENT_NEEDS`]. A job is one that is `queued` with its window, `rendering` with a lease
/// older than [`LEASE_SECS`], or `none`/`not_exact` with its window and never found not exact on
/// this engine (`clip_job_engines`). A highlight job is not handed out while either of its
/// players has every use Off (nothing could show it). Order: `prio` (player clips, then automatic highlights, then
/// cards), the newest season first, then cards by moment and highlights newest first.
/// Each is taken in the one write transaction with an `UPDATE` conditional on the state and claim
/// it was seen with. Taking over a lease that ran out counts an attempt; at [`MAX_ATTEMPTS`] the
/// job becomes `none`/`failed` instead and the claim goes on to the next one.
pub async fn claim_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let ad = parse::<Advert>(&body)?.check()?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    advertise(&mut tx, worker.key_id, &ad, now).await?;
    let able = MOMENT_NEEDS.iter().all(|n| ad.caps.iter().any(|c| c == n));
    let new = HIGHLIGHT_NEEDS.iter().all(|n| ad.caps.iter().any(|c| c == n));
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM clip_jobs WHERE state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
    )
    .bind(worker.key_id)
    .bind(now - LEASE_SECS)
    .fetch_one(&mut *tx)
    .await?;
    let mut jobs = Vec::new();
    let mut want = if able { (ad.slots - held).max(0) } else { 0 };
    while want > 0 {
        type Seen = (i64, String, i64, String, Option<i64>, i64, i64, i64, i64, i64, Option<i64>, Option<i64>);
        let seen: Option<Seen> = sqlx::query_as(concat!(
            "SELECT j.id, j.job_kind, j.ref_id, j.state, j.claimed_at, j.attempts, j.game_id, j.side, j.from_frame,
                 j.to_frame, g.port_a, g.port_b
             FROM clip_jobs j JOIN ladder_games g ON g.id = j.game_id
             WHERE (j.job_kind = 'card' OR ?)
               AND NOT EXISTS (",
            nothing_renders!(),
            ")
               AND NOT EXISTS (SELECT 1 FROM highlights h JOIN ladder_sets hs ON hs.id = h.set_id
                               WHERE j.job_kind = 'highlight' AND h.id = j.ref_id
                                 AND (h.hidden_at IS NOT NULL OR hs.state <> 'done'))
               AND ((j.state = 'queued' AND j.from_frame IS NOT NULL AND j.to_frame IS NOT NULL)
                OR (j.state = 'rendering' AND j.claimed_at < ?)
                OR (j.state = 'none' AND j.reason = 'not_exact'
                    AND NOT EXISTS (SELECT 1 FROM clip_job_engines e WHERE e.job_id = j.id AND e.engine = ?)
                    AND j.from_frame IS NOT NULL AND j.to_frame IS NOT NULL))
             ORDER BY j.prio, j.season_id DESC, CASE j.job_kind WHEN 'card' THEN j.ref_id ELSE -j.id END
             LIMIT 1",
        ))
        .bind(new)
        .bind(now - LEASE_SECS)
        .bind(&ad.engine)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((job, kind, ref_id, was, was_at, attempts, game, side, from, to, port_a, port_b)) = seen else {
            break;
        };
        // A lease that ran out is an attempt that did not finish.
        let attempts = if was == "rendering" { attempts + 1 } else { attempts };
        if attempts >= MAX_ATTEMPTS {
            let gave_up = sqlx::query(
                "UPDATE clip_jobs SET state = 'none', reason = 'failed', attempts = ?, claimed_by = NULL,
                     claimed_at = NULL, updated_at = ?
                 WHERE id = ? AND state = ? AND claimed_at IS ?",
            )
            .bind(attempts)
            .bind(now)
            .bind(job)
            .bind(&was)
            .bind(was_at)
            .execute(&mut *tx)
            .await?;
            if gave_up.rows_affected() != 1 {
                // Cannot happen inside one immediate transaction; stop rather than loop.
                break;
            }
            tracing::info!(job, attempts, "clip job failed: its leases ran out");
            continue;
        }
        let took = sqlx::query(
            "UPDATE clip_jobs SET state = 'rendering', reason = NULL, attempts = ?, claimed_by = ?, claimed_at = ?,
                 engine = ?, updated_at = ?
             WHERE id = ? AND state = ? AND claimed_at IS ?",
        )
        .bind(attempts)
        .bind(worker.key_id)
        .bind(now)
        .bind(&ad.engine)
        .bind(now)
        .bind(job)
        .bind(&was)
        .bind(was_at)
        .execute(&mut *tx)
        .await?;
        if took.rows_affected() != 1 {
            // Cannot happen inside one immediate transaction; stop rather than loop.
            break;
        }
        let port = if side == 0 { port_a } else { port_b };
        let card = kind == JobKind::Card.as_str();
        // Which skin each port of the game shows (the render map, `crate::skins`): approved skins of
        // players who show them, proven to be their port's. A port that stays retail is not listed,
        // and a worker that does not know the key ignores it.
        let skins = render_skins(&mut tx, job, game).await?;
        jobs.push(if new {
            json!({
                "job": job,
                "job_kind": kind,
                "moment": if card { Some(ref_id) } else { None },
                "game_id": game,
                "port": port,
                "from": from,
                "to": to,
                "kind": KIND_MOMENT,
                "replay": format!("/v1/clips/jobs/{job}/replay"),
                "skins": skins,
                "lease_secs": LEASE_SECS,
                "heartbeat_secs": HEARTBEAT_SECS,
            })
        } else {
            json!({
                "moment": ref_id,
                "game_id": game,
                "port": port,
                "from": from,
                "to": to,
                "kind": KIND_MOMENT,
                "replay": format!("/v1/clips/{ref_id}/replay"),
                "skins": skins,
                "lease_secs": LEASE_SECS,
                "heartbeat_secs": HEARTBEAT_SECS,
            })
        });
        want -= 1;
    }
    tx.commit().await?;
    for j in &jobs {
        tracing::info!(key_id = worker.key_id, job = %j["job"], moment = %j["moment"], "clip job claimed");
    }
    Ok(Json(json!({ "jobs": jobs })))
}

#[derive(Deserialize)]
struct HeartbeatReq {
    /// Card jobs by moment (workers without the job routes).
    #[serde(default)]
    jobs: Vec<i64>,
    /// Any jobs by job id.
    #[serde(default)]
    job_ids: Option<Vec<i64>>,
    #[serde(flatten)]
    advert: Advert,
}

/// `ids` without repeats, in the order sent.
fn unique(ids: Vec<i64>) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::with_capacity(ids.len());
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `POST /v1/clips/heartbeat {"jobs": [moment…], "job_ids": [job…], "engine", "slots", "caps"}`
/// (clip worker; both lists optional, at most [`MAX_HEARTBEAT_JOBS`] ids in all) →
/// `{"held": [...], "lost": [...]}` for `jobs` (each moment's card job), and, when `job_ids` was
/// sent, `{"held_jobs": [...], "lost_jobs": [...]}` for it. Renews the lease (`claimed_at = now`)
/// of each listed job this key still holds live; every other listed id is lost (a lease that ran
/// out, or one another worker took, is never revived), and the worker stops those renders.
/// Stores the advert.
pub async fn heartbeat_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let req: HeartbeatReq = parse(&body)?;
    let ad = req.advert.check()?;
    if req.jobs.len() + req.job_ids.as_ref().map_or(0, Vec::len) > MAX_HEARTBEAT_JOBS {
        return Err(bad_request("jobs: at most 32"));
    }
    let ids = unique(req.jobs);
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    advertise(&mut tx, worker.key_id, &ad, now).await?;
    let (mut held, mut lost) = (Vec::new(), Vec::new());
    for id in ids {
        let renewed = sqlx::query(
            "UPDATE clip_jobs SET claimed_at = ?
             WHERE job_kind = 'card' AND ref_id = ? AND state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
        )
        .bind(now)
        .bind(id)
        .bind(worker.key_id)
        .bind(now - LEASE_SECS)
        .execute(&mut *tx)
        .await?;
        if renewed.rows_affected() == 1 {
            held.push(id);
        } else {
            lost.push(id);
        }
    }
    let mut by_job = None;
    if let Some(job_ids) = req.job_ids {
        let (mut held, mut lost) = (Vec::new(), Vec::new());
        for id in unique(job_ids) {
            let renewed = sqlx::query(
                "UPDATE clip_jobs SET claimed_at = ?
                 WHERE id = ? AND state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
            )
            .bind(now)
            .bind(id)
            .bind(worker.key_id)
            .bind(now - LEASE_SECS)
            .execute(&mut *tx)
            .await?;
            if renewed.rows_affected() == 1 {
                held.push(id);
            } else {
                lost.push(id);
            }
        }
        by_job = Some((held, lost));
    }
    tx.commit().await?;
    if !lost.is_empty() || by_job.as_ref().is_some_and(|(_, l)| !l.is_empty()) {
        let lost_jobs = by_job.as_ref().map(|(_, l)| l.clone()).unwrap_or_default();
        tracing::info!(key_id = worker.key_id, lost = ?lost, lost_jobs = ?lost_jobs, "clip worker lost leases");
    }
    let mut out = json!({ "held": held, "lost": lost });
    if let Some((held_jobs, lost_jobs)) = by_job {
        out["held_jobs"] = json!(held_jobs);
        out["lost_jobs"] = json!(lost_jobs);
    }
    Ok(Json(out))
}

/// `GET /v1/clips/{moment}/replay` (clip worker): the moment's card job's `.slp`,
/// `application/octet-stream`. 404 unless this key holds the job's live lease (and the replay is
/// on disk).
pub async fn replay_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, ApiError> {
    let moment = moment_of(path)?;
    let job = card_job_of(&state, moment).await?.ok_or_else(no_job)?;
    replay_of(&state, worker.key_id, job).await
}

/// `GET /v1/clips/jobs/{job}/replay` (clip worker): the job's `.slp`, as [`replay_route`].
pub async fn job_replay_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
) -> Result<Response, ApiError> {
    let job = job_of(path)?;
    replay_of(&state, worker.key_id, job).await
}

/// Job `job`'s replay for the worker `key` holding its live lease, else 404.
async fn replay_of(state: &AppState, key: i64, job: i64) -> Result<Response, ApiError> {
    let now = now_unix();
    // The file comes only from the job's game row, never from the request.
    let row: Option<(i64, String)> = sqlx::query_as(
        "SELECT g.set_id, g.replay_sha256 FROM clip_jobs j JOIN ladder_games g ON g.id = j.game_id
         WHERE j.id = ? AND j.state = 'rendering' AND j.claimed_by = ? AND j.claimed_at >= ?",
    )
    .bind(job)
    .bind(key)
    .bind(now - LEASE_SECS)
    .fetch_optional(&state.db)
    .await?;
    let (set_id, sha) = row.ok_or_else(no_job)?;
    if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(no_job());
    }
    let path = state.cfg.replay_dir.join("ladder").join(set_id.to_string()).join(format!("{sha}.slp"));
    let bytes = tokio::fs::read(&path).await.map_err(|_| no_job())?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}

/// Whether `body` starts as an ISO BMFF file: an `ftyp` box at offset 4 whose size fits.
fn is_mp4(body: &[u8]) -> bool {
    if body.len() < 8 || &body[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) as usize;
    (8..=body.len()).contains(&size)
}

/// The clip file of job `job` with content `sha`: `<job>-<sha[..12]>.mp4`.
pub fn clip_name(job: i64, sha: &str) -> String {
    format!("{job}-{}.mp4", &sha[..12])
}

/// The poster frame of job `job` with content `sha`: `<job>-<sha[..12]>.jpg`.
pub fn poster_name(job: i64, sha: &str) -> String {
    format!("{job}-{}.jpg", &sha[..12])
}

/// `PUT /v1/clips/{moment}` (clip worker): the upload of the moment's card job ([`upload_job`]) →
/// `{"moment", "state": "ready", "duplicate"}`.
pub async fn upload_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let moment = moment_of(path)?;
    // No card job: nobody holds a lease on it.
    let job = card_job_of(&state, moment).await?.ok_or_else(lease_lost)?;
    let duplicate = upload_job(&state, worker.key_id, job, &headers, &body).await?;
    Ok(Json(json!({ "moment": moment, "state": "ready", "duplicate": duplicate })))
}

/// `PUT /v1/clips/jobs/{job}` (clip worker): the job's clip ([`upload_job`]) →
/// `{"job", "state": "ready", "duplicate"}`.
pub async fn job_upload_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let job = job_of(path)?;
    let duplicate = upload_job(&state, worker.key_id, job, &headers, &body).await?;
    Ok(Json(json!({ "job": job, "state": "ready", "duplicate": duplicate })))
}

/// Whether `body` starts as a JPEG (an SOI marker, then a marker).
fn is_jpeg(body: &[u8]) -> bool {
    body.len() >= 4 && body[..3] == [0xFF, 0xD8, 0xFF]
}

/// Whether worker `key` may send job `job`'s poster: it holds the live lease, or it rendered the
/// job and the job is `ready`.
async fn may_post(conn: &mut SqliteConnection, key: i64, job: i64, now: i64) -> Result<bool, sqlx::Error> {
    let ok: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM clip_jobs WHERE id = ? AND claimed_by = ?
           AND ((state = 'rendering' AND claimed_at >= ?) OR state = 'ready')",
    )
    .bind(job)
    .bind(key)
    .bind(now - LEASE_SECS)
    .fetch_optional(conn)
    .await?;
    Ok(ok.is_some())
}

/// `PUT /v1/clips/jobs/{job}/poster` (clip worker), the body a JPEG, header `X-Clip-Sha256` →
/// `{"job", "poster"}`. Allowed while this key holds the live lease, or once the job it rendered
/// is `ready`, else 409 `lease`; 413 `too_large` over [`POSTER_MAX_BYTES`]; 400 `not_jpeg`;
/// 400 `sha`. Written as `<replay_dir>/ladder-clips/<job>-<sha[..12]>.jpg` (a temporary file
/// renamed while the write transaction checks again), named in the job's `poster`; any older
/// poster of the job is removed.
pub async fn poster_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let job = job_of(path)?;
    let now = now_unix();
    let mut conn = state.db.acquire().await?;
    if !may_post(&mut conn, worker.key_id, job, now).await? {
        return Err(lease_lost());
    }
    drop(conn);
    if body.len() > POSTER_MAX_BYTES {
        return Err(ApiError::coded(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "poster too large"));
    }
    if !is_jpeg(&body) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "not_jpeg", "not a jpeg"));
    }
    let sha = hex::encode(Sha256::digest(&body));
    let claimed = headers.get("x-clip-sha256").and_then(|v| v.to_str().ok()).map(str::to_ascii_lowercase);
    if claimed.as_deref() != Some(sha.as_str()) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "sha", "X-Clip-Sha256 is not the body's SHA-256"));
    }
    let dir = state.cfg.replay_dir.join(CLIP_DIR);
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let name = poster_name(job, &sha);
    let tmp = temp_path(&dir, job);
    if let Err(e) = tokio::fs::write(&tmp, &body).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(e));
    }
    let dest = dir.join(&name);
    let stored = async {
        let mut tx = begin_write(&state.db).await?;
        if !may_post(&mut tx, worker.key_id, job, now).await? {
            return Ok::<bool, ApiError>(false);
        }
        tokio::fs::rename(&tmp, &dest).await.map_err(ApiError::internal)?;
        let marked = async {
            sqlx::query("UPDATE clip_jobs SET poster = ?, updated_at = ? WHERE id = ?")
                .bind(&name)
                .bind(now)
                .bind(job)
                .execute(&mut *tx)
                .await?;
            remove_older(&dir, job, &name, ".jpg").await;
            tx.commit().await
        }
        .await;
        if let Err(e) = marked {
            let _ = tokio::fs::remove_file(&dest).await;
            return Err(e.into());
        }
        Ok(true)
    }
    .await;
    match stored {
        Ok(true) => {}
        Ok(false) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(lease_lost());
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    }
    tracing::info!(key_id = worker.key_id, job, bytes = body.len(), "clip poster uploaded");
    Ok(Json(json!({ "job": job, "poster": name })))
}

/// The body of job `job`'s clip upload, header `X-Clip-Sha256` → whether it was a duplicate.
/// Idempotent: a job already `ready` drops any upload (a duplicate, nothing written or changed),
/// whoever sends it. Otherwise: 409 `lease` without this key's live lease; 413 over
/// `clip_max_bytes`; 400 `not_mp4`; 400 `sha` when the header is not the body's SHA-256. A good
/// upload is written to `<replay_dir>/ladder-clips/<job>-<sha[..12]>.mp4` (a temporary file renamed
/// in place while the write transaction holds the lease check), the job becomes `ready` (`file` =
/// that name), the key's `done_total` goes up, and any older clip file of the job (from before a
/// re-queue) is removed.
async fn upload_job(state: &AppState, key: i64, job: i64, headers: &HeaderMap, body: &[u8]) -> Result<bool, ApiError> {
    let cfg = state.cfg.ladder.as_ref().ok_or_else(off)?;
    let now = now_unix();
    let ready: Option<String> = sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?")
        .bind(job)
        .fetch_optional(&state.db)
        .await?;
    if ready.as_deref() == Some("ready") {
        tracing::info!(key_id = key, job, "clip upload for a finished job dropped");
        return Ok(true);
    }
    let mut conn = state.db.acquire().await?;
    if !holds(&mut conn, key, job, now).await? {
        return Err(lease_lost());
    }
    drop(conn);
    if body.len() > cfg.clip_max_bytes {
        return Err(ApiError::coded(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "clip too large"));
    }
    if !is_mp4(body) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "not_mp4", "not an mp4"));
    }
    let sha = hex::encode(Sha256::digest(body));
    let claimed = headers.get("x-clip-sha256").and_then(|v| v.to_str().ok()).map(str::to_ascii_lowercase);
    if claimed.as_deref() != Some(sha.as_str()) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "sha", "X-Clip-Sha256 is not the body's SHA-256"));
    }

    let dir = state.cfg.replay_dir.join(CLIP_DIR);
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let name = clip_name(job, &sha);
    let tmp = temp_path(&dir, job);
    if let Err(e) = tokio::fs::write(&tmp, body).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(e));
    }
    let done = finish(state, key, job, &sha, body.len(), &tmp, &dir.join(&name), now).await;
    match done {
        Ok(Finished::Ready) => {}
        Ok(Finished::Duplicate) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Ok(true);
        }
        Ok(Finished::Lost) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(lease_lost());
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    }
    tracing::info!(key_id = key, job, bytes = body.len(), "clip uploaded");
    Ok(false)
}

/// A fresh temporary file name for job `job` in `dir`. A leading dot: never taken for a clip file.
fn temp_path(dir: &std::path::Path, job: i64) -> std::path::PathBuf {
    let mut nonce = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    dir.join(format!(".{job}-{}.tmp", hex::encode(nonce)))
}

enum Finished {
    Ready,
    Duplicate,
    Lost,
}

/// The upload's write transaction: checks again (the job may have finished, or its lease moved,
/// while the body was written), renames `tmp` to `dest`, marks the job `ready`, and removes any
/// older clip file of the job before the commit.
#[allow(clippy::too_many_arguments)]
async fn finish(
    state: &AppState,
    key: i64,
    job: i64,
    sha: &str,
    bytes: usize,
    tmp: &std::path::Path,
    dest: &std::path::Path,
    now: i64,
) -> Result<Finished, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let st: Option<String> = sqlx::query_scalar("SELECT state FROM clip_jobs WHERE id = ?")
        .bind(job)
        .fetch_optional(&mut *tx)
        .await?;
    if st.as_deref() == Some("ready") {
        return Ok(Finished::Duplicate);
    }
    if !holds(&mut tx, key, job, now).await? {
        return Ok(Finished::Lost);
    }
    tokio::fs::rename(tmp, dest).await.map_err(ApiError::internal)?;
    let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let marked = async {
        sqlx::query(
            "UPDATE clip_jobs SET state = 'ready', reason = NULL, file = ?, sha256 = ?, bytes = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(name)
        .bind(sha)
        .bind(i64::try_from(bytes).unwrap_or(i64::MAX))
        .bind(now)
        .bind(job)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE clip_worker_keys SET done_total = done_total + 1 WHERE id = ?")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        // Any older file of the job (from before a re-queue) is unreferenced since the
        // re-queue cleared `file`: it goes while the write lock still holds the job.
        if let Some(dir) = dest.parent() {
            remove_older(dir, job, name, ".mp4").await;
        }
        tx.commit().await
    }
    .await;
    if let Err(e) = marked {
        // The job did not become `ready`, so no row names the file: take it back off the disk.
        let _ = tokio::fs::remove_file(dest).await;
        return Err(e.into());
    }
    Ok(Finished::Ready)
}

/// Removes every file of job `job` in `dir` with extension `ext` but `keep`
/// (`<job>-<12 hex><ext>`): a render from before the job was queued again. Failures are logged,
/// not returned.
async fn remove_older(dir: &std::path::Path, job: i64, keep: &str, ext: &str) {
    let prefix = format!("{job}-");
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else { return };
    while let Ok(Some(e)) = entries.next_entry().await {
        let Ok(name) = e.file_name().into_string() else { continue };
        let Some(mid) = name.strip_prefix(&prefix).and_then(|r| r.strip_suffix(ext)) else { continue };
        if name == keep || mid.len() != 12 || !mid.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        match tokio::fs::remove_file(e.path()).await {
            Ok(()) => tracing::info!(job, file = %name, "older clip file removed"),
            Err(err) => tracing::warn!(job, file = %name, error = %err, "older clip file not removed"),
        }
    }
}

#[derive(Deserialize)]
struct FailReq {
    reason: String,
}

/// `POST /v1/clips/{moment}/fail {"reason"}` (clip worker): [`fail_job`] on the moment's card job →
/// `{"moment", "state", "reason", "attempts"}`.
pub async fn fail_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let moment = moment_of(path)?;
    let req: FailReq = parse(&body)?;
    check_reason(&req.reason)?;
    let job = card_job_of(&state, moment).await?.ok_or_else(lease_lost)?;
    let (st, reason, attempts) = fail_job(&state, worker.key_id, job, &req.reason).await?;
    Ok(Json(json!({ "moment": moment, "state": st, "reason": reason, "attempts": attempts })))
}

/// `POST /v1/clips/jobs/{job}/fail {"reason"}` (clip worker): [`fail_job`] →
/// `{"job", "state", "reason", "attempts"}`.
pub async fn job_fail_route(
    State(state): State<AppState>,
    worker: ClipWorker,
    path: Result<Path<i64>, PathRejection>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let job = job_of(path)?;
    let req: FailReq = parse(&body)?;
    check_reason(&req.reason)?;
    let (st, reason, attempts) = fail_job(&state, worker.key_id, job, &req.reason).await?;
    Ok(Json(json!({ "job": job, "state": st, "reason": reason, "attempts": attempts })))
}

fn check_reason(reason: &str) -> Result<(), ApiError> {
    if matches!(reason, "not_exact" | "encoder" | "paused" | "error") {
        Ok(())
    } else {
        Err(bad_request("reason: not_exact, encoder, paused or error"))
    }
}

/// A failed render of job `job` (409 `lease` without the live lease) → `(state, reason,
/// attempts)`. `not_exact`: `none`/`not_exact`, the engine kept as the last one and added to the
/// job's `clip_job_engines` (in the same transaction), so it is claimed again only by an engine
/// build that has not found it not exact. `paused` (the worker handed it back, e.g. the owner
/// started playing): back to `queued`, no attempt counted. `encoder`/`error`: an attempt counted,
/// back to `queued`, or `none`/`failed` at [`MAX_ATTEMPTS`].
async fn fail_job(
    state: &AppState,
    key: i64,
    job: i64,
    why: &str,
) -> Result<(&'static str, Option<&'static str>, i64), ApiError> {
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    if !holds(&mut tx, key, job, now).await? {
        return Err(lease_lost());
    }
    let attempts: i64 = sqlx::query_scalar("SELECT attempts FROM clip_jobs WHERE id = ?")
        .bind(job)
        .fetch_one(&mut *tx)
        .await?;
    let (st, reason, attempts) = match why {
        "not_exact" => ("none", Some("not_exact"), attempts),
        "paused" => ("queued", None, attempts),
        _ if attempts + 1 >= MAX_ATTEMPTS => ("none", Some("failed"), attempts + 1),
        _ => ("queued", None, attempts + 1),
    };
    sqlx::query(
        "UPDATE clip_jobs SET state = ?, reason = ?, attempts = ?, claimed_by = NULL, claimed_at = NULL,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(st)
    .bind(reason)
    .bind(attempts)
    .bind(now)
    .bind(job)
    .execute(&mut *tx)
    .await?;
    if why == "not_exact" {
        // The lease holder's engine: the claim set `engine`.
        sqlx::query(
            "INSERT OR IGNORE INTO clip_job_engines (job_id, engine, created_at)
             SELECT id, engine, ? FROM clip_jobs WHERE id = ? AND engine IS NOT NULL",
        )
        .bind(now)
        .bind(job)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    tracing::info!(key_id = key, job, reason = %why, state = st, attempts, "clip job failed");
    Ok((st, reason, attempts))
}

/// `GET /v1/admin/clips/workers` (organiser; `autobracket admin clips workers`) →
/// `{"workers": [{"id", "name", "caps", "slots", "engine", "last_heartbeat_at", "online", "jobs",
/// "jobs_per_min", "done_total", "revoked"}]}`, every key by id. `online`: a heartbeat within
/// 2 × [`HEARTBEAT_SECS`]. `jobs`: the moments of the card jobs it holds a live lease on;
/// `job_ids`: every job it holds a live lease on. `jobs_per_min`: its `ready` jobs updated in the
/// last 600 s, over 10.
pub async fn workers_route(
    State(state): State<AppState>,
    _on: LadderOn,
    _to: To,
) -> Result<Json<Value>, ApiError> {
    let now = now_unix();
    type Key = (i64, String, String, i64, Option<String>, Option<i64>, i64, Option<i64>);
    let keys: Vec<Key> = sqlx::query_as(
        "SELECT id, label, caps, slots, engine, last_heartbeat_at, done_total, revoked_at
         FROM clip_worker_keys ORDER BY id",
    )
    .fetch_all(&state.db)
    .await?;
    let held: Vec<(i64, i64, String, i64)> = sqlx::query_as(
        "SELECT claimed_by, id, job_kind, ref_id FROM clip_jobs
         WHERE state = 'rendering' AND claimed_by IS NOT NULL AND claimed_at >= ?
         ORDER BY ref_id, id",
    )
    .bind(now - LEASE_SECS)
    .fetch_all(&state.db)
    .await?;
    let recent: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT claimed_by, COUNT(*) FROM clip_jobs
         WHERE state = 'ready' AND claimed_by IS NOT NULL AND updated_at >= ? GROUP BY claimed_by",
    )
    .bind(now - 600)
    .fetch_all(&state.db)
    .await?;
    let workers: Vec<Value> = keys
        .into_iter()
        .map(|(id, label, caps, slots, engine, beat, done_total, revoked)| {
            let caps: Value = serde_json::from_str(&caps).unwrap_or_else(|_| json!([]));
            let mine = || held.iter().filter(|(k, ..)| *k == id);
            let jobs: Vec<i64> = mine().filter(|(_, _, kind, _)| kind == "card").map(|(.., m)| *m).collect();
            let mut job_ids: Vec<i64> = mine().map(|(_, j, ..)| *j).collect();
            job_ids.sort_unstable();
            let ready = recent.iter().find(|(k, _)| *k == id).map_or(0, |(_, n)| *n);
            json!({
                "id": id,
                "name": label,
                "caps": caps,
                "slots": slots,
                "engine": engine,
                "last_heartbeat_at": beat,
                "online": beat.is_some_and(|b| b >= now - 2 * HEARTBEAT_SECS),
                "jobs": jobs,
                "job_ids": job_ids,
                "jobs_per_min": ready as f64 / 10.0,
                "done_total": done_total,
                "revoked": revoked.is_some(),
            })
        })
        .collect();
    Ok(Json(json!({ "workers": workers })))
}

// --- Serving clips ---

/// `None` for no such moment; else whether `viewer` may see the moment's clip: the recap rule of
/// the moment game's set ([`recap_visible`](crate::ladder::routes::recap_visible)). Nobody but
/// the set's two players may when either of them turned public recaps off.
pub async fn visible(conn: &mut SqliteConnection, moment: i64, viewer: Option<i64>) -> Result<Option<bool>, sqlx::Error> {
    let set: Option<i64> = sqlx::query_scalar(
        "SELECT g.set_id FROM card_moments m JOIN ladder_games g ON g.id = m.game_id WHERE m.id = ?",
    )
    .bind(moment)
    .fetch_optional(&mut *conn)
    .await?;
    match set {
        None => Ok(None),
        Some(set) => crate::ladder::routes::recap_visible(conn, set, viewer).await.map(Some),
    }
}

/// The moment of a clip address's last segment: `<moment>.mp4`, the moment in plain decimal (no
/// sign, no leading zero), so each clip has exactly one address.
fn clip_moment(file: &str) -> Option<i64> {
    let digits = file.strip_suffix(".mp4")?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// What a `Range` header asks of a file of `len` bytes.
#[derive(Debug, PartialEq, Eq)]
enum ByteRange {
    /// No range, or one this server does not serve (several ranges, another unit, a malformed
    /// one): the whole file, 200.
    Whole,
    /// Bytes `start..=end`, 206.
    Part(u64, u64),
    /// A well-formed range wholly past the end: 416.
    Unsatisfiable,
}

fn decimal(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A single `bytes=a-b`, `bytes=a-` or `bytes=-n` range of a `len`-byte file (RFC 9110 §14).
fn byte_range(header: Option<&str>, len: u64) -> ByteRange {
    let Some(h) = header else { return ByteRange::Whole };
    let h = h.trim();
    let Some(spec) = h.get(..6).filter(|u| u.eq_ignore_ascii_case("bytes=")).map(|_| h[6..].trim()) else {
        return ByteRange::Whole;
    };
    if spec.contains(',') {
        return ByteRange::Whole;
    }
    let Some((first, last)) = spec.split_once('-') else { return ByteRange::Whole };
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        let Some(n) = decimal(last) else { return ByteRange::Whole };
        if n == 0 || len == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Part(len.saturating_sub(n), len - 1);
    }
    let Some(start) = decimal(first) else { return ByteRange::Whole };
    let end = if last.is_empty() {
        u64::MAX
    } else {
        match decimal(last) {
            Some(e) if e >= start => e,
            _ => return ByteRange::Whole,
        }
    };
    if start >= len {
        return ByteRange::Unsatisfiable;
    }
    ByteRange::Part(start, end.min(len - 1))
}

/// Chunk size of a streamed clip.
const CLIP_CHUNK: usize = 64 << 10;

/// `GET /cards/clip/{moment}.mp4`: the moment's clip, `video/mp4`, only while its job is `ready`
/// for the moment's current game, side and frame, and the viewer may see it ([`visible`]); otherwise 404 (as for an unknown moment, a malformed
/// address, or no `[ladder]`). A single byte range is served as 206 with `Content-Range`, one past
/// the end as 416 (`no-store`, no `ETag`); `Accept-Ranges: bytes` always. A `Range` on anything
/// but GET (a HEAD) is ignored (RFC 9110 §14.2). Every answer carries `Vary: Cookie`; a clip is
/// `Cache-Control: public, max-age=300` only while neither player opted out of public recaps, else
/// `private, no-store`, and a 404 is `no-store`. `X-Content-Type-Options: nosniff`,
/// `Cross-Origin-Resource-Policy: same-origin`.
pub async fn clip_route(
    State(state): State<AppState>,
    file: Result<Path<String>, PathRejection>,
    user: Result<crate::identity::WebUser, ApiError>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let file = file.map(|Path(f)| f).unwrap_or_default();
    let get = method == Method::GET;
    let mut res = match serve_clip(&state, &file, user.ok().map(|u| u.account_id), get, &headers).await {
        Ok(res) => res,
        Err(e) => {
            let mut res = e.into_response();
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
    };
    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Cookie"));
    res
}

/// `get`: the request is a GET, the only method whose `Range` is honoured.
async fn serve_clip(
    state: &AppState,
    file: &str,
    viewer: Option<i64>,
    get: bool,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such clip");
    if state.cfg.ladder.is_none() {
        return Err(off());
    }
    let moment = clip_moment(file).ok_or_else(none)?;
    let mut conn = state.db.acquire().await?;
    let row: Option<(i64, String, Option<String>, i64, bool)> = sqlx::query_as(
        "SELECT j.id, j.file, j.sha256, g.set_id,
             EXISTS (SELECT 1 FROM clip_job_skins sk WHERE sk.job_id = j.id)
         FROM clip_jobs j JOIN card_moments m ON m.id = j.ref_id
             JOIN ladder_games g ON g.id = m.game_id
         WHERE j.job_kind = 'card' AND j.ref_id = ? AND j.state = 'ready' AND j.file IS NOT NULL
           AND j.game_id = m.game_id AND j.side = m.side AND j.event_frame = m.frame",
    )
    .bind(moment)
    .fetch_optional(&mut *conn)
    .await?;
    let (job, name, sha, set, skinned) = row.ok_or_else(none)?;
    // The same rule as `visible`, read once: who may see it, and whether it is restricted.
    let (a, b, restricted) = crate::ladder::routes::recap_privacy(&mut conn, set).await?.ok_or_else(none)?;
    drop(conn);
    if restricted && !viewer.is_some_and(|v| v == a || v == b) {
        return Err(none());
    }
    // Skinned renders must revalidate so consent/approval revocation withholds cached copies too.
    let cache = if restricted { "private, no-store" } else if skinned { "public, no-cache" } else { "public, max-age=300" };
    serve_file(state, &name, &format!("{job}-"), sha.as_deref(), cache, get, headers).await
}

/// Serves clip directory file `name` (a bare name an upload wrote, which must start with
/// `prefix`; anything else is 404): `video/mp4` for `.mp4`, `image/jpeg` for `.jpg`, with `ETag`
/// `sha` (64 hex digits, else none), `Cache-Control: cache`, single byte ranges
/// (206; one past the end is 416, `no-store`, no `ETag`), `Accept-Ranges: bytes`, `nosniff` and
/// `Cross-Origin-Resource-Policy: same-origin`. `get`: the request is a GET, the only method
/// whose `Range` is honoured. The caller checks who may see the file first.
pub(crate) async fn serve_file(
    state: &AppState,
    name: &str,
    prefix: &str,
    sha: Option<&str>,
    cache: &'static str,
    get: bool,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such clip");
    // `file` is a bare name the upload wrote; never a path.
    if name.starts_with('.') || name.contains(['/', '\\']) || !name.starts_with(prefix) {
        tracing::warn!(file = %name, "clip row names no clip file");
        return Err(none());
    }
    let content_type = if name.ends_with(".mp4") {
        "video/mp4"
    } else if name.ends_with(".jpg") {
        "image/jpeg"
    } else {
        return Err(none());
    };
    let mut f = tokio::fs::File::open(state.cfg.replay_dir.join(CLIP_DIR).join(name)).await.map_err(|_| none())?;
    let len = f.metadata().await.map_err(|_| none())?.len();

    let mut out = HeaderMap::new();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    out.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    out.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    let etag = sha.filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(|s| format!("\"{s}\""));
    if let Some(tag) = etag.as_deref().and_then(|t| HeaderValue::from_str(t).ok()) {
        out.insert(header::ETAG, tag);
    }

    // `If-Range` that is not this file's tag: the whole file (RFC 9110 §13.1.5).
    let if_range_ok = headers.get(header::IF_RANGE).is_none_or(|v| etag.as_deref().is_some_and(|t| v.as_bytes() == t.as_bytes()));
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).filter(|_| get && if_range_ok);
    let (status, start, n) = match byte_range(range, len) {
        ByteRange::Whole => (StatusCode::OK, 0, len),
        ByteRange::Part(s, e) => {
            let cr = HeaderValue::from_str(&format!("bytes {s}-{e}/{len}")).map_err(ApiError::internal)?;
            out.insert(header::CONTENT_RANGE, cr);
            (StatusCode::PARTIAL_CONTENT, s, e - s + 1)
        }
        ByteRange::Unsatisfiable => {
            let cr = HeaderValue::from_str(&format!("bytes */{len}")).map_err(ApiError::internal)?;
            out.insert(header::CONTENT_RANGE, cr);
            let mut res = ApiError::new(StatusCode::RANGE_NOT_SATISFIABLE, "range not satisfiable").into_response();
            res.headers_mut().extend(out);
            let h = res.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            // An error answer: never cached, and no tag that would let a cache keep it as the file.
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.remove(header::ETAG);
            return Ok(res);
        }
    };
    out.insert(header::CONTENT_LENGTH, HeaderValue::from(n));
    if start > 0 {
        f.seek(std::io::SeekFrom::Start(start)).await.map_err(ApiError::internal)?;
    }
    let reader = f.take(n);
    let stream = futures_util::stream::unfold(reader, |mut r| async move {
        let mut buf = vec![0u8; CLIP_CHUNK];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(k) => {
                buf.truncate(k);
                Some((Ok::<_, std::io::Error>(Bytes::from(buf)), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    });
    let mut res = Response::new(Body::from_stream(stream));
    *res.status_mut() = status;
    *res.headers_mut() = out;
    Ok(res)
}

/// The clip worker routes (`/v1/clips/*`: by job id under `/v1/clips/jobs/`, and the card routes by
/// moment, kept for workers not yet updated) and clip serving (`/cards/clip/*`); every one answers
/// 404 without `[ladder]`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/clips/claim", post(claim_route))
        .route("/v1/clips/heartbeat", post(heartbeat_route))
        .route("/v1/clips/{moment}/replay", get(replay_route))
        .route("/v1/clips/{moment}", put(upload_route).layer(DefaultBodyLimit::max(UPLOAD_BODY_CAP)))
        .route("/v1/clips/{moment}/fail", post(fail_route))
        .route("/v1/clips/jobs/{job}/replay", get(job_replay_route))
        .route("/v1/clips/jobs/{job}", put(job_upload_route).layer(DefaultBodyLimit::max(UPLOAD_BODY_CAP)))
        .route("/v1/clips/jobs/{job}/poster", put(poster_route).layer(DefaultBodyLimit::max(POSTER_BODY_CAP)))
        .route("/v1/clips/jobs/{job}/fail", post(job_fail_route))
        .route("/cards/clip/{file}", get(clip_route))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_addresses_are_plain_moment_ids() {
        assert_eq!(clip_moment("17.mp4"), Some(17));
        for bad in ["017.mp4", "+17.mp4", "-17.mp4", "17.mp4x", "17", ".mp4", "x.mp4", "0.mp4", "1 7.mp4", "99999999999999999999.mp4"] {
            assert_eq!(clip_moment(bad), None, "{bad}");
        }
    }

    #[test]
    fn byte_ranges_follow_rfc_9110() {
        use ByteRange::*;
        let r = |h: &str| byte_range(Some(h), 100);
        assert_eq!(byte_range(None, 100), Whole);
        assert_eq!(r("bytes=0-9"), Part(0, 9));
        assert_eq!(r("Bytes= 0-9 "), Part(0, 9));
        assert_eq!(r("bytes=90-"), Part(90, 99));
        assert_eq!(r("bytes=90-500"), Part(90, 99));
        assert_eq!(r("bytes=99-99"), Part(99, 99));
        assert_eq!(r("bytes=-10"), Part(90, 99));
        assert_eq!(r("bytes=-500"), Part(0, 99));
        assert_eq!(r("bytes=100-"), Unsatisfiable);
        assert_eq!(r("bytes=100-200"), Unsatisfiable);
        assert_eq!(r("bytes=-0"), Unsatisfiable);
        assert_eq!(byte_range(Some("bytes=0-"), 0), Unsatisfiable);
        assert_eq!(byte_range(Some("bytes=-5"), 0), Unsatisfiable);
        for whole in ["bytes=0-1,5-6", "items=0-1", "bytes=", "bytes=-", "bytes=a-b", "bytes=9-2", "bytes=+1-2", "bytes 0-1", "bytes=99999999999999999999999-"] {
            assert_eq!(r(whole), Whole, "{whole}");
        }
    }

    #[test]
    fn the_window_leads_one_second_and_trails_one_and_a_half() {
        assert_eq!(window(1000, 1004, 5000), (940, 1094));
        assert_eq!(window(-100, -96, 5000), (-123, -6)); // clamped to the first frame
        assert_eq!(window(1000, 1600, 5000), (940, 1420)); // capped at 480 frames
        assert_eq!(window(1000, 1004, 1050), (940, 1050)); // clamped to the game's end
    }

    #[test]
    fn job_kinds_round_trip() {
        for k in [JobKind::Card, JobKind::Highlight] {
            assert_eq!(JobKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(JobKind::parse("moment"), None);
    }

    #[test]
    fn a_jpeg_starts_with_soi() {
        assert!(is_jpeg(&[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(!is_jpeg(&[0xFF, 0xD8, 0xFF]));
        assert!(!is_jpeg(b"GIF89a"));
    }

    #[test]
    fn clip_states_round_trip() {
        for s in [ClipState::Queued, ClipState::Rendering, ClipState::Ready, ClipState::None] {
            assert_eq!(ClipState::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(ClipState::parse("done"), None);
    }

    #[test]
    fn an_mp4_starts_with_a_fitting_ftyp_box() {
        let ok = [0, 0, 0, 16, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm', 0, 0, 2, 0];
        assert!(is_mp4(&ok));
        assert!(is_mp4(&[0, 0, 0, 8, b'f', b't', b'y', b'p']));
        assert!(!is_mp4(b"hello"));
        assert!(!is_mp4(&[0, 0, 0, 8, b'm', b'o', b'o', b'v']));
        assert!(!is_mp4(&[0, 0, 0, 7, b'f', b't', b'y', b'p']), "a box is at least 8 bytes");
        assert!(!is_mp4(&[0, 0, 0, 17, b'f', b't', b'y', b'p', 0, 0, 0, 0, 0, 0, 0, 0]), "longer than the body");
    }

    #[test]
    fn clip_names_hold_the_job_and_the_sha() {
        assert_eq!(clip_name(17, &"ab".repeat(32)), "17-abababababab.mp4");
        assert_eq!(poster_name(17, &"ab".repeat(32)), "17-abababababab.jpg");
    }

    #[test]
    fn clip_max_bytes_defaults_and_bounds() {
        // Only this check's answer matters here (the default ladder has other required fields).
        let refused = |cfg: &crate::ladder::LadderConfig| {
            cfg.validate().err().is_some_and(|e| e.to_string().contains("clip_max_bytes"))
        };
        let mut cfg = crate::ladder::LadderConfig::default();
        assert_eq!(cfg.clip_max_bytes, 48 << 20, "a 1080p highlight is about 35 MB");
        assert!(!refused(&cfg));
        cfg.clip_max_bytes = (1 << 20) - 1;
        assert!(refused(&cfg));
        cfg.clip_max_bytes = UPLOAD_BODY_CAP + 1;
        assert!(refused(&cfg));
        for ok in [1 << 20, UPLOAD_BODY_CAP] {
            cfg.clip_max_bytes = ok;
            assert!(!refused(&cfg));
        }
    }

    #[test]
    fn adverts_are_checked() {
        let ad = |engine: &str, slots: i64, caps: &[&str]| Advert {
            engine: engine.into(),
            slots,
            caps: caps.iter().map(|c| c.to_string()).collect(),
        };
        let c = ad("ABCDEF012345", 2, &["gpu", "nvenc", "gpu"]).check().ok().unwrap();
        assert_eq!((c.engine.as_str(), c.slots, c.caps_json.as_str()), ("abcdef012345", 2, r#"["gpu","nvenc"]"#));
        assert!(ad("abcdef01234", 1, &[]).check().is_err(), "11 digits");
        assert!(ad(&"a".repeat(64), 8, &[]).check().is_ok());
        assert!(ad(&"a".repeat(65), 1, &[]).check().is_err());
        assert!(ad("abcdef01234z", 1, &[]).check().is_err());
        assert!(ad("abcdef012345", 9, &[]).check().is_err());
        assert!(ad("abcdef012345", -1, &[]).check().is_err());
        assert!(ad("abcdef012345", 1, &["GPU"]).check().is_err());
        assert!(ad("abcdef012345", 1, &[""]).check().is_err());
        assert!(ad("abcdef012345", 1, &["x"; 17]).check().is_err());
    }
}
