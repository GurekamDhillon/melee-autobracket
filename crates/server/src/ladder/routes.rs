//! Ladder HTTP: public pages and JSON (leaderboard, players, sets), the signed-in player's
//! routes (link a code, queue), and the organiser's (resolve a disputed set, new season).
//! Every route answers 404 when `[ladder]` is not configured.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{board, current_season, display_name, members, queue, rating};
use crate::db::{begin_write, now_unix};
use crate::identity::{AdminUser, LadderUser, WebUser};
use crate::recap;
use crate::routes::overlay;
use crate::routes::view::{meta_tags, page, page_with_head};
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ladder", get(|s: State<AppState>| page_if(s, "ladder")))
        .route("/ladder/queue", get(|s: State<AppState>| page_if(s, "ladder-queue")))
        .route("/ladder/players/{id}", get(player_page))
        .route("/ladder/sets/{id}", get(set_page))
        .route("/cards/{account}/{file}", get(crate::cards::face))
        .route("/cards/move/{account}/{season}/{character}/{file}", get(crate::movecards::move_card))
        .route("/cards/whiff/{account}/{season}/{character}/{file}", get(crate::movecards::whiff_card))
        .route("/cards/moment/{file}", get(crate::movecards::moment_card))
        .route("/badges/{account}/{season}/{character}/{file}", get(crate::movecards::badge))
        .route("/ladder/api/leaderboard", get(leaderboard))
        .route("/ladder/api/players/{id}", get(player))
        .route("/ladder/api/players/{id}/moves", get(player_moves))
        .route("/ladder/api/sets/{id}", get(set))
        .route("/ladder/api/sets/{id}/frames/{game_no}", get(frames))
        .route("/ladder/api/models", get(models))
        .route("/ladder/api/on", get(on))
        .route("/ladder/api/me", get(me))
        .route("/ladder/api/link", post(link))
        .route("/ladder/api/queue", get(queue_status).post(join).delete(leave))
        .route("/ladder/api/sets/{id}/forfeit", post(forfeit))
        .route("/ladder/api/sets/{id}/back", post(back))
        .route("/ladder/api/sets/{id}/procedure", get(procedure_state))
        .route("/ladder/api/sets/{id}/procedure/moves", post(procedure_move))
        .route("/ladder/api/sets/{id}/procedure/offers", post(procedure_offer))
        .route("/ladder/api/sets/{id}/procedure/offers/{n}/{answer}", post(procedure_answer))
        .route("/ladder/api/sets/{id}/games/{n}/keep", post(keep_game))
        .route("/ladder/api/presence", post(presence))
        .route("/ladder/api/skins/report", post(crate::skins::report::report))
        .route("/ladder/api/admin/sets/{id}/resolve", post(resolve))
        .route("/ladder/api/admin/sets/{id}/procedure", post(admin_procedure))
        .route("/ladder/api/admin/seasons", post(new_season))
        .route("/ladder/api/admin/reports", get(open_reports))
        .route("/ladder/sets/{id}/recap", get(public_recap_page))
        .route("/ladder/sets/{id}/recap/{file}", get(public_recap_png))
        .route("/ladder/api/sets/{id}/recap", get(public_recap_json))
        .route("/r/{share_id}", get(recap_page))
        .route("/r/{share_id}/{file}", get(recap_png))
        .route("/ladder/api/recaps/{share_id}", get(recap_json))
        .route("/ladder/api/recap/{share_id}/report", post(report_game))
        // Stream overlays (OBS browser sources), by the player's own overlay key.
        .route("/overlay/{key}/scorebug", get(overlay::scorebug))
        .route("/overlay/{key}/swing", get(overlay::swing))
        .route("/overlay/{key}/recap", get(overlay::recap_page))
        .route("/ladder/api/overlay/{key}", get(overlay::state_json))
        .route("/ladder/api/overlay/{key}/recap", get(overlay::recap_json))
        .route("/ladder/api/overlay-key", get(overlay::own_key))
        .route("/ladder/api/overlay-key/rotate", post(overlay::rotate_key))
}

fn off() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such route")
}

fn cfg(state: &AppState) -> Result<&super::LadderConfig, ApiError> {
    state.cfg.ladder.as_ref().ok_or_else(off)
}

async fn page_if(State(state): State<AppState>, name: &'static str) -> Result<Response, ApiError> {
    cfg(&state)?;
    Ok(crate::art::with_art(&state, page(name)).await)
}

/// `GET /ladder/players/{id}`: the player's page; 404 for an account with no ladder link, the
/// same check as [`player`]. Keep the two in step.
async fn player_page(State(state): State<AppState>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    cfg(&state)?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_links WHERE account_id = ?")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such ladder player"));
    }
    Ok(crate::art::with_art(&state, page("ladder-player")).await)
}

/// `GET /ladder/sets/{id}`: the set's page; 404 where [`set`] is (no such set, or still pending).
/// Keep the two predicates in step.
async fn set_page(State(state): State<AppState>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    cfg(&state)?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_sets WHERE id = ? AND state <> 'pending'")
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
    }
    Ok(crate::art::with_art(&state, page("ladder-set")).await)
}

/// `GET /ladder/api/models`: the id of each site model the pages may fetch from `/models/`
/// (`null` for one that is not loaded or not approved).
async fn models(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    let ids = state.models.servable_ids();
    Ok(Json(json!({
        "danger": ids.get("danger"),
        "punish": ids.get("punish"),
        "habits": ids.get("habits"),
    })))
}

/// The query of [`player_moves`]: the season (the current one when left out).
#[derive(Deserialize)]
struct MovesQuery {
    season: Option<i64>,
}

/// `GET /ladder/api/players/{account}/moves?season=N`: the player's move stats of the season
/// (`crate::moves::PlayerMove`), the badges they hold first, rarest first: `{moves: [...]}`. The
/// numbers come from their replays, so the route follows the recap opt-out: a player who turned
/// public recaps off is 404 to everybody but themselves (and then never cached). 404 for an
/// account with no ladder link.
async fn player_moves(
    State(state): State<AppState>,
    Path(account): Path<i64>,
    Query(q): Query<MovesQuery>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let not_found = || ApiError::new(StatusCode::NOT_FOUND, "no such ladder player");
    let viewer = viewer(user);
    let mut conn = state.db.acquire().await?;
    let public: Option<i64> = sqlx::query_scalar(
        "SELECT a.recaps_public FROM ladder_links l JOIN accounts a ON a.id = l.account_id WHERE l.account_id = ?",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let off = match public {
        None => return Err(not_found()),
        Some(p) => p == 0,
    };
    if off && viewer != Some(account) {
        return Err(not_found());
    }
    let season = match q.season {
        Some(s) => s,
        None => current_season(&mut conn, now_unix()).await?,
    };
    let moves = crate::moves::for_account(&mut conn, account, season).await?;
    let cache = if off { "private, no-store" } else { "public, max-age=60" };
    Ok(per_viewer(([(header::CACHE_CONTROL, HeaderValue::from_static(cache))], Json(json!({"moves": moves}))), off))
}

/// `GET /ladder/api/sets/{id}/frames/{game_no}`: the counted game's frames as the engine's
/// blob (`stats_engine::blob`), for the page's worker. No names or codes are in it, but it is
/// the set's games all the same, so it follows the recap opt-out: when a player of the set
/// turned public recaps off, only the set's players get it (uncached), anybody else 404.
/// Only for a finished set (not void or disputed); 404 for anything else, and for a replay the
/// engine cannot read. Cached for a day. The blob is fixed by the replay's sha, so the sha is
/// its `ETag` and a repeat request is answered 304 without reading the replay. The parse is
/// kept next to the replay (`<sha>.frames`), and at most [`FRAMES_PARSES`] run at once.
async fn frames(
    State(state): State<AppState>,
    Path((id, game_no)): Path<(i64, i64)>,
    req: HeaderMap,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let not_found = || ApiError::new(StatusCode::NOT_FOUND, "no such game");
    let viewer = viewer(user);
    let mut conn = state.db.acquire().await?;
    let Some((a, b, off)) = recap_privacy(&mut conn, id).await? else {
        return Err(not_found());
    };
    if off && !viewer.is_some_and(|v| v == a || v == b) {
        return Err(not_found());
    }
    let sha: Option<String> = sqlx::query_scalar(
        "SELECT g.replay_sha256 FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.id = ? AND s.state = 'done' AND g.state = 'counted' AND g.game_no = ?
         ORDER BY g.id LIMIT 1",
    )
    .bind(id)
    .bind(game_no)
    .fetch_optional(&mut *conn)
    .await?;
    drop(conn);
    let sha = sha.filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(not_found)?;
    let etag = format!("\"{sha}\"");
    // A restricted set's frames are for its two players only: never in a shared cache.
    let cache = if off { "private, no-store" } else { "public, max-age=86400" };
    let revalidate = [
        (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
        (header::ETAG, HeaderValue::from_str(&etag).map_err(|_| not_found())?),
    ];
    if req.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|v| v.split(',').any(|t| t.trim() == etag)) {
        return Ok(per_viewer((StatusCode::NOT_MODIFIED, revalidate), off));
    }
    let dir = state.cfg.replay_dir.join("ladder").join(id.to_string());
    let blob = frames_blob(dir, sha).await.ok_or_else(not_found)?;
    Ok(per_viewer(
        (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream")),
                (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            ],
            revalidate,
            blob,
        ),
        off,
    ))
}

/// Replay parses for the frames route running at once.
const FRAMES_PARSES: usize = 2;

/// The frames blob of `<dir>/<sha>.slp`: from `<sha>.frames` when it was made before, else
/// parsed (at most [`FRAMES_PARSES`] at once) and kept there. `None`: no replay, or unreadable.
async fn frames_blob(dir: std::path::PathBuf, sha: String) -> Option<Vec<u8>> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(FRAMES_PARSES);
    let cached = dir.join(format!("{sha}.frames"));
    if let Ok(blob) = tokio::fs::read(&cached).await {
        return Some(blob);
    }
    let _slot = SLOTS.acquire().await.ok()?;
    // Another request may have made it while this one waited.
    if let Ok(blob) = tokio::fs::read(&cached).await {
        return Some(blob);
    }
    let bytes = tokio::fs::read(dir.join(format!("{sha}.slp"))).await.ok()?;
    tokio::task::spawn_blocking(move || {
        let blob = stats_engine::blob::to_blob(&replay::frames(&bytes).ok()?);
        let mut nonce = [0u8; 8];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
        let tmp = dir.join(format!(".{sha}-{}.frames.tmp", hex::encode(nonce)));
        let kept = std::fs::write(&tmp, &blob).and_then(|()| std::fs::rename(&tmp, &cached));
        if let Err(e) = kept {
            let _ = std::fs::remove_file(&tmp);
            tracing::warn!(error = %e, "keeping a frames blob failed");
        }
        Some(blob)
    })
    .await
    .ok()
    .flatten()
}

