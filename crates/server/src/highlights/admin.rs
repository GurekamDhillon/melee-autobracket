//! The organiser's Highlights section (`/admin/api/highlights...`, [`AdminUser`]): every clip,
//! hidden ones too, with what its players' settings block; feature, rank, hide and unhide. Every
//! change is audited as `highlight.<action>` with the highlight id as its target.

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use super::{clip_json, load, Media, Use};
use crate::audit::{self, Actor};
use crate::db::{begin_write, now_unix};
use crate::identity::AdminUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Clips per page of the admin list.
pub const ADMIN_PAGE: i64 = 50;

fn no_clip() -> ApiError {
    ApiError::coded(StatusCode::NOT_FOUND, "no_clip", "no such highlight")
}

#[derive(Deserialize)]
struct ListQuery {
    before: Option<i64>,
}

/// `GET /admin/api/highlights?before=<id>` → `{"clips": [ClipJson + {"id", "state", "reason",
/// "hidden_at", "featured_at", "feature_rank", "blocked"}], "next"}`: every clip, newest first,
/// 50 a page. `blocked` lists the uses (`list`, `share`, `feature`, `twitch`) a player's setting
/// turns off.
async fn list_route(
    State(state): State<AppState>,
    _admin: AdminUser,
    q: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(q) = q.map_err(|_| ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", "bad query"))?;
    let mut conn = state.db.acquire().await?;
    let rows: Vec<(i64, String, Option<String>, Option<String>, Option<i64>, Option<i64>, Option<i64>)> =
        sqlx::query_as(
            "SELECT h.id, h.share_id, j.state, j.reason, h.hidden_at, h.featured_at, h.feature_rank
             FROM highlights h LEFT JOIN clip_jobs j ON j.job_kind = 'highlight' AND j.ref_id = h.id
             WHERE (?1 IS NULL OR h.id < ?1) ORDER BY h.id DESC LIMIT ?2",
        )
        .bind(q.before)
        .bind(ADMIN_PAGE + 1)
        .fetch_all(&mut *conn)
        .await?;
    let more = rows.len() as i64 > ADMIN_PAGE;
    let mut clips = Vec::new();
    let mut last = None;
    for (id, share, job_state, reason, hidden_at, featured_at, rank) in rows.into_iter().take(ADMIN_PAGE as usize) {
        let Some(c) = load(&mut conn, &share).await? else { continue };
        let mut v = clip_json(&mut conn, &c, Media::List).await?;
        let blocked: Vec<&str> = [(Use::List, "list"), (Use::Share, "share"), (Use::Feature, "feature"), (Use::Twitch, "twitch")]
            .into_iter()
            .filter(|(u, _)| !(c.prefs.0.allows(*u) && c.prefs.1.allows(*u)))
            .map(|(_, name)| name)
            .collect();
        if let Some(o) = v.as_object_mut() {
            o.insert("id".into(), json!(id));
            o.insert("state".into(), json!(job_state));
            o.insert("reason".into(), json!(reason));
            o.insert("hidden_at".into(), json!(hidden_at));
            o.insert("featured_at".into(), json!(featured_at));
            o.insert("feature_rank".into(), json!(rank));
            o.insert("blocked".into(), json!(blocked));
        }
        clips.push(v);
        last = Some(id);
    }
    Ok(Json(json!({ "clips": clips, "next": if more { last } else { None } })))
}

/// Renumbers the featured clips 1..N in their current order, with `put` (when given) at rank
/// `put.1` (clamped to 1..=N).
async fn renumber(conn: &mut SqliteConnection, put: Option<(i64, i64)>) -> Result<(), sqlx::Error> {
    let mut ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM highlights WHERE featured_at IS NOT NULL ORDER BY feature_rank, featured_at, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    if let Some((id, rank)) = put {
        ids.retain(|i| *i != id);
        let at = usize::try_from(rank.clamp(1, ids.len() as i64 + 1) - 1).unwrap_or(0);
        ids.insert(at, id);
    }
    for (i, id) in ids.iter().enumerate() {
        sqlx::query("UPDATE highlights SET feature_rank = ? WHERE id = ?")
            .bind(i as i64 + 1)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// `POST /admin/api/highlights/{id}/{action}` for `feature`, `unfeature`, `hide`, `unhide`
/// → 204. `feature` puts the clip last (`feature_rank = N + 1`); 409 `not_ready` unless its
/// render is ready, 409 `feature_off` while either player's Featured on site is Off. 404
/// `no_clip` for an unknown id.
async fn action_route(
    State(state): State<AppState>,
    admin: AdminUser,
    Path((id, action)): Path<(i64, String)>,
) -> Result<StatusCode, ApiError> {
    let now = now_unix();
    let actor = Actor::from(&admin.0);
    let by = admin.0.account_id;
    let mut tx = begin_write(&state.db).await?;
    let row: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT share_id, featured_at FROM highlights WHERE id = ?").bind(id).fetch_optional(&mut *tx).await?;
    let Some((share, featured_at)) = row else {
        return Err(no_clip());
    };
    match action.as_str() {
        "feature" => {
            let c = load(&mut tx, &share).await?.ok_or_else(no_clip)?;
            if !c.facts.ready {
                return Err(ApiError::coded(StatusCode::CONFLICT, "not_ready", "the clip is not rendered"));
            }
            if !(c.prefs.0.feature && c.prefs.1.feature) {
                return Err(ApiError::coded(StatusCode::CONFLICT, "feature_off", "a player does not allow featuring"));
            }
            if featured_at.is_none() {
                sqlx::query(
                    "UPDATE highlights SET featured_at = ?, featured_by = ?,
                         feature_rank = (SELECT COALESCE(MAX(feature_rank), 0) + 1 FROM highlights WHERE featured_at IS NOT NULL)
                     WHERE id = ?",
                )
                .bind(now)
                .bind(by)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
        "unfeature" => {
            sqlx::query("UPDATE highlights SET featured_at = NULL, featured_by = NULL, feature_rank = NULL WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            renumber(&mut tx, None).await?;
        }
        "hide" => {
            if !super::hide(&mut tx, id, by, now).await? {
                return Ok(StatusCode::NO_CONTENT); // already hidden: nothing changed, nothing audited
            }
        }
        "unhide" => {
            if !super::unhide(&mut tx, id, now).await? {
                return Ok(StatusCode::NO_CONTENT); // not hidden: nothing changed, nothing audited
            }
        }
        _ => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route")),
    }
    audit::record(&mut tx, &actor, &format!("highlight.{action}"), Some(&id.to_string()), None).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RankReq {
    rank: i64,
}

/// `POST /admin/api/highlights/{id}/rank {"rank": n}` → 204: the featured clips renumbered 1..N
/// with this one at `n` (clamped). 409 `not_featured` for a clip that is not featured.
async fn rank_route(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    body: Result<Json<RankReq>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Ok(Json(req)) = body else {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "bad_rank", "rank is a number"));
    };
    let mut tx = begin_write(&state.db).await?;
    let featured: Option<Option<i64>> =
        sqlx::query_scalar("SELECT featured_at FROM highlights WHERE id = ?").bind(id).fetch_optional(&mut *tx).await?;
    match featured {
        None => return Err(no_clip()),
        Some(None) => return Err(ApiError::coded(StatusCode::CONFLICT, "not_featured", "the clip is not featured")),
        Some(Some(_)) => {}
    }
    renumber(&mut tx, Some((id, req.rank))).await?;
    audit::record(&mut tx, &Actor::from(&admin.0), "highlight.rank", Some(&id.to_string()), Some(json!({ "rank": req.rank })))
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The admin highlight routes (merged into the admin web router).
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/admin/api/highlights", get(list_route))
        .route("/admin/api/highlights/{id}/rank", post(rank_route))
        .route("/admin/api/highlights/{id}/{action}", post(action_route))
}
