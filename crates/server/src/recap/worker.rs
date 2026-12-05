//! The win% worker: for each counted ladder game with a stored replay it computes the
//! win-probability series, the decisive moment and the win% swings, stores them in
//! `game_winprob`, and rebuilds the set's recaps so the cards pick them up. Past games with
//! a replay on disk are processed by the same loop, which is the backfill.

use std::sync::Arc;
use std::time::Duration;

use sqlx::SqliteConnection;
use tracing::{info, warn};
use winprob::WinProb;

use crate::db::now_unix;
use crate::logging::detail;
use crate::state::AppState;

/// Games taken per [`step`].
const BATCH: i64 = 20;
/// Pause when nothing was waiting.
const IDLE_SLEEP: Duration = Duration::from_secs(10);
/// Pause after a database error.
const ERROR_SLEEP: Duration = Duration::from_secs(30);
/// Swings smaller than this much win% are not stored.
const SWING_MIN_DELTA: f32 = 0.08;

/// Runs until the task is aborted. Without a model nothing is processed: the loop logs once
/// and ends, and recaps are built without win%.
pub async fn run(state: AppState, model: Option<Arc<WinProb>>) {
    let Some(model) = model else {
        warn!("win% worker off: [recaps] model_path is not set or its weights did not load");
        return;
    };
    info!(model = %model.model_id(), "win% worker started");
    loop {
        match step(&state, &model, now_unix()).await {
            Ok(0) => tokio::time::sleep(IDLE_SLEEP).await,
            Ok(_) => {}
            Err(e) => {
                warn!(error = %detail(&e), "win% worker: retrying after an error");
                tokio::time::sleep(ERROR_SLEEP).await;
            }
        }
    }
}

/// What one game's CPU part produced.
enum Outcome {
    Done { series: String, moment: Option<String>, swings: String },
    Unusable(String),
}

/// Processes up to [`BATCH`] waiting counted games, oldest first, and returns how many it
/// settled (done or unusable). Each set that gained a result gets its recaps rebuilt.
/// `model` is an `Arc` so the CPU work can move to a blocking thread.
pub async fn step(state: &AppState, model: &Arc<WinProb>, now: i64) -> Result<usize, String> {
    let db_err = |e: sqlx::Error| e.to_string();
    let waiting: Vec<(i64, i64, String, Option<i64>, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT g.id, g.set_id, g.replay_sha256, g.winner_side, g.port_a, g.port_b
         FROM ladder_games g LEFT JOIN game_winprob w ON w.game_id = g.id
         WHERE g.state = 'counted' AND w.game_id IS NULL
         ORDER BY g.id LIMIT ?",
    )
    .bind(BATCH)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;

    let every = state.cfg.recaps.every_frames.max(1);
    let model_id = model.model_id();
    let mut rebuild: Vec<i64> = Vec::new();
    for (game_id, set_id, sha, winner_side, port_a, port_b) in &waiting {
        let path = state
            .cfg
            .replay_dir
            .join("ladder")
            .join(set_id.to_string())
            .join(format!("{sha}.slp"));
        let outcome = match tokio::fs::read(&path).await {
            Err(e) => Outcome::Unusable(format!("replay file unreadable: {e}")),
            Ok(bytes) => {
                // The winner's port, when the game has both ports and a winner.
                let winner_port = match (winner_side, port_a, port_b) {
                    (Some(0), Some(a), _) => u8::try_from(*a).ok(),
                    (Some(1), _, Some(b)) => u8::try_from(*b).ok(),
                    _ => None,
                };
                let model = model.clone();
                tokio::task::spawn_blocking(move || analyse(&model, &bytes, every, winner_port))
                    .await
                    .unwrap_or_else(|e| Outcome::Unusable(format!("analysis panicked: {e}")))
            }
        };
        let mut conn = state.db.acquire().await.map_err(db_err)?;
        let done = matches!(outcome, Outcome::Done { .. });
        store(&mut conn, *game_id, &model_id, outcome, now).await.map_err(db_err)?;
        if done && !rebuild.contains(set_id) {
            rebuild.push(*set_id);
        }
    }
    for set_id in rebuild {
        let mut conn = state.db.acquire().await.map_err(db_err)?;
        if let Err(e) = super::build_set_recaps(&mut conn, set_id, now).await {
            warn!(set = set_id, error = %detail(&e), "win% worker: rebuilding recaps failed");
        }
    }
    Ok(waiting.len())
}

/// The CPU part: parse, series, moment, swings. A game with no usable winner port gets a
/// series and swings but no moment.
fn analyse(model: &WinProb, bytes: &[u8], every: usize, winner_port: Option<u8>) -> Outcome {
    let frames = match replay::frames(bytes) {
        Ok(f) => f,
        Err(e) => return Outcome::Unusable(format!("replay frames: {e}")),
    };
    let Some(series) = model.series(&frames, every) else {
        return Outcome::Unusable("no series (game too short or probability not finite)".into());
    };
    let moment = winner_port.and_then(|p| winprob::decisive_moment(&series, &frames, p));
    let swings = winprob::swings(&series, &frames, SWING_MIN_DELTA);
    Outcome::Done {
        series: json(&series),
        moment: moment.as_ref().map(json),
        swings: json(&swings),
    }
}

async fn store(
    conn: &mut SqliteConnection,
    game_id: i64,
    model_id: &str,
    outcome: Outcome,
    now: i64,
) -> Result<(), sqlx::Error> {
    let (state, reason, model, series, moment, swings) = match outcome {
        Outcome::Done { series, moment, swings } => {
            ("done", None, Some(model_id), Some(series), moment, Some(swings))
        }
        Outcome::Unusable(reason) => ("unusable", Some(reason), None, None, None, None),
    };
    sqlx::query(
        "INSERT INTO game_winprob (game_id, state, reason, model_id, series_json, moment_json,
                                   swings_json, at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (game_id) DO NOTHING",
    )
    .bind(game_id)
    .bind(state)
    .bind(reason)
    .bind(model)
    .bind(series)
    .bind(moment)
    .bind(swings)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// `serde_json::to_string` for values that serialise by construction.
fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("win% results serialise")
}
