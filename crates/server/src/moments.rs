//! Moment (dusk) cards, design part 5: 1-of-1 cards of single kill hits from ladder replays.
//!
//! [`select`] runs after each move-stats tick (`crate::moves::start`): each settled counted game
//! is looked at once, and each side's kill with a tracked move at [`MIN_PERCENT`] or more and at a
//! higher opponent % than an earlier kill that account made with that character's move this
//! season (a new best; a move's first kill is never one) becomes a `card_moments` row; at most
//! one per game and side, the highest.
//!
//! The figure is drawn locally (`assets-private/silhouettes/moment_render.py`): the organiser
//! fetches the moments still lacking art ([`export`], `autobracket admin moments export`), renders
//! and traces them, and sends each `<id>.svg` back ([`import`], `autobracket admin moments
//! import`), which puts it in the art pack as `moments/<id>.svg` and marks the moment ready.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit::{self, Actor};
use crate::auth::{To, ToFile};
use crate::db::{begin_write, now_unix};
use crate::movecards::{Moment, Silhouette};
use crate::routes::ApiError;
use crate::state::AppState;

/// Settled games looked at per run.
pub const BATCH: i64 = 50;
/// Moves whose value is not the opponent's %: never a moment.
pub const UNTRACKED: [&str; 2] = ["ledgedash", "tech"];
/// How many frames after a move starts its hit is looked for in the replay ([`hit_at`]).
pub const HIT_WINDOW: usize = 120;
/// The lowest opponent % a moment's kill can be at.
pub const MIN_PERCENT: f32 = 100.0;

/// A stored event: `[frame, hit, kill, value, angle]` (`game_moves.events_json`).
type Event = (i32, u8, u8, f32, Option<f32>);

fn events(json: &str) -> Vec<Event> {
    serde_json::from_str(json).unwrap_or_default()
}

/// The kill events of `events` as `(value, frame)`.
fn kills(events: &[Event]) -> impl Iterator<Item = (f32, i32)> + '_ {
    events.iter().filter(|e| e.1 == 1 && e.2 == 1).map(|e| (e.3, e.0))
}

/// One side's candidate in one game: of `moves` (`(move, events)` of the game's side) and each
/// move's best kill value before this game (absent: no kill yet, so no best to beat), the highest
/// kill at [`MIN_PERCENT`] or more that beats its move's best: `(move, frame, value)`. Ties: the
/// earlier frame.
pub fn candidate<'a>(
    moves: &'a [(String, Vec<Event>)],
    best_before: &BTreeMap<&str, f32>,
) -> Option<(&'a str, i32, f32)> {
    let mut out: Option<(&str, i32, f32)> = None;
    for (mv, evs) in moves {
        if UNTRACKED.contains(&mv.as_str()) {
            continue;
        }
        for (value, frame) in kills(evs) {
            if value < MIN_PERCENT || !best_before.get(mv.as_str()).is_some_and(|b| value > *b) {
                continue;
            }
            let better = match out {
                None => true,
                Some((_, f, v)) => value > v || (value == v && frame < f),
            };
            if better {
                out = Some((mv, frame, value));
            }
        }
    }
    out
}

