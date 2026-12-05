//! Stream overlays: pages a streamer adds in OBS as browser sources, one URL each, addressed by
//! the player's account id (`/overlay/{account}/scorebug|swing|recap`), and the small JSON they
//! poll. An overlay is public, so it carries only what the public ladder pages do: names,
//! ratings, scores and win% numbers, never a connect code or a recap link. A removed
//! (anonymised) player has no overlays and shows as "player {id}" on others'.
//!
//! Every route answers 404 when `[ladder]` is not configured, for an account that is not a
//! linked ladder player, and for an anonymised one.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};
use sqlx::SqliteConnection;
use winprob::{Series, Swing};

use super::view::overlay;
use super::ApiError;
use crate::db::now_unix;
use crate::ladder::{rating, LadderConfig};
use crate::recap;
use crate::state::AppState;

/// The smallest swing (win% gained by the player who made the play) the pop-up shows.
pub const MIN_SWING: f32 = 0.15;

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such overlay")
}

/// The ladder's config when `account` may have overlays: the ladder is on and the account is a
/// linked ladder player who is not anonymised; 404 otherwise.
async fn subject<'a>(
    state: &'a AppState,
    conn: &mut SqliteConnection,
    account: i64,
) -> Result<&'a LadderConfig, ApiError> {
    let cfg = state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    let linked: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_links WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    if linked.is_none() || crate::anonymise::is_anonymised(conn, account).await? {
        return Err(not_found());
    }
    Ok(cfg)
}

async fn page_for(state: &AppState, account: i64, name: &'static str) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    subject(state, &mut conn, account).await?;
    Ok(overlay(name))
}

/// `GET /overlay/{account}/scorebug`: names, ratings and the set score of the player's current
/// or last set.
pub async fn scorebug(State(state): State<AppState>, Path(account): Path<i64>) -> Result<Response, ApiError> {
    page_for(&state, account, "overlay-scorebug").await
}

/// `GET /overlay/{account}/swing`: a pop-up for each new big swing in the player's current set.
pub async fn swing(State(state): State<AppState>, Path(account): Path<i64>) -> Result<Response, ApiError> {
    page_for(&state, account, "overlay-swing").await
}

/// `GET /overlay/{account}/recap`: the player's recap panels after a set, auto-advancing.
pub async fn recap_page(State(state): State<AppState>, Path(account): Path<i64>) -> Result<Response, ApiError> {
    page_for(&state, account, "overlay-recap").await
}

/// The win% at `frame` of the player on `port`: the series' last point at or before it.
fn win_at(series: &Series, port: u8, frame: i32) -> Option<f32> {
    let mut p = series.points.first()?.1;
    for &(f, v) in &series.points {
        if f > frame {
            break;
        }
        p = v;
    }
    Some(if port == series.lower_port { p } else { 1.0 - p })
}

/// The latest swing of at least [`MIN_SWING`] in set `set`: from the game whose win% analysis
/// finished last and has one, that game's biggest. `mine` is the overlay player's side (`a`).
async fn latest_swing(
    conn: &mut SqliteConnection,
    set: i64,
    mine_is_a: bool,
    names: (&str, &str),
) -> Result<Option<Value>, sqlx::Error> {
    // (game id, game no, port a, port b, series, swings, analysed at)
    type Row = (i64, Option<i64>, Option<i64>, Option<i64>, Option<String>, String, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.game_no, g.port_a, g.port_b, w.series_json, w.swings_json, w.at
         FROM ladder_games g JOIN game_winprob w ON w.game_id = g.id
         WHERE g.set_id = ? AND g.state = 'counted' AND w.state = 'done' AND w.swings_json IS NOT NULL
         ORDER BY w.at DESC, g.id DESC",
    )
    .bind(set)
    .fetch_all(&mut *conn)
    .await?;
    for (game_id, game_no, port_a, port_b, series, swings, at) in rows {
        let (Some(port_a), Some(port_b)) = (port_a, port_b) else { continue };
        let my_port = if mine_is_a { port_a } else { port_b };
        let swings: Vec<Swing> = serde_json::from_str(&swings).unwrap_or_default();
        let Some(best) = swings
            .into_iter()
            .filter(|s| s.delta >= MIN_SWING && s.delta.is_finite())
            .max_by(|x, y| x.delta.total_cmp(&y.delta))
        else {
            continue;
        };
        let by_me = i64::from(best.by_port) == my_port;
        let series: Option<Series> = series.and_then(|j| serde_json::from_str(&j).ok());
        let at_frame = |f| series.as_ref().and_then(|s| win_at(s, best.by_port, f));
        let round = |p: f32| (f64::from(p) * 1000.0).round() / 1000.0;
        return Ok(Some(json!({
            "id": format!("{game_id}-{at}"),
            "game_no": game_no,
            "by_me": by_me,
            "name": if by_me { names.0 } else { names.1 },
            "kind": best.kind,
            "delta": round(best.delta),
            "from": at_frame(best.from_frame).map(round),
            "to": at_frame(best.to_frame).map(round),
        })));
    }
    Ok(None)
}

