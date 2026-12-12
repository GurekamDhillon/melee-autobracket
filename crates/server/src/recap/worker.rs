//! The win% worker: for each counted ladder game with a stored replay it computes the
//! win-probability series, the decisive moment and the win% swings, stores them in
//! `game_winprob`, and rebuilds the set's recaps so the cards pick them up. Past games with
//! a replay on disk are processed by the same loop, which is the backfill. A second pass,
//! [`models_step`], stores the site models' danger and openings per game in `game_models`.

use std::sync::Arc;
use std::time::Duration;

use sqlx::SqliteConnection;
use tracing::{info, warn};
use stats_engine::Models;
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
pub(crate) const SWING_MIN_DELTA: f32 = 0.08;

/// Runs until the task is aborted. Without a model nothing is processed: the loop logs once
/// and ends, and recaps are built without win%.
pub async fn run(state: AppState, model: Option<Arc<WinProb>>) {
    let models = state.models.analysis().clone();
    // Stored model results outlive an approval: with any left, the pass runs even when no
    // model is approved now, to clear them.
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM game_models")
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
    let models_on = state.models.analysis_on() || stored > 0;
    if model.is_none() && !models_on {
        info!("recap worker off: no win% model, no approved site models");
        return;
    }
    // Before any inference: cards stored under models that are no longer the approved ones
    // drop their numbers now, not when the pass reaches their games.
    match refresh_all(&state, now_unix()).await {
        Ok(n) => info!(rewritten = n, "recaps refreshed for the approved models"),
        Err(e) => warn!(error = %detail(&e), "recap worker: refreshing recaps failed"),
    }
    info!(win = model.as_ref().map(|m| m.model_id().to_string()), models = models_on, "recap worker started");
    loop {
        let now = now_unix();
        let settled = async {
            let mut n = 0;
            if let Some(model) = &model {
                n += step(&state, model, now).await?;
            }
            if models_on {
                n += models_step(&state, &models, now).await?;
            }
            // Highlights read the swings just stored; a failure is logged and the loop goes on.
            match crate::highlights::pick::pick_sets(&state, now).await {
                Ok(0) => {}
                Ok(picked) => info!(picked, "highlights picked"),
                Err(e) => warn!(error = %e, "highlights: picking failed"),
            }
            if let Err(e) = crate::highlights::purge_hidden(&state, now).await {
                warn!(error = ?e, "highlights: purge failed");
            }
            Ok::<usize, String>(n)
        }
        .await;
        match settled {
            Ok(0) => tokio::time::sleep(IDLE_SLEEP).await,
            Ok(_) => {}
            Err(e) => {
                warn!(error = %detail(&e), "win% worker: retrying after an error");
                tokio::time::sleep(ERROR_SLEEP).await;
            }
        }
    }
}

/// Sets refreshed per batch, each in its own short statements, so no long lock is held.
const REFRESH_BATCH: i64 = 50;

/// Rebuilds every set recap under the current approved models, in batches, writing only the
/// recaps whose cards changed (rows made by other models drop out of the cards). No inference.
/// Returns how many recaps it rewrote.
pub async fn refresh_all(state: &AppState, now: i64) -> Result<usize, String> {
    let db_err = |e: sqlx::Error| e.to_string();
    let current = state.models.analysis().ids();
    let (mut after, mut written) = (0_i64, 0);
    loop {
        let sets: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT subject_id FROM recaps WHERE scope = 'set' AND subject_id > ?
             ORDER BY subject_id LIMIT ?",
        )
        .bind(after)
        .bind(REFRESH_BATCH)
        .fetch_all(&state.db)
        .await
        .map_err(db_err)?;
        let Some(&last) = sets.last() else { return Ok(written) };
        for set_id in sets {
            let mut conn = state.db.acquire().await.map_err(db_err)?;
            written += super::refresh_set_recaps(&mut conn, set_id, now, &current).await.map_err(db_err)?;
        }
        after = last;
        tokio::task::yield_now().await;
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
    let current = state.models.analysis().ids();
    for set_id in rebuild {
        let mut conn = state.db.acquire().await.map_err(db_err)?;
        if let Err(e) = super::build_set_recaps_with(&mut conn, set_id, now, &current).await {
            warn!(set = set_id, error = %detail(&e), "win% worker: rebuilding recaps failed");
        }
    }
    Ok(waiting.len())
}

/// What one game's site-model pass produced.
enum ModelsOutcome {
    Done { danger: Option<String>, openings: String },
    Unusable(String),
}

