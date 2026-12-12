//! The rated quick-queue ladder (docs/ladder.md).
//!
//! Players sign in with Discord (the identity layer), link a Slippi connect code, and queue.
//! Pairs play on plain Slippi by Slippi Direct and broadcast to the ladder's Slippi account;
//! our game's headless viewer (`melee slippi-viewer`) on the server's machine receives the
//! broadcasts and writes .slp files, which [`notify`] hands to [`relay`] and [`ingest`] (or, with
//! `source = "launcher"`, a Slippi Launcher's Spectate Remote Control through [`ladder_viewer`]).
//! Each game is
//! matched across both players' streams, checked against the ruleset and counted; a finished set
//! updates Glicko-2 ratings and queues a Discord post.
//!
//! Every client goes through the same flow: Slippi's behaviour is the spec, and nothing here
//! depends on the client that played.

/// The SQL for an account's display name (see [`display_name`]): `a` is its `accounts` row.
/// NULL when it has neither a player tag nor a Discord name. Defined before the modules that
/// use it.
macro_rules! name_sql {
    () => {
        "COALESCE((SELECT tag FROM players WHERE account_id = a.id), \
         (SELECT COALESCE(global_name, username) FROM discord_profiles WHERE discord_id = a.discord_id))"
    };
}

pub mod board;
pub mod bracket;
pub mod config;
pub mod finish;
pub mod ingest;
pub mod live_push;
pub mod members;
pub mod notify;
pub mod posts;
pub mod procedure;
pub mod queue;
pub mod rating;
pub mod relay;
pub mod routes;
pub mod upload;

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
    /// Linked connect codes, refreshed every tick.
    pub linked: Mutex<std::collections::HashSet<String>>,
    /// Active sets `(id, code_a, code_b)`, refreshed every tick (for the watch policy).
    pub sets: Mutex<Vec<(i64, String, String)>>,
    /// Per set, whose stream to watch next when both players broadcast (false: a, true: b).
    pub next_b: Mutex<std::collections::HashMap<i64, bool>>,
    /// The sets whose game is being fed into the live relay ([`relay`]).
    pub relay: relay::Followers,
    /// Where the viewer notify listener is bound ([`notify`]; `source = "slippi-viewer"`).
    pub notify_addr: std::sync::OnceLock<std::net::SocketAddr>,
    /// Per bracket set, a watch of its procedure's revision ([`procedure::Hub`]).
    pub procs: procedure::Hub,
    /// Wakes the queue tick early: the broadcast list changed, so a queued stock-Slippi player
    /// may have become pairable (or gone back to waiting) without waiting for the next second.
    pub wake: tokio::sync::Notify,
}

