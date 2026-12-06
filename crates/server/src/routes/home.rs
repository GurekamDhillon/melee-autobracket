//! `GET /v1/home`: the landing page's numbers that no other route gives: the ladder sets
//! finished since a time the page names (its own midnight), the day's movers, and each
//! event's format.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::db::now_unix;
use crate::ladder::{board, current_season, mains, routes::main_json, MainsOf};
use crate::routes::ApiError;
use crate::state::AppState;

/// How far back the movers look (seconds).
const MOVERS_WINDOW: i64 = 86_400;
/// The most movers listed.
const MOVERS: usize = 5;
/// The earliest `since` accepted: two days back, so a page's midnight in any zone fits.
const SINCE_MAX: i64 = 2 * 86_400;

#[derive(Deserialize)]
pub struct HomeQuery {
    since: Option<i64>,
}

/// `{ sets_since, movers, formats }`. `sets_since`: the season's ladder sets finished at or after
/// `since` (clamped to the last two days; the last 24 hours without one), null without a ladder.
/// `movers`: up to five players whose rating moved in the last 24 hours, largest move first, each
/// with their place now and the place their rating before those sets would have held (the board's
/// own order: established first, then rating − 2·rd). `formats`: event id to format.
pub async fn home(State(state): State<AppState>, Query(q): Query<HomeQuery>) -> Result<Json<Value>, ApiError> {
    let now = now_unix();
    let mut conn = state.db.acquire().await?;
    let formats: Vec<(i64, String)> = sqlx::query_as("SELECT id, format FROM events").fetch_all(&mut *conn).await?;
    let formats: serde_json::Map<String, Value> =
        formats.into_iter().map(|(id, f)| (id.to_string(), Value::String(f))).collect();
    let Some(cfg) = state.cfg.ladder.as_ref() else {
        return Ok(Json(json!({ "sets_since": null, "movers": [], "formats": formats })));
    };
    let season = current_season(&mut conn, now).await?;
    let since = q.since.unwrap_or(now - MOVERS_WINDOW).clamp(now - SINCE_MAX, now);
    let sets_since: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ladder_sets WHERE season_id = ? AND state = 'done' AND ended_at >= ?",
    )
    .bind(season)
    .bind(since)
    .fetch_one(&mut *conn)
    .await?;

    // Each player's first rating in the window (before its first set), oldest row first.
    let before: Vec<(i64, f64, f64)> = sqlx::query_as(
        "SELECT account_id, rating_before, rd_before FROM (
             SELECT account_id, rating_before, rd_before,
                    ROW_NUMBER() OVER (PARTITION BY account_id ORDER BY id) AS n
             FROM ladder_rating_history WHERE season_id = ? AND at >= ?)
         WHERE n = 1",
    )
    .bind(season)
    .bind(now - MOVERS_WINDOW)
    .fetch_all(&mut *conn)
    .await?;
    let before: HashMap<i64, (f64, f64)> = before.into_iter().map(|(id, r, rd)| (id, (r, rd))).collect();
    let page = board::page(&mut conn, cfg, season, now, None).await?;
    let season_mains = mains(&mut conn, MainsOf::Season(season)).await?;

    // The board as it stood: the moved players' ratings from before the window, the rest as now.
    let mut then: Vec<(bool, f64, i64)> = page
        .rows
        .iter()
        .map(|r| {
            let v = before.get(&r.account_id).map_or(r.rating - 2.0 * r.rd, |(b, rd)| b - 2.0 * rd);
            (r.provisional, v, r.account_id)
        })
        .collect();
    then.sort_by(|x, y| x.0.cmp(&y.0).then(y.1.total_cmp(&x.1)).then(x.2.cmp(&y.2)));
    let rank_then: HashMap<i64, usize> = then.iter().enumerate().map(|(i, t)| (t.2, i + 1)).collect();

    let mut movers: Vec<(f64, Value)> = page
        .rows
        .iter()
        .filter_map(|r| {
            let (b, _) = before.get(&r.account_id)?;
            let change = r.rating - b;
            Some((
                change,
                json!({
                    "account_id": r.account_id,
                    "name": r.name,
                    "main": main_json(season_mains.get(&(0, r.account_id))),
                    "rank": r.rank,
                    "rank_before": rank_then.get(&r.account_id),
                    "rating": r.rating,
                    "change": change,
                }),
            ))
        })
        .collect();
    movers.sort_by(|x, y| y.0.abs().total_cmp(&x.0.abs()));
    let movers: Vec<Value> = movers.into_iter().take(MOVERS).map(|m| m.1).collect();
    Ok(Json(json!({ "sets_since": sets_since, "movers": movers, "formats": formats })))
}
