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
use crate::recap;
use crate::routes::view::{meta_tags, page, page_with_head};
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
        .route("/ladder/api/admin/reports", get(open_reports))
        .route("/r/{share_id}", get(recap_page))
        .route("/r/{share_id}/{file}", get(recap_png))
        .route("/ladder/api/recaps/{share_id}", get(recap_json))
        .route("/ladder/api/recap/{share_id}/report", post(report_game))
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

/// `GET /r/{share_id}`: the recap viewer, with link-unfurl tags: the title ("A beat B 2–1"),
/// the first panel's 1200×630 image (versioned, so a rebuilt recap unfurls afresh) and a
/// large card.
async fn recap_page(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
) -> Result<Response, ApiError> {
    let cfg = cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let (r, names) = load_recap(&mut conn, &share_id).await?;
    let site = cfg.site.trim_end_matches('/');
    let host = site.split_once("://").map_or(site, |(_, h)| h);
    let url = format!("{site}/r/{share_id}");
    let image = format!("{url}/0.png?size=unfurl&v={}", r.version);
    let title = recap::share_title(&r, &names).unwrap_or_else(|| "Recap".to_owned());
    let head = meta_tags(&[
        ("property", "og:type", "website"),
        ("property", "og:site_name", host),
        ("property", "og:title", &title),
        ("property", "og:url", &url),
        ("property", "og:image", &image),
        ("name", "twitter:card", "summary_large_image"),
        ("name", "twitter:title", &title),
        ("name", "twitter:image", &image),
    ]);
    Ok(page_with_head("recap", &head))
}

/// `GET /ladder/api/recaps/{share_id}`: the recap for the viewer page. `cards` are as stored
/// (viewer-first); `panels` groups them (indexes into `cards`); `game_ids` holds one game id
/// per Game card, in card order; `players` are the set's two accounts, who may report a game.
async fn recap_json(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let (r, names) = load_recap(&mut conn, &share_id).await?;
    let info = recap::set_info(&mut conn, &share_id).await?;
    let names: serde_json::Map<String, Value> =
        names.into_iter().map(|(id, n)| (id.to_string(), Value::String(n))).collect();
    Ok(Json(json!({
        "share_id": r.share_id,
        "version": r.version,
        "viewer": r.viewer,
        "names": names,
        "season": info.as_ref().and_then(|i| i.season.clone()),
        "players": info.as_ref().map(|i| [i.players.0, i.players.1]),
        "game_ids": info.as_ref().map(|i| i.game_ids.clone()).unwrap_or_default(),
        "panels": recap::panels(&r.cards),
        "cards": r.cards,
    })))
}

#[derive(Deserialize)]
struct PngQuery {
    size: Option<String>,
}

/// `GET /r/{share_id}/{idx}.png[?size=unfurl]`: panel `idx` (of `recap::panels`) as a PNG,
/// 1080×1350 or, with `size=unfurl`, 1200×630. Rendered once per recap version and cached on
/// disk as `{share_id}-{version}-{idx}-{size}.png`; writing a new version's file deletes the
/// share's older versions. `v` in the query only busts caches. 404 for an unknown recap or a
/// bad index, 400 for an unknown size.
async fn recap_png(
    State(state): State<AppState>,
    Path((share_id, file)): Path<(String, String)>,
    query: Result<axum::extract::Query<PngQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;
    use recap::image::{ImageCtx, ImageSize};
    cfg(&state)?;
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
    let panels = recap::panels(&r.cards);
    let panel = panels.get(idx).cloned().ok_or_else(no_recap)?;
    let season = recap::set_info(&mut conn, &share_id).await?.and_then(|i| i.season);
    drop(conn);

    let dir = state.cfg.recap_image_dir();
    let path = dir.join(format!("{share_id}-{}-{idx}-{}.png", r.version, size.as_str()));
    let png = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(_) => {
            let version = r.version;
            tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ApiError> {
                let ctx = ImageCtx { cards: &r.cards, viewer: r.viewer, names: &names, season: season.as_deref() };
                let svg = recap::image::panel_svg(&ctx, &panel, size);
                let png = recap::image::render_png(&svg).map_err(ApiError::internal)?;
                if let Err(e) = write_cached(&dir, &path, &share_id, version, &png) {
                    tracing::warn!(error = %e, "recap image cache write failed");
                }
                Ok(png)
            })
            .await
            .map_err(ApiError::internal)??
        }
    };
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=300"),
        ],
        png,
    )
        .into_response())
}

/// Writes `png` to `path` (via a temporary file, so a reader never sees half a file) and
/// deletes the files of `share_id`'s other versions.
fn write_cached(
    dir: &std::path::Path,
    path: &std::path::Path,
    share_id: &str,
    version: i64,
    png: &[u8],
) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
    let tmp = dir.join(format!(".{}.tmp", hex::encode(nonce)));
    std::fs::write(&tmp, png)?;
    std::fs::rename(&tmp, path)?;
    let keep = format!("{share_id}-{version}-");
    let prefix = format!("{share_id}-");
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && !name.starts_with(&keep) {
            let _ = std::fs::remove_file(dir.join(&*name));
        }
    }
    Ok(())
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
    let in_set: Option<i64> = sqlx::query_scalar("SELECT 1 FROM ladder_games WHERE id = ? AND set_id = ?")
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
    cfg(&state)?;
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
    Ok(Json(json!({"reports": reports})))
}