impl Runtime {
    /// Replaces who is broadcasting now (a start or stop notice, or the Launcher's list) and,
    /// when it changed, wakes the queue tick.
    pub fn set_broadcasts(&self, list: Vec<Broadcast>) {
        let changed = {
            let mut now = self.broadcasts.lock().unwrap_or_else(|e| e.into_inner());
            let changed = *now != list;
            *now = list;
            changed
        };
        if changed {
            self.wake.notify_one();
        }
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
/// `player <id>`. An anonymised player (a removed user) is always `player <id>`, as on recaps
/// and overlays.
pub async fn display_name(conn: &mut SqliteConnection, account: i64) -> Result<String, sqlx::Error> {
    if crate::anonymise::is_anonymised(conn, account).await? {
        return Ok(format!("player {account}"));
    }
    let name: Option<String> =
        sqlx::query_scalar(concat!("SELECT ", name_sql!(), " FROM accounts a WHERE a.id = ?"))
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    Ok(name.unwrap_or_else(|| format!("player {account}")))
}

/// Spawns the ladder's background tasks when `[ladder]` is configured: the game source (with
/// `[ladder.viewer]`: the slippi-viewer notify listener, or the Launcher client and its ingest
/// loop), the once-a-second tick (matchmaking and set
/// timers), the Discord member sync (with `[ladder.discord]`) and the result poster.
pub fn start(state: &AppState) {
    let Some(cfg) = state.cfg.ladder.clone() else {
        return;
    };
    if let Some(v) = cfg.viewer.clone().filter(|v| v.source == config::ViewerSource::SlippiViewer) {
        notify::start(state, &v);
    }
    if let Some(v) = cfg.viewer.clone().filter(|v| v.source == config::ViewerSource::Launcher) {
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let mut vcfg = ladder_viewer::ViewerConfig::new(v.url.clone(), v.spectate_dir.clone());
        vcfg.max_watching = v.max_watching;
        vcfg.list_interval = std::time::Duration::from_millis(v.list_interval_ms.max(50));
        // Games that ended in the last hour while this service was down.
        vcfg.scan_since =
            Some(std::time::SystemTime::now() - std::time::Duration::from_secs(3600));
        let policy: Arc<dyn ladder_viewer::WatchPolicy> = if v.one_per_set {
            Arc::new(OnePerSet { state: state.clone() })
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
            // Once a second, or at once when the broadcast list changes (no broadcast, no pairing).
            tokio::select! {
                _ = every.tick() => {}
                _ = st.ladder.wake.notified() => {}
            }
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
    let st = state.clone();
    let sweep = tokio::spawn(async move {
        if let Err(e) = ingest::sweep_orphans(&st, std::time::Duration::from_secs(3600)).await {
            tracing::warn!(error = %e, "sweeping orphaned ladder copies failed");
        }
    });
    state.tasks.add(sweep.abort_handle());
}

/// Applies one viewer event.
pub async fn handle_viewer_event(state: &AppState, ev: ladder_viewer::ViewerEvent) {
    use ladder_viewer::ViewerEvent;
    match ev {
        ViewerEvent::Broadcasts(list) => state.ladder.set_broadcasts(list),
        ViewerEvent::GameStarted { broadcast, path } => relay::start(state, &broadcast, path),
        ViewerEvent::Game { broadcast, bytes, .. } => {
            match ingest(state, broadcast.as_ref(), &bytes, crate::db::now_unix()).await {
                Ok(outcome) => tracing::info!(?outcome, "ladder game"),
                Err(e) => tracing::warn!(error = %e, "ladder ingest failed"),
            }
        }
        ViewerEvent::Lost { broadcast, reason, .. } => {
            if let Err(e) = ingest::lost(state, broadcast.as_ref(), &reason, crate::db::now_unix()).await {
                tracing::warn!(error = %e, "recording a lost ladder game failed");
            }
        }
        ViewerEvent::Warning(w) => tracing::warn!(warning = %w, "ladder viewer"),
        ViewerEvent::Disconnected { reason } => {
            tracing::warn!(%reason, "Slippi Launcher remote control disconnected")
        }
        _ => {}
    }
}

/// Watch one broadcast per active set. A broadcast of a player in no active set is not
/// watched. With both players broadcasting, the side in `next_b` is watched (alternating after
/// every game when `alternate` is on); with one, that one.
struct OnePerSet {
    state: AppState,
}

impl ladder_viewer::WatchPolicy for OnePerSet {
    fn should_watch(&self, b: &Broadcast, all: &[Broadcast]) -> bool {
        let Some(code) = broadcast_code(b) else {
            return false;
        };
        let rt = &self.state.ladder;
        let sets = rt.sets.lock().unwrap_or_else(|e| e.into_inner());
        let Some((id, code_a, code_b)) = sets.iter().find(|(_, a, b)| *a == code || *b == code) else {
            return false;
        };
        let other = if *code_a == code { code_b } else { code_a };
        // The other player's broadcasts (live, not this one).
        let other_live = all
            .iter()
            .any(|x| x.id != b.id && broadcast_code(x).as_deref() == Some(other.as_str()));
        // Two broadcasts under one code: watch only the first listed.
        let first_of_code = all
            .iter()
            .find(|x| broadcast_code(x).as_deref() == Some(code.as_str()))
            .is_some_and(|x| x.id == b.id);
        if !first_of_code {
            return false;
        }
        if !other_live {
            return true;
        }
        let next_b = rt
            .next_b
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied()
            .unwrap_or(false);
        let wanted = if next_b { code_b } else { code_a };
        *wanted == code
    }
}

/// Which games [`mains`] counts.
pub enum MainsOf<'a> {
    /// The season's counted games.
    Season(i64),
    /// Every stored game of these sets (a set in progress included), per set.
    Sets(&'a [i64]),
}

/// `(external character id, costume)` a player is shown with: the character they played most
/// (ties: the lower id), in the costume they played it in most (ties: the lower; 0 when the
/// costume is unknown). Keyed by `(set id, account)` for [`MainsOf::Sets`], `(0, account)` for
/// [`MainsOf::Season`]. One query.
pub async fn mains(
    conn: &mut SqliteConnection,
    of: MainsOf<'_>,
) -> Result<std::collections::HashMap<(i64, i64), (i64, i64)>, sqlx::Error> {
    let (key, filter, binds): (&str, String, Vec<i64>) = match of {
        MainsOf::Season(season) => ("0", "g.state = 'counted' AND s.season_id = ?".into(), vec![season]),
        MainsOf::Sets(sets) if sets.is_empty() => return Ok(Default::default()),
        MainsOf::Sets(sets) => {
            let marks = vec!["?"; sets.len()].join(", ");
            ("s.id", format!("s.id IN ({marks})"), sets.to_vec())
        }
    };
    let sql = format!(
        "SELECT k, p, ch, co, COUNT(*) FROM (
             SELECT {key} AS k, s.a AS p, g.char_a AS ch, COALESCE(g.costume_a, 0) AS co
             FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE {filter}
             UNION ALL
             SELECT {key}, s.b, g.char_b, COALESCE(g.costume_b, 0)
             FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE {filter})
         GROUP BY k, p, ch, co"
    );
    let mut q = sqlx::query_as::<_, (i64, i64, i64, i64, i64)>(sqlx::AssertSqlSafe(sql));
    for b in binds.iter().chain(binds.iter()) {
        q = q.bind(*b);
    }
    let rows = q.fetch_all(&mut *conn).await?;
    // Per (key, player): games per character, then per costume of that character.
    let mut per_char: std::collections::HashMap<(i64, i64), std::collections::BTreeMap<i64, i64>> =
        Default::default();
    for (k, p, ch, _, n) in &rows {
        *per_char.entry((*k, *p)).or_default().entry(*ch).or_default() += n;
    }
    let mut out = std::collections::HashMap::new();
    for (who, chars) in per_char {
        // max_by_key keeps the last maximum; iterate high to low ids so the lowest id wins ties.
        let Some((&ch, _)) = chars.iter().rev().max_by_key(|(_, n)| **n) else { continue };
        let co = rows
            .iter()
            .filter(|r| (r.0, r.1) == who && r.2 == ch)
            .map(|r| (r.3, r.4))
            .rev()
            .max_by_key(|(co, n)| (*n, -co))
            .map_or(0, |(co, _)| co);
        out.insert(who, (ch, co));
    }
    Ok(out)
}
