//! Stream overlays: pages a streamer adds in OBS as browser sources, one URL each, addressed by
//! the player's overlay key (`/overlay/{key}/scorebug|swing|recap`), and the small JSON they
//! poll. The key is the player's alone: 128 random bits, shown only on their own ladder page
//! (`GET /ladder/api/overlay-key`), replaced at once by `POST /ladder/api/overlay-key/rotate`.
//! No overlay route takes an account id. An overlay carries names, ratings, scores and win%
//! numbers, never a connect code or a recap link. A removed (anonymised) player has no overlays
//! and shows as "player {id}" on others'.
//!
//! Every overlay route answers 404 when `[ladder]` is not configured, for an unknown (or
//! rotated) key, and when the key's account is not a linked ladder player or is anonymised.

use axum::extract::{Path, State};
use rand::RngCore;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use sqlx::SqliteConnection;
use winprob::{Series, Swing};

use super::view::overlay;
use super::ApiError;
use crate::ladder::routes::main_json;
use crate::db::{begin_write, now_unix};
use crate::identity::WebUser;
use crate::ladder::{rating, LadderConfig};
use crate::recap;
use crate::state::AppState;

/// The smallest swing (win% gained by the player who made the play) the pop-up shows.
pub const MIN_SWING: f32 = 0.15;

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such overlay")
}

/// `body` as JSON that no cache keeps: an overlay key or what it unlocks is a bearer secret.
/// `per_user`: the answer depends on who is signed in (`Vary: Cookie`).
pub(crate) fn private_json(body: Value, per_user: bool) -> Response {
    let mut res = (
        [(header::CACHE_CONTROL, "no-store")],
        Json(body),
    )
        .into_response();
    if per_user {
        res.headers_mut().insert(header::VARY, header::HeaderValue::from_static("Cookie"));
    }
    res
}

/// A new overlay key: 128 random bits as 32 lowercase hex digits.
fn new_key() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// Whether `s` looks like an overlay key (so nothing else reaches the database).
fn is_key(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `GET /ladder/api/overlay-key` (signed in): the caller's own overlay key, made on first use.
pub async fn own_key(State(state): State<AppState>, user: WebUser) -> Result<Response, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    let mut tx = begin_write(&state.db).await?;
    sqlx::query("INSERT OR IGNORE INTO overlay_keys (account_id, key, created_at) VALUES (?, ?, ?)")
        .bind(user.account_id)
        .bind(new_key())
        .bind(now_unix())
        .execute(&mut *tx)
        .await?;
    let key: String = sqlx::query_scalar("SELECT key FROM overlay_keys WHERE account_id = ?")
        .bind(user.account_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(private_json(json!({"key": key}), true))
}

/// `POST /ladder/api/overlay-key/rotate` (signed in): a new overlay key for the caller; the old
/// one stops working at once.
pub async fn rotate_key(State(state): State<AppState>, user: WebUser) -> Result<Response, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    let key = new_key();
    sqlx::query(
        "INSERT INTO overlay_keys (account_id, key, created_at) VALUES (?, ?, ?)
         ON CONFLICT (account_id) DO UPDATE SET key = excluded.key, created_at = excluded.created_at",
    )
    .bind(user.account_id)
    .bind(&key)
    .bind(now_unix())
    .execute(&state.db)
    .await?;
    Ok(private_json(json!({"key": key}), true))
}

/// The ladder's config and the account behind overlay key `key`: the ladder is on, the key is
/// current, and its account is a linked ladder player who is not anonymised; 404 otherwise.
async fn subject<'a>(
    state: &'a AppState,
    conn: &mut SqliteConnection,
    key: &str,
) -> Result<(&'a LadderConfig, i64), ApiError> {
    let cfg = state.cfg.ladder.as_ref().ok_or_else(not_found)?;
    if !is_key(key) {
        return Err(not_found());
    }
    let account: i64 = sqlx::query_scalar("SELECT account_id FROM overlay_keys WHERE key = ?")
        .bind(key)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(not_found)?;
    let linked: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_links WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    if linked.is_none() || crate::anonymise::is_anonymised(conn, account).await? {
        return Err(not_found());
    }
    Ok((cfg, account))
}

