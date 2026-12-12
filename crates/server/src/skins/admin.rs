//! The admin's review of skins: the list (most-reported pending first), approve / reject, the manual
//! enrichment of a pending row, and the default skin per `(character, colour)`.
//! `AdminUser` and the CSRF header as the other admin routes.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{bump_list_version, MAX_CHARACTER, MAX_COLOUR};
use crate::audit::{self, Actor};
use crate::db::{begin_write, now_unix};
use crate::identity::AdminUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Skins per page of the list.
pub const PAGE: i64 = 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/api/skins", get(list))
        .route("/admin/api/skins/{id}/state", post(set_state))
        .route("/admin/api/skins/{id}/meta", post(set_meta))
        .route("/admin/api/skin-defaults/{character}/{colour}", put(put_default).delete(delete_default))
}

fn bad(code: &str, msg: &str) -> ApiError {
    ApiError::coded(StatusCode::BAD_REQUEST, code, msg)
}

fn no_skin() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such skin")
}

#[derive(Deserialize)]
struct ListQuery {
    state: Option<String>,
    before: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct ListRow {
    id: i64,
    skin_key: String,
    sha256: String,
    partner_sha256: Option<String>,
    partner_file: Option<i64>,
    nucleus_mod: i64,
    nucleus_file: i64,
    character: i64,
    colour: i64,
    title: String,
    author: String,
    page_url: String,
    csp_url: Option<String>,
    state: String,
    seed: i64,
    reports: i64,
    players: i64,
    last_used_at: Option<i64>,
    is_default: i64,
}

/// `GET /admin/api/skins?state=pending|approved|rejected&before=<id>` →
/// `{skins: [{id, sha256, short, nucleus_mod, nucleus_file, partner_file, partner_sha256, character,
/// colour, title, author, page_url, csp_url, state, seed, reports, players, last_used_at, portrait,
/// is_default}], next}`. 50 per page, the most reported first (then the newest); `before` is the id
/// of the last row of the page before, `next` the id to send for the following page (or null).
async fn list(State(state): State<AppState>, _admin: AdminUser, Query(q): Query<ListQuery>) -> Result<Json<Value>, ApiError> {
    let st = q.state.as_deref().unwrap_or("pending");
    if !matches!(st, "pending" | "approved" | "rejected") {
        return Err(bad("bad_state", "state is pending, approved or rejected"));
    }
    let rows: Vec<ListRow> = sqlx::query_as(
        "SELECT s.id, s.skin_key, s.sha256, s.partner_sha256, s.partner_file, s.nucleus_mod, s.nucleus_file,
                s.character, s.colour, s.title, s.author, s.page_url, s.csp_url, s.state, s.seed, s.reports,
                (SELECT COUNT(DISTINCT r.account_id) FROM skin_reports r WHERE r.skin_id = s.id) AS players,
                (SELECT MAX(r.created_at) FROM skin_reports r WHERE r.skin_id = s.id) AS last_used_at,
                EXISTS (SELECT 1 FROM skin_defaults d WHERE d.skin_id = s.id) AS is_default
         FROM skins s
         WHERE s.state = ?
           AND (? IS NULL OR (s.reports, s.id) < (SELECT b.reports, b.id FROM skins b WHERE b.id = ?))
         ORDER BY s.reports DESC, s.id DESC
         LIMIT ?",
    )
    .bind(st)
    .bind(q.before)
    .bind(q.before)
    .bind(PAGE + 1)
    .fetch_all(&state.db)
    .await?;
    let more = rows.len() as i64 > PAGE;
    let rows = &rows[..rows.len().min(PAGE as usize)];
    let skins: Vec<Value> = {
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(json!({
                "id": r.id,
                "sha256": r.sha256,
                "short": format!("sk1-{}", &r.skin_key[..16]),
                "nucleus_mod": r.nucleus_mod,
                "nucleus_file": r.nucleus_file,
                "partner_file": r.partner_file,
                "partner_sha256": r.partner_sha256,
                "character": r.character,
                "colour": r.colour,
                "title": r.title,
                "author": r.author,
                "page_url": r.page_url,
                "csp_url": r.csp_url,
                "state": r.state,
                "seed": r.seed != 0,
                "reports": r.reports,
                "players": r.players,
                "last_used_at": r.last_used_at,
                "portrait": super::portraits::admin_view(&state.db, r.id, &r.skin_key).await?,
                "is_default": r.is_default != 0,
            }));
        }
        out
    };
    let next = if more { rows.last().map(|r| r.id) } else { None };
    Ok(Json(json!({ "skins": skins, "next": next })))
}

#[derive(Deserialize)]
struct StateReq {
    state: String,
    #[serde(default)]
    note: Option<String>,
}

