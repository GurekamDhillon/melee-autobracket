//! The rated quick-queue ladder (docs/ladder.md).
//!
//! Players sign in with Discord (the identity layer), link a Slippi connect code, and queue.
//! Pairs play on plain Slippi by Slippi Direct and broadcast to the ladder's Slippi account;
//! a Slippi Launcher on the server's machine, signed in as that account, watches the
//! broadcasts and writes .slp files, which [`ladder_viewer`] hands to [`ingest`]. Each game is
//! matched across both players' streams, checked against the ruleset and counted; a finished set
//! updates Glicko-2 ratings and queues a Discord post.
//!
//! Every client goes through the same flow: Slippi's behaviour is the spec, and nothing here
//! depends on the client that played.

pub mod config;
pub mod ingest;
pub mod members;
pub mod posts;
pub mod queue;
pub mod rating;
pub mod routes;

use std::sync::{Arc, Mutex};

use ladder_viewer::Broadcast;
use sqlx::SqliteConnection;

pub use config::{LadderConfig, OneSided};
pub use ingest::{ingest, IngestOutcome};
pub use queue::tick;

use crate::state::AppState;

/// In-memory ladder state.
#[derive(Default)]
pub struct Runtime {
    /// The broadcasts the Launcher last listed (who is broadcasting right now).
    pub broadcasts: Mutex<Vec<Broadcast>>,
    /// Linked connect codes, refreshed every tick (for the viewer's watch policy).
    pub linked: Mutex<std::collections::HashSet<String>>,
}

impl Runtime {
    pub fn set_broadcasts(&self, list: Vec<Broadcast>) {
        *self.broadcasts.lock().unwrap_or_else(|e| e.into_inner()) = list;
    }

    /// Whether `code` (normalised) is broadcasting now, by broadcast name.
    pub fn is_broadcasting(&self, code: &str) -> bool {
        self.broadcasts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|b| broadcast_code(b).as_deref() == Some(code))
    }
}

/// The connect code a broadcast names: its name, else its broadcaster's name.
pub fn broadcast_code(b: &Broadcast) -> Option<String> {
    replay::normalize_code(&b.name).or_else(|| replay::normalize_code(&b.broadcaster.name))
}

/// The open season, created as "Season 1" when there is none.
pub async fn current_season(conn: &mut SqliteConnection, now: i64) -> Result<i64, sqlx::Error> {
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_seasons WHERE ended_at IS NULL ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = open {
        return Ok(id);
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons")
        .fetch_one(&mut *conn)
        .await?;
    sqlx::query_scalar(
        "INSERT INTO ladder_seasons (name, started_at) VALUES (?, ?) RETURNING id",
    )
    .bind(format!("Season {}", n + 1))
    .bind(now)
    .fetch_one(&mut *conn)
    .await
}

/// Ends the open season and opens `name`. Ratings start fresh in the new season.
pub async fn start_season(state: &AppState, name: &str, now: i64) -> Result<i64, sqlx::Error> {
    let mut tx = crate::db::begin_write(&state.db).await?;
    sqlx::query("UPDATE ladder_seasons SET ended_at = ? WHERE ended_at IS NULL")
        .bind(now)
        .execute(&mut *tx)
        .await?;
    let id = sqlx::query_scalar(
        "INSERT INTO ladder_seasons (name, started_at) VALUES (?, ?) RETURNING id",
    )
    .bind(name)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The name a page shows for an account: its player tag, else its Discord name, else
/// `player <id>`.
pub async fn display_name(conn: &mut SqliteConnection, account: i64) -> Result<String, sqlx::Error> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT COALESCE(
            (SELECT tag FROM players WHERE account_id = a.id),
            (SELECT COALESCE(global_name, username) FROM discord_profiles WHERE discord_id = a.discord_id))
         FROM accounts a WHERE a.id = ?",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    Ok(name.unwrap_or_else(|| format!("player {account}")))
}

/// Spawns the ladder's background tasks when `[ladder]` is configured: the Launcher viewer
/// (with `[ladder.viewer]`), its ingest loop, the once-a-second tick (matchmaking and set
/// timers), the Discord member sync (with `[ladder.discord]`) and the result poster.
pub fn start(state: &AppState) {
    let Some(cfg) = state.cfg.ladder.clone() else {
        return;
    };
    if let Some(v) = cfg.viewer.clone() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let mut vcfg = ladder_viewer::ViewerConfig::new(v.url.clone(), v.spectate_dir.clone());
        vcfg.max_watching = v.max_watching;
        // Games that ended in the last hour while this service was down.
        vcfg.scan_since =
            Some(std::time::SystemTime::now() - std::time::Duration::from_secs(3600));
        let policy: Arc<dyn ladder_viewer::WatchPolicy> = if v.linked_only {
            Arc::new(LinkedOnly { state: state.clone() })
        } else {
            Arc::new(ladder_viewer::WatchAll)
        };
        let viewer = tokio::spawn(async move {
            let _keep = stop_tx;
            if let Err(e) = ladder_viewer::run(vcfg, policy, tx, stop_rx).await {
                tracing::error!(error = %e, "ladder viewer stopped");
            }
        });
        state.tasks.add(viewer.abort_handle());
        let st = state.clone();
        let consumer = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                handle_viewer_event(&st, ev).await;
            }
        });
        state.tasks.add(consumer.abort_handle());
    }
    let st = state.clone();
    let ticker = tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(1));
        loop {
            every.tick().await;
            if let Err(e) = tick(&st, crate::db::now_unix()).await {
                tracing::warn!(error = %e, "ladder tick failed");
            }
        }
    });
    state.tasks.add(ticker.abort_handle());
    if cfg.discord.is_some() {
        let st = state.clone();
        let sync = tokio::spawn(async move { members::run(st).await });
        state.tasks.add(sync.abort_handle());
    }
    let st = state.clone();
    let poster = tokio::spawn(async move { posts::run(st).await });
    state.tasks.add(poster.abort_handle());
}

/// Applies one viewer event.
pub async fn handle_viewer_event(state: &AppState, ev: ladder_viewer::ViewerEvent) {
    use ladder_viewer::ViewerEvent;
    match ev {
        ViewerEvent::Broadcasts(list) => state.ladder.set_broadcasts(list),
        ViewerEvent::Game { broadcast, bytes, .. } => {
            match ingest(state, broadcast.as_ref(), &bytes, crate::db::now_unix()).await {
                Ok(outcome) => tracing::info!(?outcome, "ladder game"),
                Err(e) => tracing::warn!(error = %e, "ladder ingest failed"),
            }
        }
        ViewerEvent::Warning(w) => tracing::warn!(warning = %w, "ladder viewer"),
        ViewerEvent::Disconnected { reason } => {
            tracing::warn!(%reason, "Slippi Launcher remote control disconnected")
        }
        _ => {}
    }
}

/// Watch only broadcasts named by a linked connect code.
struct LinkedOnly {
    state: AppState,
}

impl ladder_viewer::WatchPolicy for LinkedOnly {
    fn should_watch(&self, b: &Broadcast) -> bool {
        broadcast_code(b).is_some_and(|code| {
            self.state
                .ladder
                .linked
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&code)
        })
    }
}