async fn page_for(state: &AppState, key: &str, name: &'static str) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    subject(state, &mut conn, key).await?;
    // The key is in the address, and whether a key answers says whether it is valid: no cache
    // may keep either past a rotation.
    let mut res = crate::art::with_art(state, overlay(name)).await;
    res.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    Ok(res)
}

/// `GET /overlay/{key}/scorebug`: names, ratings and the set score of the player's current
/// or last set.
pub async fn scorebug(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    page_for(&state, &key, "overlay-scorebug").await
}

/// `GET /overlay/{key}/swing`: a pop-up for each new big swing in the player's current set.
pub async fn swing(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    page_for(&state, &key, "overlay-swing").await
}

/// `GET /overlay/{key}/recap`: the player's recap panels after a set, auto-advancing.
pub async fn recap_page(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    page_for(&state, &key, "overlay-recap").await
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

/// Every swing of at least [`MIN_SWING`] in set `set`, in the order their games' win% analysis
/// finished (each game's in play order). `mine_is_a`: the overlay player is side `a`. A swing's
/// `id` is its game, frames and maker's port, so a re-analysed game does not show its swings
/// again.
async fn set_swings(
    conn: &mut SqliteConnection,
    set: i64,
    mine_is_a: bool,
    names: (&str, &str),
) -> Result<Vec<Value>, sqlx::Error> {
    // (game id, game no, port a, port b, series, swings)
    type Row = (i64, Option<i64>, Option<i64>, Option<i64>, Option<String>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.game_no, g.port_a, g.port_b, w.series_json, w.swings_json
         FROM ladder_games g JOIN game_winprob w ON w.game_id = g.id
         WHERE g.set_id = ? AND g.state = 'counted' AND w.state = 'done' AND w.swings_json IS NOT NULL
         ORDER BY w.at, g.id",
    )
    .bind(set)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for (game_id, game_no, port_a, port_b, series, swings) in rows {
        let (Some(port_a), Some(port_b)) = (port_a, port_b) else { continue };
        let my_port = if mine_is_a { port_a } else { port_b };
        let mut swings: Vec<Swing> = serde_json::from_str(&swings).unwrap_or_default();
        swings.retain(|s| s.delta.is_finite() && s.delta >= MIN_SWING);
        swings.sort_by_key(|s| s.from_frame);
        let series: Option<Series> = series.and_then(|j| serde_json::from_str(&j).ok());
        let round = |p: f32| (f64::from(p) * 1000.0).round() / 1000.0;
        for s in swings {
            let by_me = i64::from(s.by_port) == my_port;
            let at_frame = |f| series.as_ref().and_then(|x| win_at(x, s.by_port, f));
            out.push(json!({
                "id": format!("{game_id}-{}-{}-{}", s.from_frame, s.to_frame, s.by_port),
                "game_no": game_no,
                "by_me": by_me,
                "name": if by_me { names.0 } else { names.1 },
                "kind": s.kind,
                "delta": round(s.delta),
                "from": at_frame(s.from_frame).map(round),
                "to": at_frame(s.to_frame).map(round),
            }));
        }
    }
    Ok(out)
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

/// `GET /ladder/api/overlay/{key}`: what the overlays show, from the player's seat (`me`
/// first). `set`: the current or last set (void ones skipped) with both names and current
/// ratings; `swings`: every swing of at least 15% in that set while it is active (empty
/// otherwise), oldest first, each with an `id`; `recap`: the set and version of the player's
/// latest recap.
pub async fn state_json(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (cfg, account) = subject(&state, &mut conn, &key).await?;
    let now = now_unix();
    // (id, season, a, b, state, best of, wins a, wins b)
    type SetRow = (i64, i64, i64, i64, String, i64, i64, i64);
    let row: Option<SetRow> = sqlx::query_as(
        "SELECT id, season_id, a, b, state, best_of, wins_a, wins_b FROM ladder_sets
         WHERE (a = ? OR b = ?) AND state <> 'void' AND event_id IS NULL ORDER BY id DESC LIMIT 1",

    )
    .bind(account)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let (mut set, mut swings) = (Value::Null, Vec::new());
    if let Some((id, season, a, b, st, best_of, wins_a, wins_b)) = row {
        let mine_is_a = a == account;
        let opp = if mine_is_a { b } else { a };
        let wins = if mine_is_a { [wins_a, wins_b] } else { [wins_b, wins_a] };
        let names = recap::names(&mut conn, &[account, opp]).await?;
        let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
        let me_rating = rating::current(&mut conn, cfg, account, season, now).await?.rating.rating;
        let opp_rating = rating::current(&mut conn, cfg, opp, season, now).await?.rating.rating;
        let mains = crate::ladder::mains(&mut conn, crate::ladder::MainsOf::Sets(&[id])).await?;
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
            "me": {"account_id": account, "name": name(account), "rating": me_rating,
                   "main": main_json(mains.get(&(id, account)))},
            "opponent": {"account_id": opp, "name": name(opp), "rating": opp_rating,
                         "main": main_json(mains.get(&(id, opp)))},
        });
        let (me_name, opp_name) = (name(account), name(opp));
        if st == "active" {
            swings = set_swings(&mut conn, id, mine_is_a, (&me_name, &opp_name)).await?;
        }
    }
    let recap = latest_recap(&mut conn, account)
        .await?
        .map_or(Value::Null, |(_, set_id, version)| {
            json!({"id": format!("{set_id}-{version}"), "set_id": set_id, "version": version})
        });
    Ok(private_json(json!({"set": set, "swings": swings, "recap": recap}), false))
}