/// `POST /admin/api/skins/{id}/state {"state": "approved"|"rejected"|"pending", "note"?}` → 204. A
/// change into or out of `approved` bumps the approved list's version; approving queues the skin's
/// portrait for the box; leaving `approved` removes the skin's defaults (a default is always an
/// approved skin).
async fn set_state(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<StateReq>,
) -> Result<StatusCode, ApiError> {
    if !matches!(req.state.as_str(), "approved" | "rejected" | "pending") {
        return Err(bad("bad_state", "state is approved, rejected or pending"));
    }
    if let Some(n) = &req.note {
        crate::routes::check_text("note", n, 500)?;
    }
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let was: String = sqlx::query_scalar("SELECT state FROM skins WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(no_skin)?;
    sqlx::query("UPDATE skins SET state = ?, note = ?, reviewed_by = ?, reviewed_at = ?, updated_at = ? WHERE id = ?")
        .bind(&req.state)
        .bind(&req.note)
        .bind(admin.0.account_id)
        .bind(now)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let (into, out_of) = (req.state == "approved" && was != "approved", req.state != "approved" && was == "approved");
    if into || out_of {
        bump_list_version(&mut tx).await?;
    }
    if out_of {
        sqlx::query("DELETE FROM skin_defaults WHERE skin_id = ?").bind(id).execute(&mut *tx).await?;
    }
    if req.state != "approved" {
        crate::clips::revoke_skins(&mut tx, None, Some(id), now).await?;
    }
    if into {
        super::portraits::queue(&mut tx, id, now).await?;
    }
    audit::record(
        &mut tx,
        &Actor::from(&admin.0),
        "skins.state",
        Some(&id.to_string()),
        Some(json!({ "from": was, "to": req.state })),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct MetaReq {
    title: String,
    author: String,
    page_url: String,
    #[serde(default)]
    csp_url: Option<String>,
}

fn http_url(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://")) && u.len() <= 500 && !u.contains(char::is_whitespace)
}

/// `POST /admin/api/skins/{id}/meta {"title","author","page_url","csp_url"}` → 204: the manual
/// enrichment of a row the clients created (title and author as Nucleus names them).
async fn set_meta(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<MetaReq>,
) -> Result<StatusCode, ApiError> {
    crate::routes::check_text("title", &req.title, 200)?;
    crate::routes::check_text("author", &req.author, 200)?;
    if req.title.trim().is_empty() {
        return Err(bad("bad_meta", "a title is needed"));
    }
    let csp = req.csp_url.as_deref().filter(|u| !u.is_empty());
    if !http_url(&req.page_url) || csp.is_some_and(|u| !http_url(u)) {
        return Err(bad("bad_meta", "page_url and csp_url are http(s) URLs"));
    }
    let mut tx = begin_write(&state.db).await?;
    let st: Option<String> = sqlx::query_scalar(
        "UPDATE skins SET title = ?, author = ?, page_url = ?, csp_url = ?, updated_at = ? WHERE id = ? RETURNING state",
    )
    .bind(req.title.trim())
    .bind(req.author.trim())
    .bind(&req.page_url)
    .bind(csp)
    .bind(now_unix())
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(st) = st else { return Err(no_skin()) };
    if st == "approved" {
        // The approved list carries the title and links.
        bump_list_version(&mut tx).await?;
    }
    audit::record(&mut tx, &Actor::from(&admin.0), "skins.meta", Some(&id.to_string()), None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct DefaultReq {
    skin_id: i64,
}

/// `PUT /admin/api/skin-defaults/{character}/{colour} {"skin_id"}` → 204, or 409 `not_approved` (the
/// skin is not approved) / `wrong_slot` (the skin is for another character or colour).
async fn put_default(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((character, colour)): Path<(i64, i64)>,
    Json(req): Json<DefaultReq>,
) -> Result<StatusCode, ApiError> {
    if !(0..=MAX_CHARACTER).contains(&character) || !(0..=MAX_COLOUR).contains(&colour) {
        return Err(bad("bad_slot", "character or colour out of range"));
    }
    let mut tx = begin_write(&state.db).await?;
    let skin: Option<(String, i64, i64)> = sqlx::query_as("SELECT state, character, colour FROM skins WHERE id = ?")
        .bind(req.skin_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((st, ch, co)) = skin else { return Err(no_skin()) };
    if st != "approved" {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_approved", "only an approved skin can be a default"));
    }
    if (ch, co) != (character, colour) {
        return Err(ApiError::coded(StatusCode::CONFLICT, "wrong_slot", "the skin is for another character or colour"));
    }
    sqlx::query(
        "INSERT INTO skin_defaults (character, colour, skin_id, set_by, set_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (character, colour) DO UPDATE SET skin_id = excluded.skin_id, set_by = excluded.set_by,
             set_at = excluded.set_at",
    )
    .bind(character)
    .bind(colour)
    .bind(req.skin_id)
    .bind(admin.0.account_id)
    .bind(now_unix())
    .execute(&mut *tx)
    .await?;
    audit::record(
        &mut tx,
        &Actor::from(&admin.0),
        "skins.default.set",
        Some(&format!("{character}/{colour}")),
        Some(json!({ "skin_id": req.skin_id })),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /admin/api/skin-defaults/{character}/{colour}` → 204 (also when there was none).
async fn delete_default(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((character, colour)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    sqlx::query("DELETE FROM skin_defaults WHERE character = ? AND colour = ?")
        .bind(character)
        .bind(colour)
        .execute(&mut *tx)
        .await?;
    audit::record(&mut tx, &Actor::from(&admin.0), "skins.default.clear", Some(&format!("{character}/{colour}")), None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
