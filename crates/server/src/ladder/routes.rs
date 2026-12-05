//! Ladder HTTP: public pages and JSON (leaderboard, players, sets), the signed-in player's
//! routes (link a code, queue), and the organiser's (resolve a disputed set, new season).
//! Every route answers 404 when `[ladder]` is not configured.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{current_season, display_name, members, queue, rating};
use crate::db::{begin_write, now_unix};
use crate::identity::{AdminUser, WebUser};
use crate::routes::view::page;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ladder", get(|s: State<AppState>| page_if(s, "ladder")))
        .route("/ladder/queue", get(|s: State<AppState>| page_if(s, "ladder-queue")))
        .route("/ladder/players/{id}", get(|s: State<AppState>| page_if(s, "ladder-player")))
        .route("/ladder/sets/{id}", get(|s: State<AppState>| page_if(s, "ladder-set")))
        .route("/ladder/api/leaderboard", get(leaderboard))
        .route("/ladder/api/players/{id}", get(player))
        .route("/ladder/api/sets/{id}", get(set))
        .route("/ladder/api/me", get(me))
        .route("/ladder/api/link", post(link))
        .route("/ladder/api/queue", get(queue_status).post(join).delete(leave))
        .route("/ladder/api/admin/sets/{id}/resolve", post(resolve))
        .route("/ladder/api/admin/seasons", post(new_season))
}

fn off() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such route")
}

fn cfg(state: &AppState) -> Result<&super::LadderConfig, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(off)
}

async fn page_if(State(state): State<AppState>, name: &'static str) -> Result<Response, ApiError> {
    cfg(&state)?;
    Ok(page(name))
}

#[derive(Serialize)]
struct BoardRow {
    account_id: i64,
    name: String,
    rating: f64,
    rd: f64,
    wins: i64,
    losses: i64,
    provisional: bool,
}

/// `GET /ladder/api/leaderboard`: the season's rated players, by conservative rating.
async fn leaderboard(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut conn = state.db.acquire().await?;
    let season = current_season(&mut conn, now).await?;
    let season_name: String = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = ?")
            .bind(season)
            .fetch_all(&mut *conn)
            .await?;
    let mut rows = Vec::new();
    for id in ids {
        let c = rating::current(&mut conn, cfg, id, season, now).await?;
        rows.push(BoardRow {
            account_id: id,
            name: display_name(&mut conn, id).await?,
            rating: c.rating.rating,
            rd: c.rating.rd,
            wins: c.wins,
            losses: c.losses,
            provisional: c.provisional(cfg),
        });
    }
    // Established players first, each group by conservative rating.
    rows.sort_by(|x, y| {
        x.provisional.cmp(&y.provisional).then(
            (y.rating - 2.0 * y.rd).total_cmp(&(x.rating - 2.0 * x.rd)),
        )
    });
    Ok(Json(json!({"season": season_name, "players": rows})))
}

/// `GET /ladder/api/players/{id}`.
async fn player(State(state): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut conn = state.db.acquire().await?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_links WHERE account_id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    if exists.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such ladder player"));
    }
    let season = current_season(&mut conn, now).await?;
    let season_name: String = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let c = rating::current(&mut conn, cfg, id, season, now).await?;
    let history: Vec<(i64, f64, f64, f64, f64, i64)> = sqlx::query_as(
        "SELECT set_id, rating_before, rd_before, rating_after, rd_after, at
         FROM ladder_rating_history WHERE account_id = ? AND season_id = ? ORDER BY id DESC LIMIT 50",
    )
    .bind(id)
    .bind(season)
    .fetch_all(&mut *conn)
    .await?;
    let sets: Vec<(i64, i64, i64, String, i64, i64, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT id, a, b, state, wins_a, wins_b, winner, reason FROM ladder_sets
         WHERE a = ? OR b = ? ORDER BY id DESC LIMIT 20",
    )
    .bind(id)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut recent = Vec::new();
    for (sid, a, b, st, wa, wb, winner, reason) in sets {
        let (opp, mine, theirs) = if a == id { (b, wa, wb) } else { (a, wb, wa) };
        let result = match (st.as_str(), winner) {
            ("done", Some(w)) if w == id => "won".to_string(),
            ("done", Some(_)) => "lost".to_string(),
            _ => st.clone(),
        };
        recent.push(json!({
            "id": sid,
            "opponent": display_name(&mut conn, opp).await?,
            "score": format!("{mine}-{theirs}"),
            "result": result,
            "reason": reason,
        }));
    }
    Ok(Json(json!({
        "account_id": id,
        "name": display_name(&mut conn, id).await?,
        "season": season_name,
        "rating": c.rating.rating,
        "rd": c.rating.rd,
        "wins": c.wins,
        "losses": c.losses,
        "sets_played": c.sets,
        "provisional": c.provisional(cfg),
        "history": history.iter().map(|(s, rb, db, ra, da, at)| json!({
            "set_id": s, "rating_before": rb, "rd_before": db, "rating_after": ra, "rd_after": da, "at": at
        })).collect::<Vec<_>>(),
        "sets": recent,
    })))
}

