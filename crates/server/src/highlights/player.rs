//! "Clip this": either player of a done ladder set clips a moment of one of its counted games
//! (spec "Clip this"; `docs/api.md` section 10). The set page reads the game's win% line and
//! the caller's clips from [`timeline_route`], and posts a window to [`clip_route`]: 4 to 8 s,
//! up to [`PLAYER_LIMIT`] per player per set, within [`OPEN_SECS`] of the set ending, and only
//! while the opponent allows clips of their games (`hl_opp_clip`). The clip is a `player`
//! highlight whose render is queued first ([`crate::clips::PRIO_PLAYER`]).

use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use crate::clips::{CAP, FIRST_FRAME};
use crate::db::{begin_write, now_unix};
use crate::identity::WebUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Clips one player may make of one set.
pub const PLAYER_LIMIT: i64 = 5;
/// How long after a set ends its players may clip it.
pub const OPEN_SECS: i64 = 7 * 86_400;
/// The shortest clip: 4 s.
pub const MIN_FRAMES: i32 = 240;

/// A requested window made valid: `to <= from`, or a window wholly outside the game →
/// `bad_window`; clamped to the game
/// (`FIRST_FRAME ..= last_frame`); longer than [`CAP`] → cut to `from + CAP`; shorter than
/// [`MIN_FRAMES`] → `to` extended, then `from`, within the game; a game too short for that →
/// `bad_window`.
pub fn snap(from: i32, to: i32, last_frame: i32) -> Result<(i32, i32), &'static str> {
    // A window wholly outside the game is refused, not moved.
    if to <= from || last_frame < FIRST_FRAME || from > last_frame || to < FIRST_FRAME {
        return Err("bad_window");
    }
    let mut from = from.clamp(FIRST_FRAME, last_frame);
    let mut to = to.clamp(FIRST_FRAME, last_frame);
    if to - from > CAP {
        to = from + CAP;
    }
    if to - from < MIN_FRAMES {
        to = (from + MIN_FRAMES).min(last_frame);
        from = (to - MIN_FRAMES).max(FIRST_FRAME);
    }
    if to - from < MIN_FRAMES {
        return Err("bad_window");
    }
    Ok((from, to))
}

fn no_game() -> ApiError {
    ApiError::coded(StatusCode::NOT_FOUND, "no_game", "no such game")
}

/// A counted game of a done ladder set (not test data) whose player is `account`.
struct Game {
    set: i64,
    id: i64,
    /// The caller's side: 0 (`a`) or 1 (`b`).
    side: u8,
    opponent: i64,
    last_frame: i32,
    port_a: Option<i64>,
    /// `ended_at + OPEN_SECS`.
    open_until: i64,
}

async fn game_of(conn: &mut SqliteConnection, set: i64, game_no: i64, account: i64) -> Result<Game, ApiError> {
    let sql = concat!(
        "SELECT s.a, s.b, g.id, g.last_frame, g.port_a, COALESCE(s.ended_at, s.last_activity_at)
         FROM ladder_sets s JOIN ladder_games g ON g.set_id = s.id
         WHERE s.id = ? AND g.game_no = ? AND g.state = 'counted' AND s.state = 'done'
           AND s.event_id IS NULL AND NOT ",
        crate::testdata::test_set_sql!()
    );
    let row: Option<(i64, i64, i64, Option<i64>, Option<i64>, i64)> =
        sqlx::query_as(sql).bind(set).bind(game_no).fetch_optional(&mut *conn).await?;
    let Some((a, b, id, last_frame, port_a, ended)) = row else {
        return Err(no_game());
    };
    let side = if account == a {
        0
    } else if account == b {
        1
    } else {
        return Err(no_game());
    };
    let last_frame = last_frame.and_then(|f| i32::try_from(f).ok()).ok_or_else(no_game)?;
    Ok(Game {
        set,
        id,
        side,
        opponent: if side == 0 { b } else { a },
        last_frame,
        port_a,
        open_until: ended.saturating_add(OPEN_SECS),
    })
}

fn path_ids(p: Result<Path<(i64, i64)>, PathRejection>) -> Result<(i64, i64), ApiError> {
    p.map(|Path(ids)| ids).map_err(|_| no_game())
}

/// The caller's clips of set `set` (`{share_id, from, to, state}`, `state` the render job's).
async fn mine(conn: &mut SqliteConnection, set: i64, account: i64) -> Result<Vec<Value>, sqlx::Error> {
    let rows: Vec<(String, i64, i64, Option<String>)> = sqlx::query_as(
        "SELECT h.share_id, h.from_frame, h.to_frame, j.state FROM highlights h
             LEFT JOIN clip_jobs j ON j.job_kind = 'highlight' AND j.ref_id = h.id
         WHERE h.set_id = ? AND h.kind = 'player' AND h.by_account = ? ORDER BY h.id",
    )
    .bind(set)
    .bind(account)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(s, f, t, st)| json!({ "share_id": s, "from": f, "to": t, "state": st }))
        .collect())
}

async fn used(conn: &mut SqliteConnection, set: i64, account: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM highlights WHERE set_id = ? AND kind = 'player' AND by_account = ?")
        .bind(set)
        .bind(account)
        .fetch_one(conn)
        .await
}

