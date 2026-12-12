//! Portrait jobs for the box, and serving the portraits it renders.
//!
//! An approved skin gets one `skin_portrait_jobs` row. A box worker (the clip worker key, `cw_...`)
//! claims it, renders the skin's CSS portrait (136x188) and stock icon (24x24), and uploads both PNGs;
//! the job is `ready` when both are stored. The pictures are kept under `<portrait_dir>/<skin_key>/`
//! and served at `/art/skin/<skin_key>/{css,stock}.png` only while the skin is approved **and**
//! `[skins] portraits_public` is on: the state is checked on every request, so a rejection hides a
//! portrait at once. The admin page reads them regardless (`/admin/api/skins/{id}/portrait/..`).

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{SqliteConnection, SqlitePool};

use crate::clips::ClipWorker;
use crate::db::{begin_write, now_unix};
use crate::identity::AdminUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Seconds a claim lasts without a heartbeat.
pub const LEASE_SECS: i64 = 600;
/// How often a worker heartbeats, in seconds.
pub const HEARTBEAT_SECS: i64 = 60;
/// Renders that may fail before a job is `none`/`failed`.
pub const MAX_ATTEMPTS: i64 = 3;
/// Most jobs one claim may take.
pub const MAX_SLOTS: i64 = 4;
/// Largest portrait body.
pub const MAX_BYTES: usize = 1 << 20;
/// The CSS portrait's and the stock icon's size, in pixels.
pub const CSS_SIZE: (u32, u32) = (136, 188);
pub const STOCK_SIZE: (u32, u32) = (24, 24);
/// What a worker must advertise to be given a portrait job: CSProject, and a Blender (`blender-<version>`).
pub const NEEDS_TOOL: &str = "csproject";
pub const NEEDS_BLENDER_PREFIX: &str = "blender-";

/// Makes sure approved skin `skin` has a portrait job: a new one is `queued`; a finished or
/// mesh-tier-refused one is left; one that gave up for another reason is queued again.
pub async fn queue(conn: &mut SqliteConnection, skin: i64, now: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO skin_portrait_jobs (skin_id, state, created_at, updated_at) VALUES (?, 'queued', ?, ?)
         ON CONFLICT (skin_id) DO UPDATE SET state = 'queued', reason = NULL, attempts = 0, claimed_by = NULL,
             claimed_at = NULL, updated_at = excluded.updated_at
         WHERE skin_portrait_jobs.state = 'none' AND COALESCE(skin_portrait_jobs.reason, '') <> 'mesh_tier'",
    )
    .bind(skin)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// What the admin page shows of a skin's portrait: `{state, css, stock}` (the URLs only when ready),
/// or null when no job exists.
pub async fn admin_view(db: &SqlitePool, skin: i64, _key: &str) -> Result<Value, sqlx::Error> {
    let job: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT state, reason FROM skin_portrait_jobs WHERE skin_id = ?").bind(skin).fetch_optional(db).await?;
    Ok(match job {
        None => Value::Null,
        Some((state, reason)) => {
            let ready = state == "ready";
            json!({
                "state": state,
                "reason": reason,
                "css": ready.then(|| format!("/admin/api/skins/{skin}/portrait/css.png")),
                "stock": ready.then(|| format!("/admin/api/skins/{skin}/portrait/stock.png")),
            })
        }
    })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v1/skins/portraits/claim", post(claim))
        .route("/v1/skins/portraits/heartbeat", post(heartbeat))
        .route("/v1/skins/portraits/{job}/{kind}", put(upload).layer(DefaultBodyLimit::max(MAX_BYTES + 4096)))
        .route("/v1/skins/portraits/{job}/fail", post(fail))
        .route("/admin/api/skins/{id}/portrait/{file}", get(admin_picture))
}

fn bad(msg: &str) -> ApiError {
    ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", msg)
}

fn lease_lost() -> ApiError {
    ApiError::coded(StatusCode::CONFLICT, "lease", "this worker does not hold the job's lease")
}

#[derive(Deserialize)]
struct ClaimReq {
    #[serde(default)]
    caps: Vec<String>,
    #[serde(default = "one")]
    slots: i64,
}

fn one() -> i64 {
    1
}

fn can_render(caps: &[String]) -> bool {
    caps.iter().any(|c| c == NEEDS_TOOL) && caps.iter().any(|c| c.starts_with(NEEDS_BLENDER_PREFIX))
}