/// `GET /ladder/api/sets/{id}`: the set and every game, with why it counted or not.
async fn set(State(state): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let row: Option<(i64, i64, String, i64, i64, i64, Option<i64>, Option<String>, i64, Option<i64>)> =
        sqlx::query_as(
            "SELECT a, b, state, best_of, wins_a, wins_b, winner, reason, created_at, ended_at
             FROM ladder_sets WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((a, b, st, best_of, wa, wb, winner, reason, created, ended)) = row else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
    };
    type GameRow = (Option<i64>, String, Option<String>, i64, i64, i64, i64, i64, Option<i64>, Option<i64>, Option<i64>, String, String);
    let games: Vec<GameRow> = sqlx::query_as(
        "SELECT game_no, state, reason, seen_a, seen_b, stage, char_a, char_b, winner_side,
                stocks_a, stocks_b, client, replay_sha256
         FROM ladder_games WHERE set_id = ? ORDER BY first_seen_at, id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Json(json!({
        "id": id,
        "a": {"account_id": a, "name": display_name(&mut conn, a).await?},
        "b": {"account_id": b, "name": display_name(&mut conn, b).await?},
        "state": st,
        "best_of": best_of,
        "wins": [wa, wb],
        "winner": winner,
        "reason": reason,
        "created_at": created,
        "ended_at": ended,
        "games": games.iter().map(|g| json!({
            "game_no": g.0, "state": g.1, "reason": g.2, "seen_a": g.3 == 1, "seen_b": g.4 == 1,
            "stage": g.5, "char_a": g.6, "char_b": g.7, "winner": g.8, "stocks_a": g.9,
            "stocks_b": g.10, "client": g.11, "replay_sha256": g.12,
        })).collect::<Vec<_>>(),
    })))
}

/// `GET /ladder/api/me`: membership, the linked code and the queue status.
async fn me(State(state): State<AppState>, user: WebUser) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let member = members::is_member(&mut conn, cfg.members_only, user.account_id).await?;
    let link: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT code, verified_at FROM ladder_links WHERE account_id = ?")
            .bind(user.account_id)
            .fetch_optional(&mut *conn)
            .await?;
    drop(conn);
    let status = queue::status(&state, user.account_id, now_unix()).await?;
    Ok(Json(json!({
        "account_id": user.account_id,
        "member": member,
        "code": link.as_ref().map(|l| l.0.clone()),
        "verified": link.as_ref().is_some_and(|l| l.1.is_some()),
        "spectator_id": cfg.spectator_id,
        "queue": status,
    })))
}

#[derive(Deserialize)]
struct LinkReq {
    code: String,
}