/// Looks at up to [`BATCH`] settled games not looked at yet, oldest first, and stores their
/// moments. A game waits while an earlier counted game of its season has no move stats yet, so
/// "best so far" always counts every earlier game. Returns how many moments it made.
pub async fn select(db: &SqlitePool, now: i64) -> Result<usize, sqlx::Error> {
    type Waiting = (i64, String, String, i64, i64, i64);
    let waiting: Vec<Waiting> = sqlx::query_as(
        "SELECT m.game_id, m.state, g.state, s.season_id, s.a, s.b
         FROM game_moves_state m JOIN ladder_games g ON g.id = m.game_id JOIN ladder_sets s ON s.id = g.set_id
         WHERE m.moments = 0 AND NOT EXISTS (
           SELECT 1 FROM ladder_games g2 JOIN ladder_sets s2 ON s2.id = g2.set_id
           LEFT JOIN game_moves_state m2 ON m2.game_id = g2.id
           WHERE s2.season_id = s.season_id AND g2.state = 'counted' AND g2.id < g.id AND m2.game_id IS NULL)
         ORDER BY m.game_id LIMIT ?",
    )
    .bind(BATCH)
    .fetch_all(db)
    .await?;
    let mut made = 0;
    for (game_id, settled, game_state, season, a, b) in waiting {
        let mut tx = begin_write(db).await?;
        if settled == "done" && game_state == "counted" {
            for (side, account) in [(0i64, a), (1, b)] {
                if let Some((mv, frame, value)) = side_moment(&mut tx, game_id, side, season, account).await? {
                    let done = sqlx::query(
                        "INSERT OR IGNORE INTO card_moments (game_id, side, account_id, season_id, frame, move, value,
                             kill, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, 1, ?)",
                    )
                    .bind(game_id)
                    .bind(side)
                    .bind(account)
                    .bind(season)
                    .bind(frame)
                    .bind(&mv)
                    .bind(value)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                    made += done.rows_affected() as usize;
                }
            }
        }
        sqlx::query("UPDATE game_moves_state SET moments = 1 WHERE game_id = ?")
            .bind(game_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
    Ok(made)
}

/// The moment of side `side` (`account`) of game `game_id`, if any: `(move, frame, value)`.
async fn side_moment(
    conn: &mut SqliteConnection,
    game_id: i64,
    side: i64,
    season: i64,
    account: i64,
) -> Result<Option<(String, i32, f32)>, sqlx::Error> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT character, move, events_json FROM game_moves WHERE game_id = ? AND side = ? AND kills > 0 ORDER BY move",
    )
    .bind(game_id)
    .bind(side)
    .fetch_all(&mut *conn)
    .await?;
    let Some(character) = rows.first().map(|r| r.0.clone()) else { return Ok(None) };
    let moves: Vec<(String, Vec<Event>)> = rows.into_iter().map(|(_, mv, e)| (mv, events(&e))).collect();
    // Each move's best kill earlier in the season (by game id), as this account and character.
    let earlier: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.move, m.events_json FROM game_moves m JOIN ladder_games g ON g.id = m.game_id
         JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.season_id = ? AND g.state = 'counted' AND g.id < ? AND m.character = ? AND m.kills > 0
           AND CASE m.side WHEN 0 THEN s.a ELSE s.b END = ?",
    )
    .bind(season)
    .bind(game_id)
    .bind(&character)
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    let mut best: BTreeMap<String, f32> = BTreeMap::new();
    for (mv, e) in earlier {
        for (value, _) in kills(&events(&e)) {
            let b = best.entry(mv.clone()).or_insert(value);
            *b = b.max(value);
        }
    }
    let best: BTreeMap<&str, f32> = best.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    Ok(candidate(&moves, &best).map(|(mv, frame, value)| (mv.to_owned(), frame, value)))
}

// ---- the card ----------------------------------------------------------------------------------

/// A moment's card data: `(account, season, character, move, moment)`; `None` for no such row or
/// a game with an unknown character.
pub async fn card(
    conn: &mut SqliteConnection,
    id: i64,
) -> Result<Option<(i64, i64, String, String, Moment)>, sqlx::Error> {
    type Row = (i64, i64, i64, i64, String, f64, i64, i64, i64);
    let row: Option<Row> = sqlx::query_as(
        "SELECT c.account_id, c.season_id, c.side, c.frame, c.move, c.value, c.kill, g.char_a, g.char_b
         FROM card_moments c JOIN ladder_games g ON g.id = c.game_id WHERE c.id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|(account, season, side, frame, mv, value, kill, ca, cb)| {
        let character = crate::moves::character_name(if side == 0 { ca } else { cb })?;
        Some((account, season, character.to_owned(), mv, Moment { id, frame, value: value as f32, kill: kill == 1 }))
    }))
}

// ---- export and import -------------------------------------------------------------------------

/// One moment still lacking art, as `moment_render.py` reads it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pending {
    pub id: i64,
    /// The replay, relative to the ladder's replay store (`<replay_dir>/ladder`): `<set>/<sha>.slp`.
    pub replay: String,
    /// The attacker's port, 1..4.
    pub port: i64,
    /// The Slippi frame of the hit ([`hit_at`]).
    pub frame: i32,
    /// The attacker's facing on that frame: 1 right, -1 left.
    pub facing: i8,
    pub character: String,
    #[serde(rename = "move")]
    pub mv: String,
}