/// `GET /ladder/api/on`: 204 while a ladder is configured (404 otherwise, like every route
/// here). The shell asks it whether to show the QUEUE button.
async fn on(State(state): State<AppState>) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The signed-in account behind a request, if any. Public routes take it to show the viewer
/// what is theirs (their own recap links, their own leaderboard row).
fn viewer(user: Result<WebUser, ApiError>) -> Option<i64> {
    user.ok().map(|u| u.account_id)
}

/// `body` from a route that reads the session cookie: `Vary: Cookie` always, and, when a viewer
/// is signed in (`signed_in`), `Cache-Control: no-store`, because the answer can carry what is
/// theirs alone (a recap `share_id` is a bearer link; `/me` has the connect code). No shared
/// cache may hand it to anybody else.
fn per_viewer(body: impl IntoResponse, signed_in: bool) -> Response {
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    if signed_in {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// A [`super::mains`] entry as JSON: `[character, costume]` or null.
pub(crate) fn main_json(m: Option<&(i64, i64)>) -> Value {
    m.map_or(Value::Null, |m| json!([m.0, m.1]))
}

/// `GET /ladder/api/leaderboard`: the season's top [`board::PAGE`] players by conservative
/// rating (plus the signed-in viewer's row when lower), with the season's counts (players,
/// finished sets, players queued), its latest finished sets and the sets being played now. A
/// fixed number of queries.
async fn leaderboard(
    State(state): State<AppState>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    let cfg = cfg(&state)?;
    let me = viewer(user);
    let now = now_unix();
    let mut conn = state.db.acquire().await?;
    let season = current_season(&mut conn, now).await?;
    let season_name: String = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let mut page = board::page(&mut conn, cfg, season, now, me).await?;
    let season_mains = super::mains(&mut conn, super::MainsOf::Season(season)).await?;
    let mut finishes = super::finish::season_finishes(&state.db, &mut conn, season).await?;
    let champion = super::finish::last_champion(&mut conn, cfg).await?;
    let hidden_rows = crate::anonymise::anonymised_among(
        &mut conn,
        &page.rows.iter().map(|r| r.account_id).collect::<Vec<_>>(),
    )
    .await?;
    for r in page.rows.iter_mut() {
        r.main = season_mains.get(&(0, r.account_id)).map(|m| [m.0, m.1]);
        // The medal and the foil (`finish`); an anonymised player's events stay unnamed.
        if hidden_rows.contains(&r.account_id) {
            continue;
        }
        let f = finishes.remove(&r.account_id);
        r.achievement = super::finish::achievement(f.as_ref(), champion == Some(r.account_id));
        r.best_finish = f.as_ref().map(super::finish::Finish::to_json);
    }
    let sets: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM ladder_sets WHERE season_id = ? AND state = 'done'")
            .bind(season)
            .fetch_one(&mut *conn)
            .await?;
    let queued = queue::queued_count(&mut conn, now).await?;
    type Latest = (i64, i64, i64, i64, i64, Option<i64>, Option<String>, Option<String>);
    let latest: Vec<Latest> = sqlx::query_as(concat!(
        "SELECT s.id, s.a, s.b, s.wins_a, s.wins_b, s.winner, ",
        "(SELECT ", name_sql!(), " FROM accounts a WHERE a.id = s.a), ",
        "(SELECT ", name_sql!(), " FROM accounts a WHERE a.id = s.b) ",
        "FROM ladder_sets s WHERE s.season_id = ? AND s.state = 'done' ",
        "ORDER BY s.ended_at DESC, s.id DESC LIMIT 6"
    ))
    .bind(season)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = latest.iter().flat_map(|l| [l.1, l.2]).collect();
    let hidden = crate::anonymise::anonymised_among(&mut conn, &ids).await?;
    let set_ids: Vec<i64> = latest.iter().map(|l| l.0).collect();
    let set_mains = super::mains(&mut conn, super::MainsOf::Sets(&set_ids)).await?;
    let named = |set: i64, id: i64, name: Option<String>| {
        let name = name.filter(|_| !hidden.contains(&id)).unwrap_or_else(|| format!("player {id}"));
        json!({"account_id": id, "name": name, "main": main_json(set_mains.get(&(set, id)))})
    };
    let mut recent: Vec<Value> = Vec::new();
    for (id, a, b, wa, wb, winner, na, nb) in latest {
        let recap_link = public_recap_link(&mut conn, id, me).await?;
        recent.push(json!({
            "id": id, "a": named(id, a, na), "b": named(id, b, nb), "wins": [wa, wb], "winner": winner,
            "recap": recap_link
        }));
    }
    // Sets being played now: both players (named as on the board), their season mains, the
    // games each has won so far and the set's length. Nothing about the game in progress.
    type Playing = (i64, i64, i64, i64, i64, i64, Option<String>, Option<String>);
    let playing: Vec<Playing> = sqlx::query_as(concat!(
        "SELECT s.id, s.a, s.b, s.wins_a, s.wins_b, s.best_of, ",
        "(SELECT ", name_sql!(), " FROM accounts a WHERE a.id = s.a), ",
        "(SELECT ", name_sql!(), " FROM accounts a WHERE a.id = s.b) ",
        "FROM ladder_sets s WHERE s.season_id = ? AND s.state = 'active' ORDER BY s.id DESC LIMIT 4"
    ))
    .bind(season)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = playing.iter().flat_map(|l| [l.1, l.2]).collect();
    let hidden = crate::anonymise::anonymised_among(&mut conn, &ids).await?;
    let side = |id: i64, name: Option<String>| {
        let name = name.filter(|_| !hidden.contains(&id)).unwrap_or_else(|| format!("player {id}"));
        json!({"account_id": id, "name": name, "main": main_json(season_mains.get(&(0, id)))})
    };
    let live: Vec<Value> = playing
        .into_iter()
        .map(|(id, a, b, wa, wb, best_of, na, nb)| {
            json!({"id": id, "a": side(a, na), "b": side(b, nb), "wins": [wa, wb], "best_of": best_of})
        })
        .collect();
    let season_no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let body = Json(json!({
        "season": season_name,
        "season_id": season,
        "season_no": season_no,
        "total": page.total,
        "sets": sets,
        "queued": queued,
        "players": page.rows,
        "recent": recent,
        "live": live,
    }));
    Ok(per_viewer(body, me.is_some()))
}

/// Viewer `account`'s recap of set `set`: its share id and, when its games have charts, the
/// viewer's win% through the set (every game's line joined, at most [`SPARK_POINTS`] points).
async fn set_recap(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    account: i64,
) -> Result<(Option<String>, Option<Vec<f32>>), sqlx::Error> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT share_id, cards_json FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?",
    )
    .bind(set)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((share, cards)) = row else { return Ok((None, None)) };
    let cards: Vec<recap::Card> = serde_json::from_str(&cards).unwrap_or_default();
    let line: Vec<f32> = cards
        .iter()
        .filter_map(|c| match c {
            recap::Card::Game { series: Some(s), .. } => Some(s.iter().map(|p| p.1)),
            _ => None,
        })
        .flatten()
        .collect();
    Ok((Some(share), (!line.is_empty()).then(|| thin(&line, SPARK_POINTS))))
}

/// The most points a per-set win% sparkline carries.
const SPARK_POINTS: usize = 60;

/// `points` cut to at most `n`, evenly spaced, keeping the first and last, rounded to 0.001.
fn thin(points: &[f32], n: usize) -> Vec<f32> {
    let round = |v: f32| (v * 1000.0).round() / 1000.0;
    if points.len() <= n || n < 2 {
        return points.iter().copied().map(round).collect();
    }
    (0..n).map(|i| round(points[i * (points.len() - 1) / (n - 1)])).collect()
}