/// The second pass: for each waiting counted game with a replay, runs the loaded site models
/// (`models`: the approved ones) and stores danger and openings in `game_models`. Returns how
/// many games it settled; each set that gained a result gets its recaps rebuilt. Without a
/// danger or punish model nothing is processed.
pub async fn models_step(state: &AppState, models: &Arc<Models>, now: i64) -> Result<usize, String> {
    let db_err = |e: sqlx::Error| e.to_string();
    let current = models.ids();
    let ids = json(&current);
    let none = models.danger.is_none() && models.punish.is_none();
    // Waiting: no row yet, or a row made by other models than the current ones (a model was
    // revoked, swapped or approved later). Without models only rows that hold results are
    // reset, and nothing is computed for the rest.
    let waiting: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT g.id, g.set_id, g.replay_sha256
         FROM ladder_games g LEFT JOIN game_models m ON m.game_id = g.id
         WHERE g.state = 'counted' AND (m.game_id IS NULL AND ? = 0 OR m.ids_json IS NOT ?)
           AND (m.game_id IS NOT NULL OR ? = 0)
         ORDER BY g.id LIMIT ?",
    )
    .bind(i64::from(none))
    .bind(&ids)
    .bind(i64::from(none))
    .bind(BATCH)
    .fetch_all(&state.db)
    .await
    .map_err(db_err)?;
    let mut rebuild: Vec<i64> = Vec::new();
    for (game_id, set_id, sha) in &waiting {
        let path = state
            .cfg
            .replay_dir
            .join("ladder")
            .join(set_id.to_string())
            .join(format!("{sha}.slp"));
        let outcome = if none {
            ModelsOutcome::Unusable("no approved models".into())
        } else {
            match tokio::fs::read(&path).await {
            Err(e) => ModelsOutcome::Unusable(format!("replay file unreadable: {e}")),
            Ok(bytes) => {
                let models = models.clone();
                tokio::task::spawn_blocking(move || analyse_models(&models, &bytes))
                    .await
                    .unwrap_or_else(|e| ModelsOutcome::Unusable(format!("analysis panicked: {e}")))
            }
            }
        };
        let mut conn = state.db.acquire().await.map_err(db_err)?;
        store_models(&mut conn, *game_id, &ids, outcome, now).await.map_err(db_err)?;
        if !rebuild.contains(set_id) {
            rebuild.push(*set_id);
        }
    }
    for set_id in rebuild {
        let mut conn = state.db.acquire().await.map_err(db_err)?;
        if let Err(e) = super::build_set_recaps_with(&mut conn, set_id, now, &current).await {
            warn!(set = set_id, error = %detail(&e), "models pass: rebuilding recaps failed");
        }
    }
    Ok(waiting.len())
}

fn analyse_models(models: &Models, bytes: &[u8]) -> ModelsOutcome {
    let g = match stats_engine::analyse(models, bytes) {
        Ok(g) => g,
        Err(e) => return ModelsOutcome::Unusable(format!("analyse: {e}")),
    };
    let danger = match (&g.danger, &g.danger_time, &g.danger_peak) {
        (Some(d), Some(t), Some(p)) => Some(json(&super::StoredDanger {
            lower_port: g.lower_port,
            series: d.clone(),
            time: *t,
            peak: *p,
        })),
        _ => None,
    };
    let openings: Vec<super::StoredOpening> = g
        .openings
        .iter()
        .map(|o| super::StoredOpening {
            attacker: u8::try_from(o.conv.attacker).unwrap_or(0),
            start_frame: o.conv.start_frame,
            damage: o.conv.damage(),
            expected: o.expected,
            p_kill: o.p_kill,
            kill: o.conv.did_kill,
        })
        .collect();
    let openings = super::StoredOpenings { lower_port: g.lower_port, openings };
    ModelsOutcome::Done { danger, openings: json(&openings) }
}

async fn store_models(
    conn: &mut SqliteConnection,
    game_id: i64,
    ids: &str,
    outcome: ModelsOutcome,
    now: i64,
) -> Result<(), sqlx::Error> {
    // The ids of the models in use are kept either way, so a settled game is not redone.
    let (state, reason, danger, openings) = match outcome {
        ModelsOutcome::Done { danger, openings } => ("done", None, danger, Some(openings)),
        ModelsOutcome::Unusable(reason) => ("unusable", Some(reason), None, None),
    };
    sqlx::query(
        "INSERT INTO game_models (game_id, state, reason, ids_json, danger_json, openings_json, at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (game_id) DO UPDATE SET
             state = excluded.state, reason = excluded.reason, ids_json = excluded.ids_json,
             danger_json = excluded.danger_json, openings_json = excluded.openings_json,
             at = excluded.at",
    )
    .bind(game_id)
    .bind(state)
    .bind(reason)
    .bind(ids)
    .bind(danger)
    .bind(openings)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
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