/// `POST /v1/skins/portraits/claim {"caps": ["blender-3.5.1","csproject"], "slots": 1}` (clip worker
/// key) → `{"jobs": [{"job", "job_kind": "portrait", "skin": {sha256, partner_file, partner_sha256,
/// nucleus_mod, nucleus_file, character, colour}, "lease_secs", "heartbeat_secs"}]}`. A worker that
/// lacks `csproject` or a `blender-*` cap gets none. A job is `queued`, or `rendering` with a lease
/// older than [`LEASE_SECS`] (an attempt is counted; at [`MAX_ATTEMPTS`] it is `none`/`failed`). Only
/// jobs of approved skins are handed out. Does not touch the worker's clip advert.
async fn claim(State(state): State<AppState>, worker: ClipWorker, Json(req): Json<ClaimReq>) -> Result<Json<Value>, ApiError> {
    if !(0..=MAX_SLOTS).contains(&req.slots) || req.caps.len() > 16 {
        return Err(bad("slots: 0 to 4; caps: at most 16"));
    }
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM skin_portrait_jobs WHERE state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
    )
    .bind(worker.key_id)
    .bind(now - LEASE_SECS)
    .fetch_one(&mut *tx)
    .await?;
    let mut want = if can_render(&req.caps) { (req.slots - held).max(0) } else { 0 };
    let tool = req.caps.iter().find(|c| c.starts_with(NEEDS_BLENDER_PREFIX)).cloned();
    let mut jobs = Vec::new();
    while want > 0 {
        type Seen = (i64, String, Option<i64>, i64, i64);
        let seen: Option<Seen> = sqlx::query_as(
            "SELECT j.id, j.state, j.claimed_at, j.attempts, j.skin_id FROM skin_portrait_jobs j
             JOIN skins s ON s.id = j.skin_id
             WHERE s.state = 'approved' AND (j.state = 'queued' OR (j.state = 'rendering' AND j.claimed_at < ?))
             ORDER BY j.id LIMIT 1",
        )
        .bind(now - LEASE_SECS)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((job, was, was_at, attempts, skin)) = seen else { break };
        let attempts = if was == "rendering" { attempts + 1 } else { attempts };
        if attempts >= MAX_ATTEMPTS {
            sqlx::query(
                "UPDATE skin_portrait_jobs SET state = 'none', reason = 'failed', attempts = ?, claimed_by = NULL,
                     claimed_at = NULL, updated_at = ? WHERE id = ?",
            )
            .bind(attempts)
            .bind(now)
            .bind(job)
            .execute(&mut *tx)
            .await?;
            continue;
        }
        sqlx::query(
            "UPDATE skin_portrait_jobs SET state = 'rendering', reason = NULL, attempts = ?, claimed_by = ?,
                 claimed_at = ?, tool = ?, updated_at = ? WHERE id = ? AND state = ? AND claimed_at IS ?",
        )
        .bind(attempts)
        .bind(worker.key_id)
        .bind(now)
        .bind(&tool)
        .bind(now)
        .bind(job)
        .bind(&was)
        .bind(was_at)
        .execute(&mut *tx)
        .await?;
        let s: (String, Option<String>, Option<i64>, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT sha256, partner_sha256, partner_file, nucleus_mod, nucleus_file, character, colour FROM skins WHERE id = ?",
        )
        .bind(skin)
        .fetch_one(&mut *tx)
        .await?;
        jobs.push(json!({
            "job": job,
            "job_kind": "portrait",
            "skin": {
                "sha256": s.0, "partner_sha256": s.1, "partner_file": s.2, "nucleus_mod": s.3,
                "nucleus_file": s.4, "character": s.5, "colour": s.6,
            },
            "lease_secs": LEASE_SECS,
            "heartbeat_secs": HEARTBEAT_SECS,
        }));
        want -= 1;
    }
    tx.commit().await?;
    Ok(Json(json!({ "jobs": jobs })))
}

#[derive(Deserialize)]
struct HeartbeatReq {
    #[serde(default)]
    jobs: Vec<i64>,
}

/// `POST /v1/skins/portraits/heartbeat {"jobs": [id]}` → `{"held": [...], "lost": [...]}`: the lease of
/// each listed job this key still holds is renewed; every other id is lost.
async fn heartbeat(State(state): State<AppState>, worker: ClipWorker, Json(req): Json<HeartbeatReq>) -> Result<Json<Value>, ApiError> {
    if req.jobs.len() > 32 {
        return Err(bad("jobs: at most 32"));
    }
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let (mut held, mut lost) = (Vec::new(), Vec::new());
    for id in req.jobs {
        let r = sqlx::query(
            "UPDATE skin_portrait_jobs SET claimed_at = ? WHERE id = ? AND state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
        )
        .bind(now)
        .bind(id)
        .bind(worker.key_id)
        .bind(now - LEASE_SECS)
        .execute(&mut *tx)
        .await?;
        if r.rows_affected() == 1 { held.push(id) } else { lost.push(id) }
    }
    tx.commit().await?;
    Ok(Json(json!({ "held": held, "lost": lost })))
}