/// `account`'s rating change from set `set` and the rating it came to, if the set was rated.
async fn set_rating(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    account: i64,
) -> Result<Option<(f64, f64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT rating_before, rating_after FROM ladder_rating_history
         WHERE set_id = ? AND account_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(set)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await
}

/// `GET /ladder/api/players/{id}`: the player's rating and place this season, the season's
/// rating line (`rating_history`: the rating before the first rated set, then after each, oldest
/// first), and recent sets, each with the rating change and the player's win% line. Each set's
/// recap `share_id` is there only when the player themselves asks.
async fn player(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    let cfg = cfg(&state)?;
    // Recap links are the player's own: only they see them.
    let me = viewer(user);
    let own = me == Some(id);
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
    let rank = board::rank(&mut conn, cfg, season, now, id).await?;
    let history: Vec<(i64, f64, f64, f64, f64, i64)> = sqlx::query_as(
        "SELECT set_id, rating_before, rd_before, rating_after, rd_after, at
         FROM ladder_rating_history WHERE account_id = ? AND season_id = ? ORDER BY id DESC LIMIT 50",
    )
    .bind(id)
    .bind(season)
    .fetch_all(&mut *conn)
    .await?;
    let mut line = Vec::with_capacity(history.len() + 1);
    if let Some((_, before, _, _, _, at)) = history.last() {
        line.push(json!({"set_id": null, "rating": before, "at": at}));
    }
    for (set_id, _, _, after, _, at) in history.iter().rev() {
        line.push(json!({"set_id": set_id, "rating": after, "at": at}));
    }
    let sets: Vec<(i64, i64, i64, String, i64, i64, Option<i64>, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, a, b, state, wins_a, wins_b, winner, reason, ended_at FROM ladder_sets
         WHERE (a = ? OR b = ?) AND event_id IS NULL AND state <> 'pending' ORDER BY id DESC LIMIT 20",
    )
    .bind(id)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let set_ids: Vec<i64> = sets.iter().map(|s| s.0).collect();
    let set_mains = super::mains(&mut conn, super::MainsOf::Sets(&set_ids)).await?;
    let own_main = super::mains(&mut conn, super::MainsOf::Season(season)).await?.get(&(0, id)).copied();
    let season_no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
        .bind(season)
        .fetch_one(&mut *conn)
        .await?;
    let peak: Option<f64> = sqlx::query_scalar(
        "SELECT MAX(rating_after) FROM ladder_rating_history WHERE account_id = ? AND season_id = ?",
    )
    .bind(id)
    .bind(season)
    .fetch_one(&mut *conn)
    .await?;
    let best = best_matchup(&mut conn, id, season).await?;
    // The medal and the foil (`finish`); an anonymised player's events stay unnamed.
    let hidden = crate::anonymise::is_anonymised(&mut conn, id).await?;
    let finish = if hidden {
        None
    } else {
        super::finish::season_finishes(&state.db, &mut conn, season).await?.remove(&id)
    };
    let champion = !hidden && super::finish::last_champion(&mut conn, cfg).await? == Some(id);
    let mut recent = Vec::new();
    for (sid, a, b, st, wa, wb, winner, reason, ended) in sets {
        let (opp, mine, theirs) = if a == id { (b, wa, wb) } else { (a, wb, wa) };
        let result = match (st.as_str(), winner) {
            ("done", Some(w)) if w == id => "won".to_string(),
            ("done", Some(_)) => "lost".to_string(),
            _ => st.clone(),
        };
        let (share_id, winprob) = set_recap(&mut conn, sid, id).await?;
        let share_id = share_id.filter(|_| own);
        let recap_link = public_recap_link(&mut conn, sid, me).await?;
        let delta = set_rating(&mut conn, sid, id).await?.map(|(before, after)| after - before);
        recent.push(json!({
            "id": sid,
            "opponent": display_name(&mut conn, opp).await?,
            "opponent_id": opp,
            "opponent_main": main_json(set_mains.get(&(sid, opp))),
            "score": format!("{mine}-{theirs}"),
            "wins": [mine, theirs],
            "result": result,
            "reason": reason,
            "ended_at": ended,
            "delta": delta,
            "share_id": share_id,
            "recap": recap_link,
            "winprob": winprob,
        }));
    }
    let body = Json(json!({
        "account_id": id,
        "name": display_name(&mut conn, id).await?,
        "season": season_name,
        "season_no": season_no,
        "peak": peak,
        "best_matchup": best,
        "best_finish": finish.as_ref().map(super::finish::Finish::to_json),
        "achievement": super::finish::achievement(finish.as_ref(), champion),
        "rating": c.rating.rating,
        "rd": c.rating.rd,
        "wins": c.wins,
        "losses": c.losses,
        "sets_played": c.sets,
        "provisional": c.provisional(cfg),
        "main": main_json(own_main.as_ref()),
        "rank": rank,
        "last_delta": history.first().map(|h| h.3 - h.1),
        "rating_history": line,
        "history": history.iter().map(|(s, rb, db, ra, da, at)| json!({
            "set_id": s, "rating_before": rb, "rd_before": db, "rating_after": ra, "rd_after": da, "at": at
        })).collect::<Vec<_>>(),
        "sets": recent,
    }));
    Ok(per_viewer(body, me.is_some()))
}

/// The fewest finished sets against one character before it can be a player's best matchup.
pub const BEST_MATCHUP_MIN_SETS: i64 = 3;

/// The character `account` beats most this season: over their finished sets, grouped by the
/// opponent's main in that set, the best set win share among characters met at least
/// [`BEST_MATCHUP_MIN_SETS`] times (ties: more sets, then the lower character id).
/// `{"main": [char, costume], "wins": n, "sets": n}`, the costume the one met most; or null.
async fn best_matchup(
    conn: &mut sqlx::SqliteConnection,
    account: i64,
    season: i64,
) -> Result<Value, sqlx::Error> {
    let sets: Vec<(i64, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, a, b, winner FROM ladder_sets
         WHERE season_id = ? AND state = 'done' AND (a = ? OR b = ?)",
    )
    .bind(season)
    .bind(account)
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = sets.iter().map(|s| s.0).collect();
    let mains = super::mains(conn, super::MainsOf::Sets(&ids)).await?;
    // Per character: (wins, sets, sets per costume).
    let mut per: std::collections::BTreeMap<i64, (i64, i64, std::collections::BTreeMap<i64, i64>)> =
        Default::default();
    for (sid, a, b, winner) in sets {
        let opp = if a == account { b } else { a };
        let Some(&(ch, co)) = mains.get(&(sid, opp)) else { continue };
        let e = per.entry(ch).or_default();
        e.0 += i64::from(winner == Some(account));
        e.1 += 1;
        *e.2.entry(co).or_default() += 1;
    }
    let best = per
        .iter()
        .filter(|(_, e)| e.1 >= BEST_MATCHUP_MIN_SETS)
        // Compare w1/s1 with w2/s2 exactly, then sets; iterate high to low ids so the lowest
        // id wins full ties (max_by keeps the last maximum).
        .rev()
        .max_by(|x, y| (x.1 .0 * y.1 .1).cmp(&(y.1 .0 * x.1 .1)).then(x.1 .1.cmp(&y.1 .1)));
    Ok(best.map_or(Value::Null, |(ch, (wins, n, costumes))| {
        let co = costumes.iter().rev().max_by_key(|(_, k)| **k).map_or(0, |(c, _)| *c);
        json!({"main": [ch, co], "wins": wins, "sets": n})
    }))
}

/// One player of set `set` as the set API shows them; their recap's `share_id` only when they
/// are the one asking (`own`).
async fn set_side(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    account: i64,
    own: bool,
    main: Option<&(i64, i64)>,
) -> Result<Value, sqlx::Error> {
    let rated = set_rating(conn, set, account).await?;
    let share_id = if own { set_recap(conn, set, account).await?.0 } else { None };
    Ok(json!({
        "account_id": account,
        "name": display_name(conn, account).await?,
        "rating_before": rated.map(|r| r.0),
        "rating_after": rated.map(|r| r.1),
        "share_id": share_id,
        "main": main_json(main),
    }))
}