/// `POST /ladder/api/link {code}`: links (or changes) the account's connect code. A new code is
/// unproven until a broadcast proves it; a code proven by someone else is refused.
async fn link(
    State(state): State<AppState>,
    user: WebUser,
    Json(req): Json<LinkReq>,
) -> Result<StatusCode, ApiError> {
    let cfg = cfg(&state)?;
    let code = replay::normalize_code(&req.code).ok_or_else(|| {
        ApiError::new(StatusCode::BAD_REQUEST, "a connect code looks like ABCD#123")
    })?;
    let mut tx = begin_write(&state.db).await?;
    if !members::is_member(&mut tx, cfg.members_only, user.account_id).await? {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "the ladder is for members of its Discord server",
        ));
    }
    let holder: Option<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_links WHERE code = ?")
        .bind(&code)
        .fetch_optional(&mut *tx)
        .await?;
    match holder {
        Some(h) if h == user.account_id => return Ok(StatusCode::NO_CONTENT),
        Some(_) => return Err(ApiError::new(StatusCode::CONFLICT, "that connect code is linked to another account")),
        None => {}
    }
    let in_set: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state IN ('active', 'disputed') AND (a = ? OR b = ?)",
    )
    .bind(user.account_id)
    .bind(user.account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if in_set.is_some() {
        return Err(ApiError::new(StatusCode::CONFLICT, "finish your set first"));
    }
    sqlx::query(
        "INSERT INTO ladder_links (account_id, code, linked_at) VALUES (?, ?, ?)
         ON CONFLICT (account_id) DO UPDATE SET code = excluded.code, slippi_uid = NULL,
             verified_at = NULL, linked_at = excluded.linked_at",
    )
    .bind(user.account_id)
    .bind(&code)
    .bind(now_unix())
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE accounts SET connect_code = ? WHERE id = ?")
        .bind(&code)
        .bind(user.account_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM ladder_queue WHERE account_id = ?")
        .bind(user.account_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn queue_status(State(state): State<AppState>, user: WebUser) -> Result<Json<queue::Status>, ApiError> {
    cfg(&state)?;
    Ok(Json(queue::status(&state, user.account_id, now_unix()).await?))
}

/// `POST /ladder/api/queue`: join.
async fn join(State(state): State<AppState>, user: WebUser) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    match queue::join(&state, user.account_id, now_unix()).await? {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(r) => {
            let status = match r {
                queue::Refusal::NotMember => StatusCode::FORBIDDEN,
                _ => StatusCode::CONFLICT,
            };
            Err(ApiError::new(status, r.message()))
        }
    }
}

/// `DELETE /ladder/api/queue`: leave.
async fn leave(State(state): State<AppState>, user: WebUser) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    queue::leave(&state, user.account_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ResolveReq {
    /// `"a"`, `"b"` (the set's winner) or `"void"`.
    outcome: String,
}

/// `POST /ladder/api/admin/sets/{id}/resolve`: an organiser settles a disputed (or active) set.
async fn resolve(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<ResolveReq>,
) -> Result<StatusCode, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let st: Option<String> = sqlx::query_scalar("SELECT state FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    match st.as_deref() {
        None => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set")),
        Some("done") | Some("void") => return Err(ApiError::new(StatusCode::CONFLICT, "the set is over")),
        _ => {}
    }
    match req.outcome.as_str() {
        "a" | "b" => {
            sqlx::query("UPDATE ladder_sets SET state = 'active' WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            super::rating::finish_set(&mut tx, cfg, id, req.outcome == "a", now).await?;
            sqlx::query("UPDATE ladder_sets SET reason = 'decided by an organiser' WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        "void" => {
            sqlx::query(
                "UPDATE ladder_sets SET state = 'void', reason = 'voided by an organiser', ended_at = ? WHERE id = ?",
            )
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        _ => return Err(ApiError::new(StatusCode::BAD_REQUEST, "outcome is a, b or void")),
    }
    crate::audit::record(
        &mut tx,
        &crate::audit::Actor::from(&admin.0),
        "ladder.set.resolve",
        Some(&id.to_string()),
        Some(json!({"outcome": req.outcome})),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SeasonReq {
    name: String,
}

/// `POST /ladder/api/admin/seasons {name}`: ends the season and starts a new one.
async fn new_season(
    State(state): State<AppState>,
    _admin: AdminUser,
    Json(req): Json<SeasonReq>,
) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "a season name is 1 to 40 characters"));
    }
    let id = super::start_season(&state, name, now_unix()).await?;
    Ok(Json(json!({"id": id})))
}