/// The hit of a move that started on frame `start`, by player `p` (0 the lower port): the first
/// frame within [`HIT_WINDOW`] on which the opponent's percent rises (else `start`), with `p`'s
/// facing then. `None` when the replay has no frame at or after `start`.
pub fn hit_at(frames: &[replay::FrameState], start: i32, p: usize) -> Option<(i32, i8)> {
    let i = frames.iter().position(|f| f.frame >= start)?;
    let o = 1 - p;
    let end = (i + HIT_WINDOW).min(frames.len());
    let k = (i.max(1)..end).find(|&k| frames[k].p[o].percent > frames[k - 1].p[o].percent).unwrap_or(i);
    let facing = if frames[k].p[p].facing < 0.0 { -1 } else { 1 };
    Some((frames[k].frame, facing))
}

/// The moments without art, oldest first. A moment whose replay cannot be read (or whose game
/// lacks ports) is left out, with a warning.
pub async fn export(state: &AppState) -> Result<Vec<Pending>, sqlx::Error> {
    type Row = (i64, i64, i64, String, i64, String, Option<i64>, Option<i64>, i64, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT c.id, c.side, c.frame, c.move, g.set_id, g.replay_sha256, g.port_a, g.port_b, g.char_a, g.char_b
         FROM card_moments c JOIN ladder_games g ON g.id = c.game_id WHERE c.svg_ready = 0 ORDER BY c.id",
    )
    .fetch_all(&state.db)
    .await?;
    let mut out = Vec::new();
    for (id, side, start, mv, set_id, sha, port_a, port_b, ca, cb) in rows {
        let (Some(pa), Some(pb)) = (port_a, port_b) else {
            tracing::warn!(moment = id, "moment export: the game has no ports");
            continue;
        };
        let (port, other) = if side == 0 { (pa, pb) } else { (pb, pa) };
        let Some(character) = crate::moves::character_name(if side == 0 { ca } else { cb }) else { continue };
        let replay = format!("{set_id}/{sha}.slp");
        let path = state.cfg.replay_dir.join("ladder").join(&replay);
        let start = i32::try_from(start).unwrap_or(i32::MAX);
        let p = usize::from(port > other);
        let hit = match crate::replay_store::read(&path).await {
            Ok(bytes) => tokio::task::spawn_blocking(move || {
                replay::frames(&bytes).ok().and_then(|frames| hit_at(&frames, start, p))
            })
            .await
            .ok()
            .flatten(),
            Err(_) => None,
        };
        let Some((frame, facing)) = hit else {
            tracing::warn!(moment = id, "moment export: the replay cannot be read");
            continue;
        };
        out.push(Pending { id, replay, port, frame, facing, character: character.to_owned(), mv });
    }
    Ok(out)
}

/// Why an import was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    NoArtPack,
    NoSuchMoment,
    NotASilhouette,
}

/// Puts `svg` into the art pack as `moments/<id>.svg` (replacing one there) and marks moment `id`
/// ready. Refused unless `svg` is a usable silhouette ([`Silhouette::parse`]).
pub async fn import(state: &AppState, id: i64, svg: &str) -> Result<Result<(), ImportError>, sqlx::Error> {
    let Some(art) = state.cfg.art.clone() else { return Ok(Err(ImportError::NoArtPack)) };
    let exists: Option<i64> =
        sqlx::query_scalar("SELECT id FROM card_moments WHERE id = ?").bind(id).fetch_optional(&state.db).await?;
    if exists.is_none() {
        return Ok(Err(ImportError::NoSuchMoment));
    }
    if Silhouette::parse(svg).is_none() {
        return Ok(Err(ImportError::NotASilhouette));
    }
    let dir = art.root().join("moments");
    let text = svg.to_owned();
    let written = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!(".{id}.svg.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, dir.join(format!("{id}.svg")))
    })
    .await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(sqlx::Error::Io(e)),
        Err(e) => return Err(sqlx::Error::Io(std::io::Error::other(e.to_string()))),
    }
    sqlx::query("UPDATE card_moments SET svg_ready = 1 WHERE id = ?").bind(id).execute(&state.db).await?;
    Ok(Ok(()))
}

// ---- the organiser's routes --------------------------------------------------------------------