/// The pixel size of a PNG (its IHDR), or `None` when it is not one.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || b[..8] != *b"\x89PNG\r\n\x1a\n" || b[12..16] != *b"IHDR" {
        return None;
    }
    Some((u32::from_be_bytes(b[16..20].try_into().ok()?), u32::from_be_bytes(b[20..24].try_into().ok()?)))
}

fn temp_name(kind: &str) -> String {
    let mut n = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut n);
    format!(".{kind}-{}.tmp", hex::encode(n))
}

/// `PUT /v1/skins/portraits/{job}/{css|stock}` (clip worker key; PNG body, `X-Clip-Sha256` its SHA-256)
/// → 204. css is [`CSS_SIZE`] and stock [`STOCK_SIZE`], else 400. The worker must hold the job's lease
/// (409 `lease`). The job is `ready` once both pictures are stored; sending one again replaces it.
async fn upload(
    State(state): State<AppState>,
    worker: ClipWorker,
    Path((job, kind)): Path<(i64, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let want = match kind.as_str() {
        "css" => CSS_SIZE,
        "stock" => STOCK_SIZE,
        _ => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such portrait")),
    };
    if body.len() > MAX_BYTES {
        return Err(ApiError::coded(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "portrait too large"));
    }
    if png_size(&body) != Some(want) {
        return Err(ApiError::coded(
            StatusCode::BAD_REQUEST,
            "bad_size",
            format!("a {kind} portrait is a {}x{} PNG", want.0, want.1),
        ));
    }
    let sha = hex::encode(Sha256::digest(&body));
    let claimed = headers.get("x-clip-sha256").and_then(|v| v.to_str().ok()).map(str::to_ascii_lowercase);
    if claimed.as_deref() != Some(sha.as_str()) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "sha", "X-Clip-Sha256 is not the body's SHA-256"));
    }
    let now = now_unix();
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT s.skin_key, j.state FROM skin_portrait_jobs j JOIN skins s ON s.id = j.skin_id
         WHERE j.id = ? AND j.claimed_by = ? AND ((j.state = 'rendering' AND j.claimed_at >= ?) OR j.state = 'ready')",
    )
    .bind(job)
    .bind(worker.key_id)
    .bind(now - LEASE_SECS)
    .fetch_optional(&state.db)
    .await?;
    let Some((key, _)) = row else { return Err(lease_lost()) };
    let dir = state.cfg.skin_portrait_dir().join(&key);
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let tmp = dir.join(temp_name(&kind));
    tokio::fs::write(&tmp, &body).await.map_err(ApiError::internal)?;
    let mut tx = match begin_write(&state.db).await {
        Ok(tx) => tx,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e.into());
        }
    };
    // The lease may have been reclaimed while the body was being stored. Keep the write
    // lock from this check through rename and publication so a stale worker cannot replace
    // the current owner's file, even if its initial check succeeded.
    let held: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM skin_portrait_jobs WHERE id = ? AND claimed_by = ?
         AND ((state = 'rendering' AND claimed_at >= ?) OR state = 'ready')",
    )
    .bind(job)
    .bind(worker.key_id)
    .bind(now_unix() - LEASE_SECS)
    .fetch_optional(&mut *tx)
    .await?;
    if held.is_none() {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(lease_lost());
    }
    if let Err(e) = tokio::fs::rename(&tmp, dir.join(format!("{kind}.png"))).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError::internal(e));
    }
    let col = if kind == "css" { "css_sha256" } else { "stock_sha256" };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE skin_portrait_jobs SET {col} = ?, updated_at = ? WHERE id = ? AND claimed_by = ?"
    )))
    .bind(&sha)
    .bind(now)
    .bind(job)
    .bind(worker.key_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE skin_portrait_jobs SET state = 'ready', reason = NULL
         WHERE id = ? AND state = 'rendering' AND css_sha256 IS NOT NULL AND stock_sha256 IS NOT NULL",
    )
    .bind(job)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct FailReq {
    reason: String,
}