/// `GET /ladder/api/sets/{id}/games/{n}/clips` (one of the set's two players) → 200
/// `{"series": [[frame, p], …] | null, "lower_port", "side_a_port", "first_frame",
/// "last_frame", "mine", "used", "limit", "open_until"}`; `p` is the lower port's win chance and
/// `series` is null when the game has no usable win% line. 202 `{"waiting": true}` while the
/// game is not analysed yet (the recap worker takes it; ask again in a few seconds). 404
/// `no_game` for anything else, so a stranger learns nothing.
async fn timeline_route(
    State(state): State<AppState>,
    ids: Result<Path<(i64, i64)>, PathRejection>,
    user: WebUser,
) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(no_game());
    }
    let (set, n) = path_ids(ids)?;
    let mut conn = state.db.acquire().await?;
    let g = game_of(&mut conn, set, n, user.account_id).await?;
    let wp: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT state, series_json FROM game_winprob WHERE game_id = ?")
            .bind(g.id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((wstate, series_json)) = wp else {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "waiting": true }))).into_response());
    };
    let parsed: Option<Value> = (wstate == "done")
        .then(|| series_json.and_then(|s| serde_json::from_str(&s).ok()))
        .flatten();
    let (series, lower_port) = match parsed {
        Some(v) => (v.get("points").cloned().filter(Value::is_array), v.get("lower_port").cloned()),
        None => (None, None),
    };
    let mine = mine(&mut conn, g.set, user.account_id).await?;
    let used = used(&mut conn, g.set, user.account_id).await?;
    Ok(Json(json!({
        "series": series,
        "lower_port": lower_port,
        "side_a_port": g.port_a,
        "side": g.side,
        "first_frame": FIRST_FRAME,
        "last_frame": g.last_frame,
        "mine": mine,
        "used": used,
        "limit": PLAYER_LIMIT,
        "open_until": g.open_until,
    }))
    .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipReq {
    from: i32,
    to: i32,
}

/// `POST /ladder/api/sets/{id}/games/{n}/clips {"from", "to"}` (one of the set's two players,
/// CSRF) → 201 `{"share_id"}`: a `player` highlight of the caller's side over the window made
/// valid by [`snap`], its render queued first. Refusals: 404 `no_game`; 400 `bad_window`; 409
/// `closed` (more than [`OPEN_SECS`] after the set ended); 403 `opp_clip_off` (the opponent's
/// `hl_opp_clip` is Off); 409 `limit` ([`PLAYER_LIMIT`] made in this set).
async fn clip_route(
    State(state): State<AppState>,
    ids: Result<Path<(i64, i64)>, PathRejection>,
    user: WebUser,
    body: Result<Json<ClipReq>, JsonRejection>,
) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(no_game());
    }
    let (set, n) = path_ids(ids)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let g = game_of(&mut tx, set, n, user.account_id).await?;
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_window", "bad window");
    let Ok(Json(req)) = body else {
        return Err(bad());
    };
    let (from, to) = snap(req.from, req.to, g.last_frame).map_err(|_| bad())?;
    if now > g.open_until {
        return Err(ApiError::coded(StatusCode::CONFLICT, "closed", "clipping this set has closed"));
    }
    if !super::prefs(&mut tx, g.opponent).await?.opp_clip {
        return Err(ApiError::coded(StatusCode::FORBIDDEN, "opp_clip_off", "the opponent does not allow clips"));
    }
    if used(&mut tx, g.set, user.account_id).await? >= PLAYER_LIMIT {
        return Err(ApiError::coded(StatusCode::CONFLICT, "limit", "clip limit reached"));
    }
    let (_, share) =
        super::create(&mut tx, g.set, g.id, "player", Some(user.account_id), g.side, from, to, None, now).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "share_id": share }))).into_response())
}

/// The "clip this" routes.
pub fn router() -> Router<AppState> {
    Router::new().route("/ladder/api/sets/{id}/games/{n}/clips", get(timeline_route).post(clip_route))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_clamps_caps_and_extends() {
        assert_eq!(snap(100, 50, 9000), Err("bad_window"));
        assert_eq!(snap(100, 100, 9000), Err("bad_window"));
        assert_eq!(snap(-200, 100, 9000), Ok((-123, 117)));
        assert_eq!(snap(0, 900, 9000), Ok((0, 480)));
        assert_eq!(snap(8900, 8950, 9000), Ok((8760, 9000)));
        // A game shorter than 4 s from the first frame (-123 ..= 100 is 223 frames): refused.
        assert_eq!(snap(0, 50, 100), Err("bad_window"));
        // 323 frames is enough: extended back past frame 0.
        assert_eq!(snap(0, 100, 200), Ok((-40, 200)));
        assert_eq!(snap(1000, 1300, 9000), Ok((1000, 1300)));
        // Wholly past the end or before the first frame: refused.
        assert_eq!(snap(9500, 9800, 9000), Err("bad_window"));
        assert_eq!(snap(-900, -200, 9000), Err("bad_window"));
    }
}