/// The share id, set and version of the player's latest set recap, if any. The share id stays
/// on the server: a recap link is its owner's alone.
async fn latest_recap(conn: &mut SqliteConnection, account: i64) -> Result<Option<(String, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.share_id, r.subject_id, r.version FROM recaps r JOIN ladder_sets s ON s.id = r.subject_id
         WHERE r.scope = 'set' AND r.account_id = ? ORDER BY s.id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await
}

/// `GET /ladder/api/overlay/{account}`: what the overlays show, from the player's seat (`me`
/// first). `set`: the current or last set (void ones skipped) with both names and current
/// ratings; `swing`: its latest swing of at least 15% (`id` changes with each new one);
/// `recap`: the set and version of the player's latest recap.
pub async fn state_json(State(state): State<AppState>, Path(account): Path<i64>) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let cfg = subject(&state, &mut conn, account).await?;
    let now = now_unix();
    // (id, season, a, b, state, best of, wins a, wins b)
    type SetRow = (i64, i64, i64, i64, String, i64, i64, i64);
    let row: Option<SetRow> = sqlx::query_as(
        "SELECT id, season_id, a, b, state, best_of, wins_a, wins_b FROM ladder_sets
         WHERE (a = ? OR b = ?) AND state <> 'void' ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let (mut set, mut swing) = (Value::Null, Value::Null);
    if let Some((id, season, a, b, st, best_of, wins_a, wins_b)) = row {
        let mine_is_a = a == account;
        let opp = if mine_is_a { b } else { a };
        let wins = if mine_is_a { [wins_a, wins_b] } else { [wins_b, wins_a] };
        let names = recap::names(&mut conn, &[account, opp]).await?;
        let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
        let me_rating = rating::current(&mut conn, cfg, account, season, now).await?.rating.rating;
        let opp_rating = rating::current(&mut conn, cfg, opp, season, now).await?.rating.rating;
        let season_name: Option<String> = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
            .bind(season)
            .fetch_optional(&mut *conn)
            .await?;
        set = json!({
            "id": id,
            "state": st,
            "best_of": best_of,
            "wins": wins,
            "season": season_name,
            "me": {"account_id": account, "name": name(account), "rating": me_rating},
            "opponent": {"account_id": opp, "name": name(opp), "rating": opp_rating},
        });
        let (me_name, opp_name) = (name(account), name(opp));
        swing = latest_swing(&mut conn, id, mine_is_a, (&me_name, &opp_name)).await?.unwrap_or(Value::Null);
    }
    let recap = latest_recap(&mut conn, account)
        .await?
        .map_or(Value::Null, |(_, set_id, version)| {
            json!({"id": format!("{set_id}-{version}"), "set_id": set_id, "version": version})
        });
    Ok(Json(json!({"account_id": account, "set": set, "swing": swing, "recap": recap})))
}

/// `GET /ladder/api/overlay/{account}/recap`: the player's latest set recap for the recap
/// overlay, as the recap viewer's API gives it but without its share id or game ids: the
/// names, the season, the panels and the cards. 404 when the player has none.
pub async fn recap_json(State(state): State<AppState>, Path(account): Path<i64>) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    subject(&state, &mut conn, account).await?;
    let (share, set_id, _) = latest_recap(&mut conn, account).await?.ok_or_else(not_found)?;
    let r = recap::load(&mut conn, &share).await?.ok_or_else(not_found)?;
    let mut ids = vec![r.viewer];
    if let Some(recap::Card::Result { opponent, .. }) = r.cards.first() {
        ids.push(*opponent);
    }
    let names: serde_json::Map<String, Value> = recap::names(&mut conn, &ids)
        .await?
        .into_iter()
        .map(|(id, n)| (id.to_string(), Value::String(n)))
        .collect();
    let season = recap::set_info(&mut conn, &share).await?.and_then(|i| i.season);
    Ok(Json(json!({
        "set_id": set_id,
        "version": r.version,
        "viewer": r.viewer,
        "names": names,
        "season": season,
        "panels": recap::panels(&r.cards),
        "cards": r.cards,
    })))
}