/// `GET /ladder/api/overlay/{key}/recap`: the player's latest set recap for the recap
/// overlay, as the recap viewer's API gives it but without its share id or game ids: the
/// names, the season, the panels and the cards. 404 when the player has none.
pub async fn recap_json(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (_, account) = subject(&state, &mut conn, &key).await?;
    let (share, set_id, _) = latest_recap(&mut conn, account).await?.ok_or_else(not_found)?;
    // A stream is public: when the opponent opted out of public recaps it shows none.
    let opp_off: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM accounts x JOIN ladder_sets s ON x.id IN (s.a, s.b)
         WHERE s.id = ? AND x.id <> ? AND x.recaps_public = 0",
    )
    .bind(set_id)
    .bind(account)
    .fetch_one(&mut *conn)
    .await?;
    if opp_off > 0 {
        return Err(not_found());
    }
    Ok(private_json(recap_overlay_json(&mut conn, &share, set_id).await?, false))
}

/// The recap overlay's data for recap `share` of set `set_id`: the names, the season, the panels
/// and the cards, without its share id or game ids.
pub(crate) async fn recap_overlay_json(
    conn: &mut SqliteConnection,
    share: &str,
    set_id: i64,
) -> Result<Value, ApiError> {
    let r = recap::load(conn, share).await?.ok_or_else(not_found)?;
    let mut ids = vec![r.viewer];
    if let Some(recap::Card::Result { opponent, .. }) = r.cards.first() {
        ids.push(*opponent);
    }
    let names: serde_json::Map<String, Value> = recap::names(conn, &ids)
        .await?
        .into_iter()
        .map(|(id, n)| (id.to_string(), Value::String(n)))
        .collect();
    let info = recap::set_info(conn, share).await?;
    let mains = crate::ladder::routes::recap_mains(conn, info.as_ref(), r.viewer).await?;
    let season = info.and_then(|i| i.season);
    Ok(json!({
        "mains": mains,
        "set_id": set_id,
        "version": r.version,
        "viewer": r.viewer,
        "names": names,
        "season": season,
        "panels": recap::panels(&r.cards),
        "cards": r.cards,
    }))
}