/// `GET /ladder/api/sets/{id}`: the set and every game, with why it counted or not. Each
/// player carries their rating before and after the set (once rated); the signed-in viewer's
/// own side also carries their recap's `share_id` (once built), never the opponent's.
async fn set(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let me = viewer(user);
    let mut conn = state.db.acquire().await?;
    let row: Option<(i64, i64, String, i64, i64, i64, Option<i64>, Option<String>, i64, Option<i64>)> =
        sqlx::query_as(
            "SELECT a, b, state, best_of, wins_a, wins_b, winner, reason, created_at, ended_at
             FROM ladder_sets WHERE id = ? AND state <> 'pending'",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((a, b, st, best_of, wa, wb, winner, reason, created, ended)) = row else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
    };
    let event = super::bracket::link_of(&mut conn, id)
        .await?
        .map(|l| json!({"id": l.event_id, "name": l.event, "set": l.set}));
    type GameRow = (Option<i64>, String, Option<String>, i64, i64, i64, i64, i64, Option<i64>, Option<i64>, Option<i64>, String, String, Option<i64>, Option<i64>);
    let games: Vec<GameRow> = sqlx::query_as(
        "SELECT game_no, state, reason, seen_a, seen_b, stage, char_a, char_b, winner_side,
                stocks_a, stocks_b, client, replay_sha256, costume_a, costume_b
         FROM ladder_games WHERE set_id = ? ORDER BY first_seen_at, id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    // The direct report's columns (ladder/upload.rs), in the same order.
    let uploads: Vec<(i64, i64, i64, i64, String)> = sqlx::query_as(
        "SELECT id, uploaded_a, uploaded_b, held, end_kind
         FROM ladder_games WHERE set_id = ? ORDER BY first_seen_at, id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let set_mains = super::mains(&mut conn, super::MainsOf::Sets(&[id])).await?;
    let side_a = set_side(&mut conn, id, a, me == Some(a), set_mains.get(&(id, a))).await?;
    let side_b = set_side(&mut conn, id, b, me == Some(b), set_mains.get(&(id, b))).await?;
    let recap_link = public_recap_link(&mut conn, id, me).await?;
    let body = Json(json!({
        "id": id,
        "event": event,
        "recap": recap_link,

        "a": side_a,
        "b": side_b,
        "state": st,
        "best_of": best_of,
        "wins": [wa, wb],
        "winner": winner,
        "reason": reason,
        "created_at": created,
        "ended_at": ended,
        // The signed-in viewer plays this set and it still takes games: the page offers the
        // replay upload (`POST /ladder/api/sets/{id}/replays`, upload.rs).
        "upload": st == "active" && me.is_some_and(|m| m == a || m == b),
        "games": games.iter().zip(&uploads).map(|(g, u)| json!({
            "game_no": g.0, "state": g.1, "reason": g.2, "seen_a": g.3 == 1, "seen_b": g.4 == 1,
            "stage": g.5, "char_a": g.6, "char_b": g.7, "winner": g.8, "stocks_a": g.9,
            "stocks_b": g.10, "client": g.11, "replay_sha256": g.12,
            "costume_a": g.13, "costume_b": g.14,
            "id": u.0, "uploaded_a": u.1 == 1, "uploaded_b": u.2 == 1,
            "held": u.3 == 1, "end": u.4,
            // A lone upload the viewer, as the opponent, may confirm or dispute.
            "answer": st == "active" && g.1 == "pending" && u.3 == 0 && {
                let (from_a, from_b) = (u.1 + g.3 > 0, u.2 + g.4 > 0);
                (u.1 + u.2 > 0)
                    && ((from_a && !from_b && me == Some(b)) || (from_b && !from_a && me == Some(a)))
            },
        })).collect::<Vec<_>>(),
    }));
    Ok(per_viewer(body, me.is_some()))
}

/// `GET /ladder/api/me`: membership, the linked code and the queue status. Signed out it is
/// `{"account_id": null}` (200, not 401: every page asks, and a signed-out visitor is no error).
async fn me(
    State(state): State<AppState>,
    Query(presence): Query<Presence>,
    headers: HeaderMap,
    user: Result<LadderUser, ApiError>,
) -> Result<Response, ApiError> {
    let cfg = cfg(&state)?;
    let Ok(LadderUser(user)) = user else {
        return Ok(per_viewer(Json(json!({ "account_id": null })), false));
    };
    let mut conn = state.db.acquire().await?;
    let member = members::is_member(&mut conn, cfg.members_only, &cfg.member_allow, user.account_id).await?;
    let link: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT code, verified_at FROM ladder_links WHERE account_id = ?")
            .bind(user.account_id)
            .fetch_optional(&mut *conn)
            .await?;
    // The top bar's account menu draws its avatar from these: the Discord picture (the CDN is
    // an `img-src` of the shell pages; the URL is built here from a numeric id and a checked
    // hash only), the first letter of the name on a disc when there is none.
    let name = display_name(&mut conn, user.account_id).await?;
    let profile: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT a.discord_id, p.avatar FROM accounts a
         LEFT JOIN discord_profiles p ON p.discord_id = a.discord_id WHERE a.id = ?",
    )
    .bind(user.account_id)
    .fetch_optional(&mut *conn)
    .await?;
    let avatar = profile
        .and_then(|(id, hash)| crate::accounts::avatar_url(&id?, hash.as_deref()))
        .map(|u| format!("{u}?size=64"));
    drop(conn);
    let now = now_unix();
    legacy_presence(&state, &headers, user.account_id, now, &presence).await?;
    let status = queue::status(&state, user.account_id, now).await?;
    let body = Json(json!({
        "account_id": user.account_id,
        "name": name,
        "avatar": avatar,
        "member": member,
        "code": link.as_ref().map(|l| l.0.clone()),
        "verified": link.as_ref().is_some_and(|l| l.1.is_some()),
        "spectator_id": cfg.spectator_id,
        "queue": status,
        // The account menu shows Admin to organisers only (the admin pages check again).
        "admin": state.cfg.identity.as_ref().is_some_and(|id| crate::identity::is_admin(&user.groups, id)),
    }));
    Ok(per_viewer(body, true))
}

#[derive(Deserialize)]
struct LinkReq {
    code: String,
}

/// `POST /ladder/api/link {code}`: links (or changes) the account's connect code. A new code is
/// unproven until a broadcast proves it; a code proven by someone else is refused. Refusals
/// carry a `code`: `bad_code`, `not_member`, `code_in_use`, `in_set` (with `set_id`).
async fn link(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Json(req): Json<LinkReq>,
) -> Result<StatusCode, ApiError> {
    let cfg = cfg(&state)?;
    let code = replay::normalize_code(&req.code).ok_or_else(|| {
        ApiError::coded(StatusCode::BAD_REQUEST, "bad_code", "a connect code looks like ABCD#123")
    })?;
    let mut tx = begin_write(&state.db).await?;
    if !members::is_member(&mut tx, cfg.members_only, &cfg.member_allow, user.account_id).await? {
        return Err(ApiError::coded(
            StatusCode::FORBIDDEN,
            "not_member",
            "the ladder is for members of its Discord server",
        ));
    }
    let holder: Option<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_links WHERE code = ?")
        .bind(&code)
        .fetch_optional(&mut *tx)
        .await?;
    match holder {
        Some(h) if h == user.account_id => return Ok(StatusCode::NO_CONTENT),
        Some(_) => {
            return Err(ApiError::coded(
                StatusCode::CONFLICT,
                "code_in_use",
                "that connect code is linked to another account",
            ))
        }
        None => {}
    }
    let in_set: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state IN ('pending', 'active', 'disputed') AND (a = ? OR b = ?)",
    )
    .bind(user.account_id)
    .bind(user.account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(set) = in_set {
        return Err(ApiError::coded(StatusCode::CONFLICT, "in_set", "finish your set first").with("set_id", set));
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

/// `?busy=1` on `POST presence` (and a bearer's `GET queue` / `GET me`): the game client is still
/// in another game, so this poll is no sign that it is ready for a pending pairing
/// ([`queue::touch`]).
#[derive(Deserialize, Default)]
struct Presence {
    #[serde(default)]
    busy: Option<u8>,
}

impl Presence {
    fn busy(&self) -> bool {
        self.busy.is_some_and(|b| b != 0)
    }
}

/// A GET is never presence for a web session (security audit L9: a cross-site top-level
/// navigation carries the cookie and would start the victim's set). A bearer's GET (the game
/// client, which a hostile page cannot make) still is, until the client moves to `POST presence`.
async fn legacy_presence(
    state: &AppState,
    headers: &HeaderMap,
    account: i64,
    now: i64,
    presence: &Presence,
) -> Result<(), ApiError> {
    if headers.contains_key(header::AUTHORIZATION) {
        queue::touch(state, account, now, presence.busy()).await?;
    }
    Ok(())
}

async fn queue_status(
    State(state): State<AppState>,
    Query(presence): Query<Presence>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let now = now_unix();
    legacy_presence(&state, &headers, user.account_id, now, &presence).await?;
    Ok(per_viewer(Json(queue::status(&state, user.account_id, now).await?), true))
}

/// Who is calling: the game client (a bearer) or the website's queue page (a web session).
fn seen_by(headers: &HeaderMap, presence: &Presence) -> queue::Seen {
    if headers.contains_key(header::AUTHORIZATION) {
        queue::Seen::Client { busy: presence.busy() }
    } else {
        queue::Seen::Page
    }
}

/// `POST /ladder/api/presence` (`?busy=1` allowed): the player's client or queue page is here,
/// so their side of a pending pairing is ready and they are no longer `away`
/// ([`queue::touch`]); it is also the heartbeat that keeps their queue entry alive. A web
/// session needs the CSRF header and Origin, as every write does; a bearer does not. Answers
/// the queue status, as `GET /ladder/api/queue`.
async fn presence(
    State(state): State<AppState>,
    Query(presence): Query<Presence>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let now = now_unix();
    queue::touch_as(&state, user.account_id, now, seen_by(&headers, &presence)).await?;
    Ok(per_viewer(Json(queue::status(&state, user.account_id, now).await?), true))
}

/// `POST /ladder/api/queue`: join. Refusals carry a `code`: `not_member`, `no_code`, `in_set` (with
/// `set_id`), `in_bracket` (a bracket set in play, with `event_id` and `bracket_set`) or
/// `cooldown` (with `until`).
async fn join(
    State(state): State<AppState>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    let seen = seen_by(&headers, &Presence::default());
    match queue::join_as(&state, user.account_id, now_unix(), seen).await? {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(r) => {
            let status = match r {
                queue::Refusal::NotMember => StatusCode::FORBIDDEN,
                _ => StatusCode::CONFLICT,
            };
            let err = ApiError::coded(status, r.code(), r.message());
            Err(match r {
                queue::Refusal::InSet(set) => err.with("set_id", set),
                queue::Refusal::InBracket(event, set) => err.with("event_id", event).with("bracket_set", set),
                queue::Refusal::Cooldown { until } => err.with("until", until),
                _ => err,
            })
        }
    }
}

/// The player's side (0 = a, 1 = b) of set `id`, which must be in play.
async fn own_active_set(
    conn: &mut sqlx::SqliteConnection,
    id: i64,
    account: i64,
) -> Result<i64, ApiError> {
    let row: Option<(i64, i64, String)> = sqlx::query_as("SELECT a, b, state FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((a, b, st)) = row.filter(|r| r.0 == account || r.1 == account) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
    };
    if st != "active" {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_active", "the set is not in play"));
    }
    Ok(if a == account { 0 } else if b == account { 1 } else { 0 })
}

/// `POST /ladder/api/sets/{id}/forfeit`: the player leaves the set in play ("Forfeit set?" in the
/// game): the opponent wins it. Answers the set as the upload does (`set`: state, wins `[me, opponent]`).
async fn forfeit(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let side = own_active_set(&mut tx, id, user.account_id).await?;
    super::ingest::forfeit(&mut tx, cfg, id, side, "forfeit: left the set", now).await?;
    let (st, wa, wb): (String, i64, i64) = sqlx::query_as("SELECT state, wins_a, wins_b FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    tracing::info!(set = id, account = user.account_id, "a player forfeited a ladder set");
    let wins = if side == 0 { [wa, wb] } else { [wb, wa] };
    Ok(Json(json!({ "set": { "id": id, "state": st, "wins": wins } })))
}

/// `POST /ladder/api/sets/{id}/back`: the players are linked again after a disconnect: the
/// between-games wait (ingest.rs `settle`) ends.
async fn back(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    let mut tx = begin_write(&state.db).await?;
    own_active_set(&mut tx, id, user.account_id).await?;
    sqlx::query("UPDATE ladder_sets SET rejoin_by = NULL WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // A bracket set's procedure timers run again (procedure.rs).
    super::procedure::sync_pause(&mut tx, id, now_unix()).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The longest a procedure long-poll holds (`wait`, seconds).
const PROC_WAIT_MAX: u64 = 25;

/// The player's slot (0 = side a) in set `id`: 404 for no such set, 403 for an account not
/// playing it.
async fn procedure_side(conn: &mut sqlx::SqliteConnection, id: i64, account: i64) -> Result<u8, ApiError> {
    let row: Option<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    match row {
        None => Err(ApiError::new(StatusCode::NOT_FOUND, "no such set")),
        Some((a, _)) if a == account => Ok(0),
        Some((_, b)) if b == account => Ok(1),
        Some(_) => Err(ApiError::coded(StatusCode::FORBIDDEN, "not_your_set", "only the set's players see its procedure")),
    }
}

/// `ProcedureState` of set `id` for `slot` (404 `no_procedure` for a set without one).
async fn procedure_view(state: &AppState, id: i64, slot: u8) -> Result<(Value, i64), ApiError> {
    let site = cfg(state)?.site.clone();
    let mut conn = state.db.acquire().await?;
    let Some(l) = super::procedure::load(&mut conn, id).await? else {
        return Err(ApiError::coded(StatusCode::NOT_FOUND, "no_procedure", "this set has no procedure"));
    };
    let st = l
        .state()
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("procedure log: {e}")))?;
    let keep = super::procedure::keep_offer(&mut conn, id, l.row.game).await?;
    let playing = state.ladder.relay.following(id);
    let rev = l.row.rev;
    Ok((super::procedure::view_json(&l, &st, slot, now_unix(), playing, keep, &site), rev))
}

/// The capabilities a request announces (`X-Procedure-Steps`).
fn procedure_caps(headers: &HeaderMap) -> Option<Vec<String>> {
    headers
        .get("x-procedure-steps")
        .and_then(|v| v.to_str().ok())
        .map(super::procedure::parse_caps)
}

#[derive(Deserialize)]
struct ProcedureQuery {
    rev: Option<i64>,
    wait: Option<u64>,
}

/// `GET /ladder/api/sets/{id}/procedure?rev=N&wait=25`: the set's `ProcedureState` for one of its
/// players, at once when its `rev` is not `N`, else after the next change or `wait` seconds (at
/// most 25). The request counts as the player's presence (the return window) and records the
/// `X-Procedure-Steps` it carries.
async fn procedure_state(
    State(state): State<AppState>,
    Query(q): Query<ProcedureQuery>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let now = now_unix();
    let slot = {
        let mut tx = begin_write(&state.db).await?;
        let slot = procedure_side(&mut tx, id, user.account_id).await?;
        super::procedure::presence(&mut tx, id, slot, procedure_caps(&headers), now).await?;
        tx.commit().await?;
        slot
    };
    let mut rx = state.ladder.procs.subscribe(id);
    let wait = std::time::Duration::from_secs(q.wait.unwrap_or(PROC_WAIT_MAX).min(PROC_WAIT_MAX));
    let until = tokio::time::Instant::now() + wait;
    loop {
        // Marked seen before the read: a change committed after it wakes the wait below (marked
        // after, a move landing between the read and the mark would be missed until `wait`).
        rx.borrow_and_update();
        let (body, rev) = procedure_view(&state, id, slot).await?;
        state.ladder.procs.publish(id, rev);
        if q.rev != Some(rev) || tokio::time::Instant::now() >= until {
            return Ok(per_viewer(Json(body), true));
        }
        match tokio::time::timeout_at(until, rx.changed()).await {
            Ok(Ok(())) | Err(_) => continue,
            Ok(Err(_)) => return Ok(per_viewer(Json(body), true)),
        }
    }
}

#[derive(Deserialize)]
struct MoveReq {
    rev: i64,
    game_no: u8,
    kind: String,
    value: i32,
}

/// The kinds a player sends to `/procedure/moves`.
const PLAYER_MOVES: [&str; 4] = ["character", "strike", "ban", "pick"];

/// Appends player `slot`'s move to set `id` and answers its new state, or 409 `{code, state}`
/// with the fresh state (`stale`, `not_your_turn`, `not_in_pool`, `stage_clause`, `done`,
/// `wrong_kind`).
async fn procedure_append(
    state: &AppState,
    id: i64,
    account: i64,
    headers: &HeaderMap,
    at: Option<(i64, u8)>,
    kind: bracket::procedure::MvKind,
    value: i32,
) -> Result<Response, ApiError> {
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let slot = procedure_side(&mut tx, id, account).await?;
    // Without `rev` and `game_no` (an offer or an answer to one), the move is for the state as
    // it is now.
    let (rev, game_no) = match at {
        Some(at) => at,
        None => super::procedure::set_row(&mut tx, id).await?.map_or((0, 0), |r| (r.rev, r.game)),
    };
    let mv = bracket::procedure::Mv { seq: 0, slot, kind, value, by: bracket::procedure::By::Player, at: 0 };
    let r = super::procedure::append(&mut tx, id, rev, game_no, mv, now, None).await?;
    // Presence after the move: new `X-Procedure-Steps` bump the revision, and checked before the
    // move they would make a client's first move (at the revision it just read) `stale`.
    super::procedure::presence(&mut tx, id, slot, procedure_caps(headers), now).await?;
    tx.commit().await?;
    let (body, new_rev) = procedure_view(state, id, slot).await?;
    state.ladder.procs.publish(id, new_rev);
    match r {
        Ok(_) => Ok(per_viewer(Json(body), true)),
        Err(e) => {
            // A ladder set's stage clause is Dave's stupid rule: `dsr`.
            let code = if e == bracket::procedure::ProcError::StageClause && body["stage_rule"].is_string() {
                "dsr"
            } else {
                e.code()
            };
            tracing::info!(set = id, slot, code, "procedure move refused (P01)");
            Err(ApiError::coded(StatusCode::CONFLICT, code, e.to_string()).with("state", body))
        }
    }
}

/// `POST /ladder/api/sets/{id}/procedure/moves` `{rev, game_no, kind, value}`: a strike, ban, pick
/// (a stage id) or character declaration (an external character id).
async fn procedure_move(
    State(state): State<AppState>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
    Json(req): Json<MoveReq>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let kind = PLAYER_MOVES
        .contains(&req.kind.as_str())
        .then(|| bracket::procedure::MvKind::parse(&req.kind))
        .flatten()
        .ok_or_else(|| ApiError::coded(StatusCode::BAD_REQUEST, "bad_kind", "kind must be character, strike, ban or pick"))?;
    procedure_append(&state, id, user.account_id, &headers, Some((req.rev, req.game_no)), kind, req.value).await
}

#[derive(Deserialize)]
struct OfferReq {
    /// A stage id to agree on, or
    stage: Option<u16>,
    /// `"clause"`: to waive the stage clause.
    waive: Option<String>,
    rev: Option<i64>,
    game_no: Option<u8>,
}

/// `POST /ladder/api/sets/{id}/procedure/offers` `{stage}` or `{waive: "clause"}` (and optionally
/// `rev`, `game_no`): a gentleman's offer to the opponent; one open offer per player, a new one
/// replaces theirs. The state, or 409 as a move (`not_in_pool` for a stage not in the event's
/// list, `wrong_kind` when the procedure allows no such offer, `done` once the stage is chosen).
async fn procedure_offer(
    State(state): State<AppState>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
    Json(req): Json<OfferReq>,
) -> Result<Response, ApiError> {
    use bracket::procedure::MvKind;
    cfg(&state)?;
    let (kind, value) = match (req.stage, req.waive.as_deref()) {
        (Some(stage), None) => (MvKind::Offer, i32::from(stage)),
        (None, Some("clause")) => (MvKind::Waive, 0),
        _ => return Err(ApiError::coded(StatusCode::BAD_REQUEST, "bad_offer", "stage, or waive: clause")),
    };
    let at = req.rev.zip(req.game_no);
    procedure_append(&state, id, user.account_id, &headers, at, kind, value).await
}

#[derive(Deserialize, Default)]
struct AnswerReq {
    rev: Option<i64>,
    game_no: Option<u8>,
}

/// `POST /ladder/api/sets/{id}/procedure/offers/{n}/{accept|decline}`: the answer to the
/// opponent's offer `n`. Accepting a stage ends the stage steps on it; accepting a waiver drops
/// the stage clause for the game. 409 `stale` when there is no such open offer, `not_your_turn`
/// for one's own.
async fn procedure_answer(
    State(state): State<AppState>,
    headers: HeaderMap,
    LadderUser(user): LadderUser,
    Path((id, n, answer)): Path<(i64, i32, String)>,
    body: Option<Json<AnswerReq>>,
) -> Result<Response, ApiError> {
    use bracket::procedure::MvKind;
    cfg(&state)?;
    let kind = match answer.as_str() {
        "accept" => MvKind::Accept,
        "decline" => MvKind::Decline,
        _ => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route")),
    };
    let req = body.map(|b| b.0).unwrap_or_default();
    procedure_append(&state, id, user.account_id, &headers, req.rev.zip(req.game_no), kind, n).await
}

/// `POST /ladder/api/sets/{id}/games/{n}/keep`: the player keeps procedure game `n`'s game that was
/// played on another stage than the chosen one; once both have, it counts. 204; 404 `no_keep`
/// when there is no such game to keep.
async fn keep_game(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path((id, n)): Path<(i64, u8)>,
) -> Result<StatusCode, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let slot = procedure_side(&mut tx, id, user.account_id).await?;
    super::procedure::presence(&mut tx, id, slot, None, now).await?;
    let kept = super::procedure::keep(&mut tx, cfg, id, n, slot, now).await?;
    tx.commit().await?;
    if !kept {
        return Err(ApiError::coded(StatusCode::NOT_FOUND, "no_keep", "no game of this set to keep"));
    }
    if let Some(rev) = {
        let mut conn = state.db.acquire().await?;
        super::procedure::set_row(&mut conn, id).await?.map(|r| r.rev)
    } {
        state.ladder.procs.publish(id, rev);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /ladder/api/queue`: leave.
async fn leave(State(state): State<AppState>, LadderUser(user): LadderUser) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    queue::leave(&state, user.account_id, now_unix()).await?;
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
    resolve_set(&state, &crate::audit::Actor::from(&admin.0), id, &req.outcome).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Settles ladder set `id` for `actor`: `outcome` `"a"` or `"b"` (that side wins the set, rated
/// as any finished set) or `"void"`. 404 for an unknown set, 409 for one that is over, 400 for
/// another outcome. Shared by the ladder's admin route and the organiser page.
pub(crate) async fn resolve_set(
    state: &AppState,
    actor: &crate::audit::Actor,
    id: i64,
    outcome: &str,
) -> Result<(), ApiError> {
    let cfg = cfg(state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let st: Option<(String, Option<i64>)> = sqlx::query_as("SELECT state, event_id FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if st.as_ref().is_some_and(|s| s.1.is_some()) {
        return Err(ApiError::coded(
            StatusCode::CONFLICT,
            "bracket_set",
            "a bracket set is decided in the event's review queue",
        ));
    }
    match st.map(|s| s.0).as_deref() {
        None => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set")),
        Some("done") | Some("void") => return Err(ApiError::new(StatusCode::CONFLICT, "the set is over")),
        Some("pending") => return Err(ApiError::new(StatusCode::CONFLICT, "the set has not started")),
        _ => {}
    }
    match outcome {
        "a" | "b" => {
            sqlx::query("UPDATE ladder_sets SET state = 'active' WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            super::rating::finish_set(&mut tx, cfg, id, outcome == "a", now).await?;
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
        actor,
        "ladder.set.resolve",
        Some(&id.to_string()),
        Some(json!({"outcome": outcome})),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// An organiser's override of a set's procedure: `action` and its argument.
#[derive(Deserialize)]
pub(crate) struct ProcedureOverride {
    /// `undo`, `set_stage` (`stage`), `set_first` (`side`: `"a"` or `"b"`), `restart_game`,
    /// `pause`, `resume` or `extend` (`secs`, 1 to 600).
    pub action: String,
    pub stage: Option<u16>,
    pub side: Option<String>,
    pub secs: Option<u32>,
}

/// `POST /ladder/api/admin/sets/{id}/procedure {action, ...}`: an organiser's override.
async fn admin_procedure(
    State(state): State<AppState>,
    admin: AdminUser,
    Path(id): Path<i64>,
    Json(req): Json<ProcedureOverride>,
) -> Result<StatusCode, ApiError> {
    procedure_override(&state, &crate::audit::Actor::from(&admin.0), id, &req).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Applies an organiser's override to ladder set `id`'s procedure, audited. 400 `bad_action`
/// for an unknown action or a missing argument; 404 `no_procedure` for a set without one; 409
/// with the engine's code when it refuses (`not_in_pool`, `done`, ...). Shared by the ladder's
/// admin route and the organiser page.
pub(crate) async fn procedure_override(
    state: &AppState,
    actor: &crate::audit::Actor,
    id: i64,
    req: &ProcedureOverride,
) -> Result<(), ApiError> {
    use super::procedure::OrgAction;
    cfg(state)?;
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_action", "unknown action or missing argument");
    let action = match req.action.as_str() {
        "undo" => OrgAction::Undo,
        "set_stage" => OrgAction::SetStage(req.stage.ok_or_else(bad)?),
        "set_first" => OrgAction::SetFirst(match req.side.as_deref() {
            Some("a") => 0,
            Some("b") => 1,
            _ => return Err(bad()),
        }),
        "restart_game" => OrgAction::RestartGame,
        "pause" => OrgAction::Pause,
        "resume" => OrgAction::Resume,
        "extend" => OrgAction::Extend(req.secs.filter(|s| (1..=600).contains(s)).ok_or_else(bad)?),
        _ => return Err(bad()),
    };
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    if super::procedure::load(&mut tx, id).await?.is_none() {
        return Err(ApiError::coded(StatusCode::NOT_FOUND, "no_procedure", "no set with a procedure"));
    }
    if let Err(e) = super::procedure::organiser(&mut tx, id, action, now).await? {
        return Err(ApiError::coded(StatusCode::CONFLICT, e.code(), e.to_string()));
    }
    crate::audit::record(
        &mut tx,
        actor,
        "ladder.set.procedure",
        Some(&id.to_string()),
        Some(json!({"action": req.action, "stage": req.stage, "side": req.side, "secs": req.secs})),
    )
    .await?;
    let rev = super::procedure::set_row(&mut tx, id).await?.map(|r| r.rev);
    tx.commit().await?;
    if let Some(rev) = rev {
        state.ladder.procs.publish(id, rev);
    }
    tracing::info!(set = id, action = req.action, "procedure override by an organiser");
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct SeasonReq {
    pub name: String,
}

/// `POST /ladder/api/admin/seasons {name}`: ends the season and starts a new one.
async fn new_season(
    State(state): State<AppState>,
    admin: AdminUser,
    Json(req): Json<SeasonReq>,
) -> Result<Json<Value>, ApiError> {
    let id = start_season_as(&state, &crate::audit::Actor::from(&admin.0), &req.name).await?;
    Ok(Json(json!({"id": id})))
}

/// Ends the open season and starts `name` (1 to 40 characters) for `actor`, in the audit log.
pub(crate) async fn start_season_as(
    state: &AppState,
    actor: &crate::audit::Actor,
    name: &str,
) -> Result<i64, ApiError> {
    cfg(state)?;
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "a season name is 1 to 40 characters"));
    }
    let id = super::start_season(state, name, now_unix()).await?;
    let mut conn = state.db.acquire().await?;
    crate::audit::record(&mut conn, actor, "ladder.season.start", Some(&id.to_string()), Some(json!({"name": name}))).await?;
    Ok(id)
}

/// Whether set `set` has a player who opted out of public recaps, and who its players are.
/// `None` for an unknown set.
pub(crate) async fn recap_privacy(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
) -> Result<Option<(i64, i64, bool)>, sqlx::Error> {
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT s.a, s.b, (SELECT COUNT(*) FROM accounts x WHERE x.id IN (s.a, s.b) AND x.recaps_public = 0)
         FROM ladder_sets s WHERE s.id = ?",
    )
    .bind(set)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(a, b, off)| (a, b, off > 0)))
}

/// Whether the public may see set `set`'s recaps at all: no player opted out. (A player of the
/// set always may.)
pub(crate) async fn recap_visible(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    viewer: Option<i64>,
) -> Result<bool, sqlx::Error> {
    Ok(match recap_privacy(conn, set).await? {
        None => false,
        Some((a, b, off)) => !off || viewer.is_some_and(|v| v == a || v == b),
    })
}

/// The public recap's address for set `set` as `viewer` may see it: `None` when the set has
/// no recap or it is hidden from them.
pub(crate) async fn public_recap_link(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    viewer: Option<i64>,
) -> Result<Option<String>, sqlx::Error> {
    let any: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM recaps WHERE scope = 'set' AND subject_id = ? LIMIT 1")
            .bind(set)
            .fetch_optional(&mut *conn)
            .await?;
    if any.is_none() || !recap_visible(conn, set, viewer).await? {
        return Ok(None);
    }
    Ok(Some(format!("/ladder/sets/{set}/recap")))
}

/// 404 unless `viewer` may see the recap `share_id`. Returns whether the set is restricted
/// (a player opted out, so only its players get here and nothing may be cached).
async fn recap_access(
    conn: &mut sqlx::SqliteConnection,
    share_id: &str,
    viewer: Option<i64>,
) -> Result<bool, ApiError> {
    let set: Option<i64> = sqlx::query_scalar("SELECT subject_id FROM recaps WHERE share_id = ? AND scope = 'set'")
        .bind(share_id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(set) = set else { return Ok(false) };
    let Some((a, b, off)) = recap_privacy(conn, set).await? else { return Err(no_recap()) };
    if off && !viewer.is_some_and(|v| v == a || v == b) {
        return Err(no_recap());
    }
    Ok(off)
}

/// The recap the public address of set `set` shows `viewer`: their own when they played it,
/// else the winner's (side `a`'s when there is none). `(share id, is the viewer's own)`.
/// 404 when there is none or it is hidden from them.
pub(crate) async fn public_share(
    conn: &mut sqlx::SqliteConnection,
    set: i64,
    viewer: Option<i64>,
) -> Result<(String, bool), ApiError> {
    if !recap_visible(conn, set, viewer).await? {
        return Err(no_recap());
    }
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT r.share_id, r.account_id FROM recaps r JOIN ladder_sets s ON s.id = r.subject_id
         WHERE r.scope = 'set' AND r.subject_id = ?
         ORDER BY (r.account_id = ?) DESC, (r.account_id = s.winner) DESC, (r.account_id = s.a) DESC
         LIMIT 1",
    )
    .bind(set)
    .bind(viewer.unwrap_or(-1))
    .fetch_optional(&mut *conn)
    .await?;
    let (share, owner) = row.ok_or_else(no_recap)?;
    Ok((share, viewer == Some(owner)))
}

fn no_recap() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such recap")
}

/// The recap `share_id` and its players' current names; 404 for a malformed or unknown id.
async fn load_recap(
    conn: &mut sqlx::SqliteConnection,
    share_id: &str,
) -> Result<(recap::Recap, std::collections::HashMap<i64, String>), ApiError> {
    if !recap::is_share_id(share_id) {
        return Err(no_recap());
    }
    let r = recap::load(conn, share_id).await?.ok_or_else(no_recap)?;
    let mut ids = vec![r.viewer];
    if let Some(recap::Card::Result { opponent, .. }) = r.cards.first() {
        ids.push(*opponent);
    }
    let names = recap::names(conn, &ids).await?;
    Ok((r, names))
}

/// `GET /r/{share_id}`: the recap viewer, with link-unfurl tags: the title ("A 2–1 B"),
/// the first panel's 1200×630 image (by [`recap::edition`], so a rebuilt recap or a renamed
/// player unfurls afresh) and a large card.
async fn recap_page(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    let me = viewer(user);
    let mut conn = state.db.acquire().await?;
    recap_access(&mut conn, &share_id, me).await?;
    recap_head(&state, &mut conn, &share_id, &format!("/r/{share_id}"), me).await
}

/// The recap viewer page for `share_id` at `path`, with its unfurl tags (images under `path`).
async fn recap_head(
    state: &AppState,
    conn: &mut sqlx::SqliteConnection,
    share_id: &str,
    path: &str,
    me: Option<i64>,
) -> Result<Response, ApiError> {
    let cfg = cfg(state)?;
    let (r, names) = load_recap(conn, share_id).await?;
    let site = cfg.site.trim_end_matches('/');
    let host = site.split_once("://").map_or(site, |(_, h)| h);
    let url = format!("{site}{path}");
    let image = format!("{url}/0.png?size=unfurl&v={}", recap::edition(r.version, &names));
    let title = recap::share_title(&r, &names).unwrap_or_else(|| "Recap".to_owned());
    let head = meta_tags(&[
        ("property", "og:type", "website"),
        ("property", "og:site_name", host),
        ("property", "og:title", &title),
        ("property", "og:url", &url),
        ("property", "og:image", &image),
        ("property", "og:image:width", "1200"),
        ("property", "og:image:height", "630"),
        ("name", "twitter:card", "summary_large_image"),
        ("name", "twitter:title", &title),
        ("name", "twitter:image", &image),
    ]);
    let mut res = per_viewer(crate::art::with_art(state, page_with_head("recap", &head)).await, me.is_some());
    unlisted(&mut res);
    Ok(res)
}

/// `GET /ladder/sets/{id}/recap`: the set's recap at a stable public address (see
/// [`public_share`]). 404 when the set has none or a player opted out and the viewer is not
/// one of the two.
async fn public_recap_page(
    State(state): State<AppState>,
    Path(set): Path<i64>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let me = viewer(user);
    let mut conn = state.db.acquire().await?;
    let (share, _) = public_share(&mut conn, set, me).await?;
    recap_head(&state, &mut conn, &share, &format!("/ladder/sets/{set}/recap"), me).await
}

/// `GET /ladder/api/sets/{id}/recap`: [`recap_json`] for the public address: the rating band
/// and the share id only when the viewer is the recap's own player.
async fn public_recap_json(
    State(state): State<AppState>,
    Path(set): Path<i64>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let me = viewer(user);
    let mut conn = state.db.acquire().await?;
    let (share, own) = public_share(&mut conn, set, me).await?;
    drop(conn);
    let Json(v) = recap_body(&state, &share, own).await?;
    Ok(per_viewer(Json(v), me.is_some()))
}

/// `GET /ladder/sets/{id}/recap/{idx}.png[?size=unfurl]`: [`recap_png`] for the public address.
async fn public_recap_png(
    State(state): State<AppState>,
    Path((set, file)): Path<(i64, String)>,
    query: Result<axum::extract::Query<PngQuery>, axum::extract::rejection::QueryRejection>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (share, _) = public_share(&mut conn, set, viewer(user)).await?;
    drop(conn);
    png_response(&state, &share, &file, query).await
}

/// A recap is shared by link only: search engines leave it out, and its address (a bearer
/// link) is never sent on as a referrer.
fn unlisted(res: &mut Response) {
    let h = res.headers_mut();
    h.insert("x-robots-tag", HeaderValue::from_static("noindex"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
}

/// `GET /ladder/api/recaps/{share_id}`: the recap for the viewer page. `cards` are as stored
/// (viewer-first); `panels` groups them (indexes into `cards`); `game_ids` holds one game id
/// per Game card, in card order, and `game_frames` each one's length in frames; `players` are
/// the set's two accounts, who may report a game.
///
/// For the page's model tabs: `models` are the ids of the site models the page may fetch
/// (`/ladder/api/models`); `band` the viewer's rating quartile (0..3, `null` unrated); per
/// game, in card order, `frames` the address of its frames blob (`null` when the server has
/// none to give) and `ports` the viewer's port in it.
async fn recap_json(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let me = viewer(user);
    let mut conn = state.db.acquire().await?;
    recap_access(&mut conn, &share_id, me).await?;
    drop(conn);
    let body = recap_body(&state, &share_id, true).await?;
    Ok(per_viewer(body, me.is_some()))
}

/// The recap viewer's JSON for `share_id`. `personal` is false for a public view of somebody
/// else's recap: no rating band (it is the recap owner's quartile) and no share id.
async fn recap_body(state: &AppState, share_id: &str, personal: bool) -> Result<Json<Value>, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (r, names) = load_recap(&mut conn, share_id).await?;
    let info = recap::set_info(&mut conn, share_id).await?;
    let band = match &info {
        Some(i) if personal => rating_band(&mut conn, i.season_id, r.viewer).await?,
        _ => None,
    };
    let mains = recap_mains(&mut conn, info.as_ref(), r.viewer).await?;
    drop(conn);
    let mut frames = Vec::new();
    let mut ports = Vec::new();
    if let Some(i) = &info {
        let viewer_is_a = r.viewer == i.players.0;
        for g in &i.games {
            ports.push(if viewer_is_a { g.ports.0 } else { g.ports.1 });
            let url = match (&g.replay_sha256, g.game_no) {
                (Some(sha), Some(no)) if i.done && g.counted && is_sha(sha) => {
                    let path = state.cfg.replay_dir.join("ladder").join(i.set_id.to_string()).join(format!("{sha}.slp"));
                    tokio::fs::try_exists(&path)
                        .await
                        .unwrap_or(false)
                        .then(|| format!("/ladder/api/sets/{}/frames/{no}", i.set_id))
                }
                _ => None,
            };
            frames.push(url);
        }
    }
    let ids = state.models.servable_ids();
    let names: serde_json::Map<String, Value> =
        names.into_iter().map(|(id, n)| (id.to_string(), Value::String(n))).collect();
    Ok(Json(json!({
        "share_id": personal.then(|| r.share_id.clone()),
        "version": r.version,
        "viewer": r.viewer,
        "names": names,
        "season": info.as_ref().and_then(|i| i.season.clone()),
        "set_id": info.as_ref().map(|i| i.set_id),
        "players": info.as_ref().map(|i| [i.players.0, i.players.1]),
        "game_ids": info.as_ref().map(|i| i.game_ids.clone()).unwrap_or_default(),
        "game_frames": info.as_ref().map(|i| i.game_frames.clone()).unwrap_or_default(),
        "frames": frames,
        "ports": ports,
        "band": band,
        "models": {
            "danger": ids.get("danger"),
            "punish": ids.get("punish"),
            "habits": ids.get("habits"),
        },
        "mains": mains,
        "panels": recap::panels(&r.cards),
        "cards": r.cards,
    })))
}

/// A replay's stored name: hex digits only (a SHA-256), so it is safe as a file name.
fn is_sha(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `account`'s rating quartile among the season's rated players (those with a set): 0 for the
/// lowest quarter, 3 for the highest. `None` while the account is unrated.
async fn rating_band(
    conn: &mut sqlx::SqliteConnection,
    season_id: i64,
    account: i64,
) -> Result<Option<u8>, sqlx::Error> {
    let row: Option<(i64, i64)> = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM ladder_ratings o
                  WHERE o.season_id = r.season_id AND o.sets > 0 AND o.rating < r.rating),
                (SELECT COUNT(*) FROM ladder_ratings o WHERE o.season_id = r.season_id AND o.sets > 0)
         FROM ladder_ratings r WHERE r.season_id = ? AND r.account_id = ? AND r.sets > 0",
    )
    .bind(season_id)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.filter(|&(_, n)| n > 0).map(|(below, n)| ((4 * below) / n).clamp(0, 3) as u8))
}

/// The set's two players' `[character, costume]` in the set, viewer first (null when unknown).
pub(crate) async fn recap_mains(
    conn: &mut sqlx::SqliteConnection,
    info: Option<&recap::SetInfo>,
    viewer: i64,
) -> Result<Value, sqlx::Error> {
    let Some(info) = info else { return Ok(Value::Null) };
    let m = super::mains(conn, super::MainsOf::Sets(&[info.set_id])).await?;
    let (a, b) = info.players;
    let opp = if viewer == a { b } else { a };
    Ok(json!([main_json(m.get(&(info.set_id, viewer))), main_json(m.get(&(info.set_id, opp)))]))
}

#[derive(Deserialize)]
struct PngQuery {
    size: Option<String>,
}

/// `GET /r/{share_id}/{idx}.png[?size=unfurl]`: panel `idx` (of `recap::panels`) as a PNG,
/// 1080×1350 or, with `size=unfurl`, 1200×630. Rendered once per recap edition and cached on
/// disk (`recap::image_cache`). `v` in the query only busts caches. 404 for an unknown recap or a
/// bad index, 400 for an unknown size.
async fn recap_png(
    State(state): State<AppState>,
    Path((share_id, file)): Path<(String, String)>,
    query: Result<axum::extract::Query<PngQuery>, axum::extract::rejection::QueryRejection>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    recap_access(&mut conn, &share_id, viewer(user)).await?;
    drop(conn);
    png_response(&state, &share_id, &file, query).await
}

async fn png_response(
    state: &AppState,
    share_id: &str,
    file: &str,
    query: Result<axum::extract::Query<PngQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, ApiError> {
    use recap::image::{ImageCtx, ImageSize};
    cfg(state)?;
    let share_id = share_id.to_owned();
    let idx: usize = file
        .strip_suffix(".png")
        .filter(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse().ok())
        .ok_or_else(no_recap)?;
    let size = match query.map(|q| q.0.size) {
        Ok(None) => ImageSize::Story,
        Ok(Some(s)) if s == "story" => ImageSize::Story,
        Ok(Some(s)) if s == "unfurl" => ImageSize::Unfurl,
        _ => return Err(ApiError::new(StatusCode::BAD_REQUEST, "size is story or unfurl")),
    };
    let mut conn = state.db.acquire().await?;
    let (r, names) = load_recap(&mut conn, &share_id).await?;
    let restricted = match recap::set_info(&mut conn, &share_id).await? {
        Some(i) => recap_privacy(&mut conn, i.set_id).await?.is_some_and(|p| p.2),
        None => false,
    };
    let panels = recap::panels(&r.cards);
    let panel = panels.get(idx).cloned().ok_or_else(no_recap)?;
    let season = recap::set_info(&mut conn, &share_id).await?.and_then(|i| i.season);
    drop(conn);

    let edition = recap::edition(r.version, &names);
    let render = move || {
        let ctx = ImageCtx { cards: &r.cards, viewer: r.viewer, names: &names, season: season.as_deref() };
        recap::image::render_png(&recap::image::panel_svg(&ctx, &panel, size))
    };
    let dir = state.cfg.recap_image_dir();
    let png = recap::image_cache::cached_png(dir, &share_id, &edition, idx, size, render)
        .await
        .map_err(ApiError::internal)?;
    // A set a player opted out of reaches only its players: nothing may cache it.
    let cache = if restricted { "private, no-store" } else { "public, max-age=300" };
    let mut res = (
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, cache),
        ],
        png,
    )
        .into_response();
    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Cookie"));
    unlisted(&mut res);
    Ok(res)
}

#[derive(Deserialize)]
struct ReportReq {
    game_id: i64,
}

/// `POST /ladder/api/recap/{share_id}/report {game_id}`: a player of the set flags one of its
/// games for an organiser. It records the report and nothing else; a second report of the same
/// game by the same player, while the first is open, is a no-op. 404 for an unknown recap or a
/// game outside its set; 403 for anyone not in the set.
async fn report_game(
    State(state): State<AppState>,
    user: WebUser,
    Path(share_id): Path<String>,
    Json(req): Json<ReportReq>,
) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    if !recap::is_share_id(&share_id) {
        return Err(no_recap());
    }
    let mut tx = begin_write(&state.db).await?;
    let info = recap::set_info(&mut tx, &share_id).await?.ok_or_else(no_recap)?;
    if user.account_id != info.players.0 && user.account_id != info.players.1 {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "only the set's players can report its games"));
    }
    // A pending game is not on the recap (`set_info` and the cards leave it out): not reportable.
    let in_set: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM ladder_games WHERE id = ? AND set_id = ? AND state <> 'pending'",
    )
    .bind(req.game_id)
    .bind(info.set_id)
    .fetch_optional(&mut *tx)
    .await?;
    if in_set.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such game in this set"));
    }
    sqlx::query("INSERT OR IGNORE INTO game_reports (game_id, account_id, created_at) VALUES (?, ?, ?)")
        .bind(req.game_id)
        .bind(user.account_id)
        .bind(now_unix())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /ladder/api/admin/reports`: the open game reports, oldest first, with the set and game
/// they are about and the reporter's name.
async fn open_reports(State(state): State<AppState>, _admin: AdminUser) -> Result<Json<Value>, ApiError> {
    open_reports_json(&state).await.map(Json)
}

/// The open game reports, oldest first (`GET /ladder/api/admin/reports`).
pub(crate) async fn open_reports_json(state: &AppState) -> Result<Value, ApiError> {
    cfg(state)?;
    let mut conn = state.db.acquire().await?;
    // (id, game, reporter, created, set, game number, game state)
    type ReportRow = (i64, i64, i64, i64, i64, Option<i64>, String);
    let rows: Vec<ReportRow> = sqlx::query_as(
        "SELECT r.id, r.game_id, r.account_id, r.created_at, g.set_id, g.game_no, g.state
         FROM game_reports r JOIN ladder_games g ON g.id = r.game_id
         WHERE r.resolved_at IS NULL ORDER BY r.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut reports = Vec::with_capacity(rows.len());
    for (id, game_id, account_id, created_at, set_id, game_no, game_state) in rows {
        reports.push(json!({
            "id": id,
            "game_id": game_id,
            "account_id": account_id,
            "name": display_name(&mut conn, account_id).await?,
            "created_at": created_at,
            "set_id": set_id,
            "game_no": game_no,
            "game_state": game_state,
        }));
    }
    Ok(json!({"reports": reports}))
}
