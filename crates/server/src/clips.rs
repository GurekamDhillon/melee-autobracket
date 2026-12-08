//! Clips of moment cards (spec `2026-12-07-card-inspect-page-design.md`): one `card_clips` job per
//! moment card that someone holds or a pack has given out, rendered by a clip worker from the
//! game's replay.
//!
//! [`queue`] adds (or, when the moment changed, resets) a job; [`packs::grant`](crate::packs::grant)
//! calls it for a pack's moment slot. [`sweep`] runs after each move-stats tick
//! ([`crate::moments::after_tick`]): it queues every granted or held moment, then reads each new
//! job's replay for its frame [`window`]; a job whose replay is missing or unreadable waits as
//! `none`/`no_replay` until the replay is back.

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use crate::db::begin_write;
use crate::moments::hit_at;
use crate::routes::ApiError;
use crate::state::AppState;

/// Frames of lead-in before the moment's move starts (~1 s).
pub const LEAD: i32 = 60;
/// Frames after the kill hit (~1.5 s).
pub const TAIL: i32 = 90;
/// The longest clip, in frames (8 s).
pub const CAP: i32 = 480;
/// A game's first Slippi frame.
pub const FIRST_FRAME: i32 = -123;

/// Why a job is `none` with no replay to render from.
pub const NO_REPLAY: &str = "no_replay";

/// The Slippi frames a clip covers, `(from, to)` inclusive: from [`LEAD`] frames before the move
/// starts (`start`) to [`TAIL`] frames after its hit (`hit`), at most [`CAP`] frames, within the
/// game (`FIRST_FRAME ..= last_frame`).
pub fn window(start: i32, hit: i32, last_frame: i32) -> (i32, i32) {
    let from = start.saturating_sub(LEAD).max(FIRST_FRAME);
    let to = hit.saturating_add(TAIL).min(from.saturating_add(CAP)).min(last_frame);
    (from, to)
}

/// A clip job's state (`card_clips.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipState {
    Queued,
    Rendering,
    Ready,
    /// No clip (`reason` says why).
    None,
}

impl ClipState {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipState::Queued => "queued",
            ClipState::Rendering => "rendering",
            ClipState::Ready => "ready",
            ClipState::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<ClipState> {
        [ClipState::Queued, ClipState::Rendering, ClipState::Ready, ClipState::None]
            .into_iter()
            .find(|k| k.as_str() == s)
    }
}

/// Queues moment `moment`'s clip. Idempotent: a new job is inserted `queued` (→ true); an existing
/// one is left alone (→ false) unless the moment's `(game_id, side, frame)` is no longer the one it
/// was queued for, when it is reset to `queued` with no window, no attempts, no claim and no file
/// (→ true). An unknown moment → false.
pub async fn queue(conn: &mut SqliteConnection, moment: i64, now: i64) -> Result<bool, sqlx::Error> {
    let row: Option<(i64, i64, i64, i64, i64)> =
        sqlx::query_as("SELECT account_id, season_id, game_id, side, frame FROM card_moments WHERE id = ?")
            .bind(moment)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((account, season, game, side, frame)) = row else { return Ok(false) };
    let added = sqlx::query(
        "INSERT INTO card_clips (moment_id, card_account, season_id, game_id, side, event_frame, state,
             created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, 'queued', ?, ?)
         ON CONFLICT (moment_id) DO NOTHING",
    )
    .bind(moment)
    .bind(account)
    .bind(season)
    .bind(game)
    .bind(side)
    .bind(frame)
    .bind(now)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    if added.rows_affected() == 1 {
        return Ok(true);
    }
    let reset = sqlx::query(
        "UPDATE card_clips SET card_account = ?, season_id = ?, game_id = ?, side = ?, event_frame = ?,
             from_frame = NULL, to_frame = NULL, state = 'queued', reason = NULL, attempts = 0, engine = NULL,
             claimed_by = NULL, claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL, updated_at = ?
         WHERE moment_id = ? AND (game_id <> ? OR side <> ? OR event_frame <> ?)",
    )
    .bind(account)
    .bind(season)
    .bind(game)
    .bind(side)
    .bind(frame)
    .bind(now)
    .bind(moment)
    .bind(game)
    .bind(side)
    .bind(frame)
    .execute(&mut *conn)
    .await?;
    Ok(reset.rows_affected() == 1)
}

/// What one [`sweep`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SweepReport {
    /// Jobs queued (new, or reset for a changed moment).
    pub queued: usize,
    /// Jobs given their window (including ones whose replay came back).
    pub windowed: usize,
    /// Queued jobs set `none`/`no_replay` this sweep.
    pub no_replay: usize,
}