/// `GET /v1/admin/moments/export` (`autobracket admin moments export <file>`): [`export`] as a
/// JSON array.
pub async fn export_route(State(state): State<AppState>, _to: To) -> Result<Json<Vec<Pending>>, ApiError> {
    Ok(Json(export(&state).await?))
}

/// `POST /v1/admin/moments/{id}/svg` (`autobracket admin moments import <dir>`): the body is the
/// moment's SVG; [`import`]. → 200 `{id, svg_ready: true}`; 400 not a usable silhouette, 404 no
/// such moment, 409 `no_art_pack` without an art pack.
pub async fn import_route(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    to: ToFile,
) -> Result<Json<Value>, ApiError> {
    let svg = std::str::from_utf8(&to.body)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "the SVG is not UTF-8 text"))?;
    match import(&state, id, svg).await? {
        Ok(()) => {}
        Err(ImportError::NoArtPack) => {
            return Err(ApiError::coded(StatusCode::CONFLICT, "no_art_pack", "the server has no art pack"))
        }
        Err(ImportError::NoSuchMoment) => return Err(ApiError::new(StatusCode::NOT_FOUND, "no such moment")),
        Err(ImportError::NotASilhouette) => {
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "not a usable silhouette SVG"))
        }
    }
    let mut conn = state.db.acquire().await?;
    audit::record(&mut conn, &Actor::Key(to.key), "moment.import", Some(&id.to_string()), None).await?;
    Ok(Json(json!({ "id": id, "svg_ready": true })))
}

/// Runs [`select`], then [`crate::clips::sweep`], after a move-stats tick; failures are logged.
pub async fn after_tick(state: &AppState) {
    match select(&state.db, now_unix()).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(moments = n, "moment cards chosen"),
        Err(e) => tracing::warn!(error = %e, "choosing moment cards failed"),
    }
    // the moment cards' clip jobs
    match crate::clips::sweep(state, now_unix()).await {
        Ok(r) if r == crate::clips::SweepReport::default() => {}
        Ok(r) => {
            tracing::info!(queued = r.queued, windowed = r.windowed, no_replay = r.no_replay, "moment clips swept")
        }
        Err(e) => tracing::warn!(error = ?e, "sweeping moment clips failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(frame: i32, hit: u8, kill: u8, value: f32) -> Event {
        (frame, hit, kill, value, None)
    }

    #[test]
    fn the_candidate_is_the_highest_kill_that_beats_its_moves_best() {
        let moves = vec![
            ("bair".to_owned(), vec![ev(10, 1, 1, 105.0), ev(400, 1, 0, 140.0)]),
            ("fsmash".to_owned(), vec![ev(200, 1, 1, 110.0), ev(300, 1, 1, 120.0)]),
            ("ledgedash".to_owned(), vec![ev(500, 1, 1, 999.0)]),
        ];
        // A move's first kill is never a moment: there is no best to beat.
        assert_eq!(candidate(&moves, &BTreeMap::new()), None);
        // Both beat their best: the highest; a non-kill hit never counts.
        let best = BTreeMap::from([("fsmash", 100.0), ("bair", 100.0), ("ledgedash", 0.0)]);
        assert_eq!(candidate(&moves, &best), Some(("fsmash", 300, 120.0)));
        // fsmash's best is 130: bair's 105 beats its own.
        let best = BTreeMap::from([("fsmash", 130.0), ("bair", 100.0)]);
        assert_eq!(candidate(&moves, &best), Some(("bair", 10, 105.0)));
        // Equal to the best is not a new best.
        let best = BTreeMap::from([("fsmash", 130.0), ("bair", 105.0)]);
        assert_eq!(candidate(&moves, &best), None);
        // Under MIN_PERCENT never counts, even as a new best.
        let low = vec![("nair".to_owned(), vec![ev(50, 1, 1, 99.0)])];
        assert_eq!(candidate(&low, &BTreeMap::from([("nair", 40.0)])), None);
        // Ties go to the earlier frame.
        let tie = vec![("nair".to_owned(), vec![ev(50, 1, 1, 120.0)]), ("uair".to_owned(), vec![ev(20, 1, 1, 120.0)])];
        let best = BTreeMap::from([("nair", 100.0), ("uair", 100.0)]);
        assert_eq!(candidate(&tie, &best), Some(("uair", 20, 120.0)));
    }
}