/// `POST /v1/skins/portraits/{job}/fail {"reason"}` (clip worker key) → 204. The reason `mesh_tier` (the
/// skin's model cannot be rendered) ends the job (`none`, no retry: pages use the Nucleus preview);
/// any other reason is an attempt, and the job is queued again until [`MAX_ATTEMPTS`].
async fn fail(
    State(state): State<AppState>,
    worker: ClipWorker,
    Path(job): Path<i64>,
    Json(req): Json<FailReq>,
) -> Result<StatusCode, ApiError> {
    let reason: String = req.reason.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).take(32).collect();
    if reason.is_empty() {
        return Err(bad("reason: letters, digits, _ and -"));
    }
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT attempts FROM skin_portrait_jobs WHERE id = ? AND state = 'rendering' AND claimed_by = ? AND claimed_at >= ?",
    )
    .bind(job)
    .bind(worker.key_id)
    .bind(now - LEASE_SECS)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(attempts) = row else { return Err(lease_lost()) };
    let (state_after, why) = if reason == "mesh_tier" {
        ("none", "mesh_tier".to_owned())
    } else if attempts + 1 >= MAX_ATTEMPTS {
        ("none", "failed".to_owned())
    } else {
        ("queued", reason)
    };
    sqlx::query(
        "UPDATE skin_portrait_jobs SET state = ?, reason = ?, attempts = attempts + 1, claimed_by = NULL,
             claimed_at = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(state_after)
    .bind(why)
    .bind(now)
    .bind(job)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn png_response(bytes: Vec<u8>, sha: &str, headers: &HeaderMap, cache: &'static str) -> Response {
    let tag = format!("\"{sha}\"");
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').map(str::trim).any(|t| t == "*" || t == tag));
    let head = [(header::CACHE_CONTROL, cache.to_owned()), (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()), (header::ETAG, tag)];
    if matches {
        (StatusCode::NOT_MODIFIED, head).into_response()
    } else {
        (head, [(header::CONTENT_TYPE, "image/png")], bytes).into_response()
    }
}

/// The stored picture `kind` of skin `key`, with the sha the job recorded for it.
async fn stored(state: &AppState, key: &str, kind: &str, approved_only: bool) -> Option<(Vec<u8>, String)> {
    let col = if kind == "css" { "css_sha256" } else { "stock_sha256" };
    let sql = format!(
        "SELECT j.{col} FROM skin_portrait_jobs j JOIN skins s ON s.id = j.skin_id
         WHERE s.skin_key = ? AND j.state = 'ready' AND (s.state = 'approved' OR ? = 0)"
    );
    let sha: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(key)
        .bind(i64::from(approved_only))
        .fetch_optional(&state.db)
        .await
        .ok()??;
    let bytes = tokio::fs::read(state.cfg.skin_portrait_dir().join(key).join(format!("{kind}.png"))).await.ok()?;
    Some((bytes, sha?))
}

/// `GET /art/skin/<64 hex>/{css,stock}.png` (`crate::art::serve` hands `rest` over): 404 unless the skin
/// is approved now, `[skins] portraits_public` is on and the portrait is ready. `immutable` with the
/// picture's hash as its ETag (a new render has a new hash, and the page's `skin_key` URL is the same
/// only for the same skin; the state is checked each time).
pub async fn serve_art(state: &AppState, rest: &str, headers: &HeaderMap) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such picture");
    let parts: Vec<&str> = rest.split('/').collect();
    let [_, key, file] = parts[..] else { return Err(none()) };
    let kind = match file {
        "css.png" => "css",
        "stock.png" => "stock",
        _ => return Err(none()),
    };
    if !state.cfg.skins.portraits_public || key.len() != 64 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(none());
    }
    let (bytes, sha) = stored(state, key, kind, true).await.ok_or_else(none)?;
    Ok(png_response(bytes, &sha, headers, "public, max-age=3600"))
}

/// `GET /admin/api/skins/{id}/portrait/{css,stock}.png` (admin): the stored render whatever the skin's
/// state and `portraits_public`.
async fn admin_picture(
    State(state): State<AppState>,
    _admin: AdminUser,
    Path((id, file)): Path<(i64, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let none = || ApiError::new(StatusCode::NOT_FOUND, "no such picture");
    let kind = match file.as_str() {
        "css.png" => "css",
        "stock.png" => "stock",
        _ => return Err(none()),
    };
    let key: String = sqlx::query_scalar("SELECT skin_key FROM skins WHERE id = ?").bind(id).fetch_optional(&state.db).await?.ok_or_else(none)?;
    let (bytes, sha) = stored(&state, &key, kind, false).await.ok_or_else(none)?;
    Ok(png_response(bytes, &sha, &headers, "private, no-cache"))
}