// A job [`sweep`] read is still the same one, still waiting for its window.
macro_rules! still {
    () => {
        "moment_id = ? AND game_id = ? AND side = ? AND event_frame = ?
         AND ((state = 'queued' AND from_frame IS NULL) OR (state = 'none' AND reason = 'no_replay'))"
    };
}

/// Queues the clip of every moment a pack has given out (`granted`) or someone holds
/// (`card_collection`), then reads the replay (`<replay_dir>/ladder/<set>/<sha>.slp`) of each
/// `queued` job with no window, and of each `none`/`no_replay` job, for its [`window`]. A missing
/// or unreadable replay, a game without ports, or a replay without the moment's frame →
/// `none`/`no_replay`; a `none`/`no_replay` job whose replay reads again → `queued` with its window.
pub async fn sweep(state: &AppState, now: i64) -> Result<SweepReport, ApiError> {
    let mut report = SweepReport::default();
    let mut tx = begin_write(&state.db).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT c.id FROM card_moments c WHERE c.granted = 1 OR EXISTS (
           SELECT 1 FROM card_collection h WHERE h.card_kind = 'moment' AND h.card_ref = CAST(c.id AS TEXT))
         ORDER BY c.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    for id in ids {
        if queue(&mut tx, id, now).await? {
            report.queued += 1;
        }
    }
    tx.commit().await?;

    // The replays are read outside any transaction; each update checks the job is still the one read.
    type Row = (i64, i64, i64, i64, String, i64, String, Option<i64>, Option<i64>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT j.moment_id, j.game_id, j.side, j.event_frame, j.state, g.set_id, g.replay_sha256, g.port_a,
             g.port_b, g.last_frame
         FROM card_clips j JOIN ladder_games g ON g.id = j.game_id
         WHERE (j.state = 'queued' AND j.from_frame IS NULL) OR (j.state = 'none' AND j.reason = 'no_replay')
         ORDER BY j.moment_id",
    )
    .fetch_all(&state.db)
    .await?;
    for (id, game, side, start, was, set_id, sha, port_a, port_b, last_frame) in rows {
        let path = state.cfg.replay_dir.join("ladder").join(set_id.to_string()).join(format!("{sha}.slp"));
        let start = i32::try_from(start).unwrap_or(i32::MAX);
        let last_frame = i32::try_from(last_frame).unwrap_or(i32::MAX);
        let hit = match (port_a, port_b) {
            (Some(pa), Some(pb)) => {
                let p = usize::from(if side == 0 { pa > pb } else { pb > pa });
                read_hit(&path, start, p).await
            }
            _ => None,
        };
        match hit {
            Some(hit) => {
                let (from, to) = window(start, hit, last_frame);
                let done = sqlx::query(concat!(
                    "UPDATE card_clips SET state = 'queued', reason = NULL, from_frame = ?, to_frame = ?,
                         updated_at = ? WHERE ",
                    still!()
                ))
                .bind(from)
                .bind(to)
                .bind(now)
                .bind(id)
                .bind(game)
                .bind(side)
                .bind(start)
                .execute(&state.db)
                .await?;
                report.windowed += done.rows_affected() as usize;
            }
            None if was == "queued" => {
                let done = sqlx::query(concat!(
                    "UPDATE card_clips SET state = 'none', reason = 'no_replay', updated_at = ? WHERE ",
                    still!()
                ))
                .bind(now)
                .bind(id)
                .bind(game)
                .bind(side)
                .bind(start)
                .execute(&state.db)
                .await?;
                report.no_replay += done.rows_affected() as usize;
            }
            None => {}
        }
    }
    Ok(report)
}

/// The Slippi frame of the hit of the move player `p` (0 the lower port) started on `start`, from
/// the replay at `path` ([`hit_at`]); `None` when it cannot be read or lacks that frame.
async fn read_hit(path: &std::path::Path, start: i32, p: usize) -> Option<i32> {
    let bytes = tokio::fs::read(path).await.ok()?;
    tokio::task::spawn_blocking(move || replay::frames(&bytes).ok().and_then(|f| hit_at(&f, start, p)))
        .await
        .ok()
        .flatten()
        .map(|(hit, _facing)| hit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_leads_one_second_and_trails_one_and_a_half() {
        assert_eq!(window(1000, 1004, 5000), (940, 1094));
        assert_eq!(window(-100, -96, 5000), (-123, -6)); // clamped to the first frame
        assert_eq!(window(1000, 1600, 5000), (940, 1420)); // capped at 480 frames
        assert_eq!(window(1000, 1004, 1050), (940, 1050)); // clamped to the game's end
    }

    #[test]
    fn clip_states_round_trip() {
        for s in [ClipState::Queued, ClipState::Rendering, ClipState::Ready, ClipState::None] {
            assert_eq!(ClipState::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(ClipState::parse("done"), None);
    }
}
