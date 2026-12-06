//! Follows ladder games through Slippi Launcher's own Spectate Remote Control API.
//!
//! The ladder never talks to Slippi's servers. A real Slippi Launcher, signed in as the ladder's
//! Slippi account and with "Spectate Remote Control" started, receives the broadcasts players
//! point at the ladder's Spectator ID; this crate is a client of that Launcher's loopback
//! WebSocket: it lists broadcasts, asks the Launcher to watch the ones a [`WatchPolicy`] wants,
//! and reads each finished game's .slp file the Launcher writes. See `docs/ladder.md`.
//!
//! [`fake`] is a stand-in Launcher for tests and local runs: same protocol, games from .slp
//! files.

pub mod fake;
pub mod protocol;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

pub use protocol::{Broadcast, Broadcaster};
use protocol::{parse_message, Message, Request, SUBPROTOCOL};

/// Largest .slp file read (a long game is a few MB).
pub const MAX_SLP_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct ViewerConfig {
    /// The Launcher's remote-control endpoint, `ws://127.0.0.1:<port>`. Only loopback hosts
    /// are accepted.
    pub url: String,
    /// The Launcher's spectate folder (its spectate replay folder setting). Files the
    /// Launcher names outside it are refused. `None`: taken from the Launcher's first
    /// spectate-broadcast answer, which names it.
    pub spectate_dir: Option<PathBuf>,
    /// How often to ask for the broadcast list.
    pub list_interval: Duration,
    pub reconnect_min: Duration,
    pub reconnect_max: Duration,
    /// Most broadcasts watched at once (each one is a playback Dolphin on the Launcher's
    /// machine).
    pub max_watching: usize,
    /// After the Launcher reports a playback Dolphin closed, wait this long before asking to
    /// watch that broadcast again.
    pub rewatch_after: Duration,
    /// On the first connection, report finished .slp files in the spectate folder modified
    /// since this time (games that ended while this service was down). `None`: only new games.
    pub scan_since: Option<SystemTime>,
}

impl ViewerConfig {
    pub fn new(url: impl Into<String>, spectate_dir: Option<PathBuf>) -> Self {
        Self {
            url: url.into(),
            spectate_dir,
            list_interval: Duration::from_secs(5),
            reconnect_min: Duration::from_millis(500),
            reconnect_max: Duration::from_secs(30),
            max_watching: 16,
            rewatch_after: Duration::from_secs(60),
            scan_since: None,
        }
    }
}

/// Which broadcasts to watch. Asked for every listed broadcast on every list refresh, with the
/// whole list (so a policy can pick one broadcast out of a group). A watched broadcast the
/// policy stops wanting is stopped once its current game has ended.
///
/// Slippi Launcher names spectate files by the game's start time to the second
/// (`Game_YYYYMMDDTHHMMSS.slp`) in one folder, so two watched broadcasts of the SAME game write
/// into one file and corrupt it: a policy must not watch both players of one match.
pub trait WatchPolicy: Send + Sync {
    fn should_watch(&self, broadcast: &Broadcast, all: &[Broadcast]) -> bool;
}

/// Watch every broadcast offered.
pub struct WatchAll;

impl WatchPolicy for WatchAll {
    fn should_watch(&self, _: &Broadcast, _: &[Broadcast]) -> bool {
        true
    }
}

impl<F: Fn(&Broadcast, &[Broadcast]) -> bool + Send + Sync> WatchPolicy for F {
    fn should_watch(&self, broadcast: &Broadcast, all: &[Broadcast]) -> bool {
        self(broadcast, all)
    }
}

/// What the viewer reports.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewerEvent {
    Connected,
    Disconnected { reason: String },
    /// The latest broadcast list.
    Broadcasts(Vec<Broadcast>),
    /// The Launcher is now watching this broadcast.
    Watching(Broadcast),
    /// A game started on a watched broadcast.
    GameStarted { broadcast: Broadcast, path: PathBuf },
    /// A game whose file is unusable: two watched broadcasts started a game in the same second,
    /// and the Launcher wrote both into one file. The game must be replayed.
    Lost {
        broadcast: Option<Broadcast>,
        path: PathBuf,
        reason: String,
    },
    /// A finished game's .slp. `broadcast` is `None` for a file found in the spectate folder
    /// after a reconnect (its end event was missed), whose broadcast is not known.
    Game {
        broadcast: Option<Broadcast>,
        path: PathBuf,
        bytes: Vec<u8>,
    },
    /// Something went wrong that the viewer handled (logged for operators).
    Warning(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ViewerError {
    #[error("the remote-control URL must be ws:// to a loopback address: {0}")]
    NotLoopback(String),
}

/// Checks that `url` is `ws://` to localhost or a loopback IP.
pub fn check_url(url: &str) -> Result<(), ViewerError> {
    let rest = url
        .strip_prefix("ws://")
        .ok_or_else(|| ViewerError::NotLoopback(url.into()))?;
    let host_port = rest.split('/').next().unwrap_or("");
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host_port.rsplit_once(':').map_or(host_port, |(h, _)| h)
    };
    let ok = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if ok {
        Ok(())
    } else {
        Err(ViewerError::NotLoopback(url.into()))
    }
}

/// Whether `path` names an .slp file inside `dir` (after resolving both). The file itself may
/// not exist yet (a game-start event can arrive before the Launcher creates it), so its folder
/// is resolved, not the file.
pub fn inside(dir: &Path, path: &Path) -> Option<PathBuf> {
    let dir = std::fs::canonicalize(dir).ok()?;
    let name = path.file_name()?;
    let folder = std::fs::canonicalize(path.parent()?).ok()?;
    let is_slp = Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("slp"));
    (is_slp && folder.starts_with(&dir)).then(|| folder.join(name))
}

/// Reads a finished .slp (at most [`MAX_SLP_BYTES`]), retrying briefly while it is held.
pub async fn read_slp(path: &Path) -> std::io::Result<Vec<u8>> {
    let meta = tokio::fs::metadata(path).await?;
    if meta.len() > MAX_SLP_BYTES {
        return Err(std::io::Error::other("file too large"));
    }
    // The Launcher reports a game's end after closing the file; retry briefly anyway in case
    // a virus scanner or the filesystem holds it.
    let mut last = None;
    for _ in 0..5 {
        match tokio::fs::read(path).await {
            Ok(b) => return Ok(b),
            Err(e) => last = Some(e),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("unreadable")))
}

/// State kept across reconnects.
#[derive(Default)]
struct State {
    /// Last known broadcast info by id (kept after a broadcast leaves the list, so a late
    /// game-end still maps to its broadcaster).
    known: HashMap<String, Broadcast>,
    /// Broadcast id -> playback Dolphin id, as the Launcher reports it.
    watching: HashMap<String, String>,
    /// Watch requests sent and not answered.
    pending: HashSet<String>,
    /// Broadcasts not to re-request before the given time.
    hold: HashMap<String, Instant>,
    /// Canonical paths of .slp files already reported.
    done: HashSet<PathBuf>,
    /// Paths the Launcher is writing right now (from new-file and spectating events).
    open: HashSet<PathBuf>,
    /// Broadcast id -> the file its current game is being written to.
    open_by: HashMap<String, PathBuf>,
    /// Files two broadcasts are writing at once (a start-second name clash).
    collided: HashSet<PathBuf>,
    /// When the last connection dropped (for the missed-file scan).
    dropped_at: Option<SystemTime>,
    /// The spectate folder: configured, or learned from the Launcher.
    dir: Option<PathBuf>,
}

impl State {
    fn file(&self, path: &str) -> Option<PathBuf> {
        inside(self.dir.as_deref()?, Path::new(path))
    }
}

/// Runs the viewer until `shutdown` turns true: connects, reconnects with backoff, and sends
/// what it sees to `tx`.
pub async fn run(
    cfg: ViewerConfig,
    policy: Arc<dyn WatchPolicy>,
    tx: mpsc::Sender<ViewerEvent>,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), ViewerError> {
    check_url(&cfg.url)?;
    let mut state = State {
        dropped_at: cfg.scan_since,
        dir: cfg.spectate_dir.clone(),
        ..State::default()
    };
    let mut backoff = cfg.reconnect_min;
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        let started = Instant::now();
        let reason = tokio::select! {
            r = session(&cfg, policy.as_ref(), &tx, &mut state) => r,
            _ = shutdown.changed() => return Ok(()),
        };
        state.dropped_at.get_or_insert_with(SystemTime::now);
        state.watching.clear();
        state.pending.clear();
        state.open_by.clear();
        let _ = tx.send(ViewerEvent::Disconnected { reason: reason.clone() }).await;
        tracing::warn!(%reason, "launcher remote control disconnected");
        if started.elapsed() > Duration::from_secs(10) {
            backoff = cfg.reconnect_min;
        }
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = shutdown.changed() => return Ok(()),
        }
        backoff = (backoff * 2).min(cfg.reconnect_max);
    }
}

/// One connection; returns why it ended.
async fn session(
    cfg: &ViewerConfig,
    policy: &dyn WatchPolicy,
    tx: &mpsc::Sender<ViewerEvent>,
    state: &mut State,
) -> String {
    let mut req = match cfg.url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => return format!("bad url: {e}"),
    };
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(SUBPROTOCOL),
    );
    let ws = match tokio::time::timeout(
        Duration::from_secs(10),
        tokio_tungstenite::connect_async(req),
    )
    .await
    {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => return format!("connect: {e}"),
        Err(_) => return "connect: timed out".into(),
    };
    let (mut sink, mut stream) = ws.split();
    let _ = tx.send(ViewerEvent::Connected).await;
    tracing::info!("launcher remote control connected");

    let mut tick = tokio::time::interval(cfg.list_interval);
    loop {
        let mut out: Vec<Request> = Vec::new();
        tokio::select! {
            _ = tick.tick() => out.push(Request::ListBroadcasts),
            msg = stream.next() => {
                let text = match msg {
                    None => return "closed".into(),
                    Some(Err(e)) => return format!("read: {e}"),
                    Some(Ok(WsMessage::Text(t))) => t.to_string(),
                    Some(Ok(WsMessage::Close(c))) => return format!("closed by launcher: {c:?}"),
                    Some(Ok(_)) => continue,
                };
                let msg = match parse_message(&text) {
                    Ok(Some(m)) => m,
                    Ok(None) => continue,
                    Err(e) => {
                        let _ = tx.send(ViewerEvent::Warning(format!("unparsable message: {e}"))).await;
                        continue;
                    }
                };
                handle(cfg, policy, tx, state, msg, &mut out).await;
            }
        }
        for r in out {
            let text = serde_json::to_string(&r).expect("request encodes");
            if let Err(e) = sink.send(WsMessage::Text(text.into())).await {
                return format!("write: {e}");
            }
        }
    }
}

async fn handle(
    cfg: &ViewerConfig,
    policy: &dyn WatchPolicy,
    tx: &mpsc::Sender<ViewerEvent>,
    state: &mut State,
    msg: Message,
    out: &mut Vec<Request>,
) {
    match msg {
        Message::SpectatingBroadcasts { spectating_broadcasts } => {
            for b in spectating_broadcasts {
                if let Some(p) = b.file_path.as_deref().and_then(|p| state.file(p)) {
                    state.open.insert(p.clone());
                    state.open_by.insert(b.broadcast_id.clone(), p);
                }
                state.watching.insert(b.broadcast_id, b.dolphin_id);
            }
            // Games that ended while disconnected (the Launcher sends this event first on
            // every connection, so the files it is still writing are known by now).
            if let Some(since) = state.dropped_at.take() {
                scan_missed(since, tx, state).await;
            }
        }
        Message::ListBroadcasts { broadcasts, err } => {
            if let Some(err) = err {
                let _ = tx.send(ViewerEvent::Warning(format!("list-broadcasts: {err}"))).await;
                return;
            }
            let list = broadcasts.unwrap_or_default();
            let ids: HashSet<&str> = list.iter().map(|b| b.id.as_str()).collect();
            // Stop watching broadcasts that ended (closes their playback Dolphin).
            let gone: Vec<String> = state
                .watching
                .keys()
                .filter(|id| !ids.contains(id.as_str()))
                .cloned()
                .collect();
            for id in gone {
                state.watching.remove(&id);
                state.open_by.remove(&id);
                out.push(Request::StopBroadcast { broadcast_id: id });
            }
            // Stop broadcasts the policy no longer wants, between games only.
            let unwanted: Vec<String> = list
                .iter()
                .filter(|b| state.watching.contains_key(&b.id))
                .filter(|b| !state.open_by.contains_key(&b.id))
                .filter(|b| !policy.should_watch(b, &list))
                .map(|b| b.id.clone())
                .collect();
            for id in unwanted {
                state.watching.remove(&id);
                out.push(Request::StopBroadcast { broadcast_id: id });
            }
            let now = Instant::now();
            state.hold.retain(|_, until| *until > now);
            for b in &list {
                state.known.insert(b.id.clone(), b.clone());
                let busy = state.watching.len() + state.pending.len();
                if state.watching.contains_key(&b.id)
                    || state.pending.contains(&b.id)
                    || state.hold.contains_key(&b.id)
                    || !policy.should_watch(b, &list)
                {
                    continue;
                }
                if busy >= cfg.max_watching {
                    let _ = tx
                        .send(ViewerEvent::Warning(format!(
                            "not watching broadcast {}: max_watching ({}) reached",
                            b.id, cfg.max_watching
                        )))
                        .await;
                    continue;
                }
                state.pending.insert(b.id.clone());
                out.push(Request::SpectateBroadcast {
                    broadcast_id: b.id.clone(),
                    dolphin_id: None,
                });
            }
            let _ = tx.send(ViewerEvent::Broadcasts(list)).await;
        }
        Message::SpectateBroadcast { broadcast_id, dolphin_id, path, err } => {
            match (broadcast_id, dolphin_id, err) {
                (Some(id), Some(dolphin), None) => {
                    if state.dir.is_none() {
                        state.dir = path.map(PathBuf::from);
                    }
                    state.pending.remove(&id);
                    state.watching.insert(id.clone(), dolphin);
                    if let Some(b) = state.known.get(&id) {
                        let _ = tx.send(ViewerEvent::Watching(b.clone())).await;
                    }
                }
                (id, _, err) => {
                    // The Launcher's error answer carries no broadcast id: retry them all later.
                    if let Some(id) = id {
                        state.pending.remove(&id);
                    } else {
                        state.pending.clear();
                    }
                    let _ = tx
                        .send(ViewerEvent::Warning(format!(
                            "spectate-broadcast failed: {}",
                            err.unwrap_or_default()
                        )))
                        .await;
                }
            }
        }
        Message::StopBroadcast { .. } => {}
        Message::NewFile { broadcast_id, file_path, .. } => {
            let Some(path) = state.file(&file_path) else {
                let _ = tx.send(ViewerEvent::Warning(format!("new file outside the spectate folder: {file_path}"))).await;
                return;
            };
            state.open.insert(path.clone());
            if state.open_by.iter().any(|(id, p)| *p == path && *id != broadcast_id) {
                state.collided.insert(path.clone());
                let _ = tx
                    .send(ViewerEvent::Warning(format!(
                        "two broadcasts are writing {} (same start second)",
                        path.display()
                    )))
                    .await;
            }
            state.open_by.insert(broadcast_id.clone(), path.clone());
            if let Some(b) = state.known.get(&broadcast_id) {
                let _ = tx
                    .send(ViewerEvent::GameStarted { broadcast: b.clone(), path })
                    .await;
            }
        }
        Message::GameEnd { broadcast_id, file_path, .. } => {
            let Some(path) = state.file(&file_path) else {
                let _ = tx.send(ViewerEvent::Warning(format!("game file outside the spectate folder: {file_path}"))).await;
                return;
            };
            if state.open_by.get(&broadcast_id) == Some(&path) {
                state.open_by.remove(&broadcast_id);
            }
            let still_open = state.open_by.values().any(|p| *p == path);
            if !still_open {
                state.open.remove(&path);
            }
            if state.collided.contains(&path) {
                if !still_open {
                    state.collided.remove(&path);
                    state.done.insert(path.clone());
                }
                let _ = tx
                    .send(ViewerEvent::Lost {
                        broadcast: state.known.get(&broadcast_id).cloned(),
                        path,
                        reason: "two broadcasts were written into one file (same start second)".into(),
                    })
                    .await;
                return;
            }
            if !state.done.insert(path.clone()) {
                return;
            }
            match read_slp(&path).await {
                Ok(bytes) => {
                    let _ = tx
                        .send(ViewerEvent::Game {
                            broadcast: state.known.get(&broadcast_id).cloned(),
                            path,
                            bytes,
                        })
                        .await;
                }
                Err(e) => {
                    let _ = tx
                        .send(ViewerEvent::Warning(format!("reading {}: {e}", path.display())))
                        .await;
                }
            }
        }
        Message::DolphinClosed { dolphin_id } => {
            let ids: Vec<String> = state
                .watching
                .iter()
                .filter(|(_, d)| **d == dolphin_id)
                .map(|(b, _)| b.clone())
                .collect();
            for id in ids {
                state.watching.remove(&id);
                state.hold.insert(id, Instant::now() + cfg.rewatch_after);
            }
        }
    }
}

/// Reports .slp files in the spectate folder written since `since` that were not reported and
/// are not being written (their game-end event was missed while disconnected).
async fn scan_missed(
    since: SystemTime,
    tx: &mpsc::Sender<ViewerEvent>,
    state: &mut State,
) {
    let Some(folder) = state.dir.clone() else {
        return;
    };
    let Ok(mut dir) = tokio::fs::read_dir(&folder).await else {
        return;
    };
    let mut found = Vec::new();
    while let Ok(Some(entry)) = dir.next_entry().await {
        let path = entry.path();
        let Ok(meta) = entry.metadata().await else { continue };
        if !meta.is_file() || meta.modified().map_or(true, |m| m < since) {
            continue;
        }
        let Some(path) = inside(&folder, &path) else { continue };
        if state.done.contains(&path) || state.open.contains(&path) {
            continue;
        }
        found.push(path);
    }
    found.sort();
    for path in found {
        state.done.insert(path.clone());
        match read_slp(&path).await {
            Ok(bytes) => {
                let _ = tx
                    .send(ViewerEvent::Game { broadcast: None, path, bytes })
                    .await;
            }
            Err(e) => {
                let _ = tx
                    .send(ViewerEvent::Warning(format!("reading {}: {e}", path.display())))
                    .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectate_folder_check_allows_files_not_yet_created() {
        let dir = std::env::temp_dir().join(format!("ladder-viewer-inside-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Spectate")).unwrap();
        let spectate = dir.join("Spectate");
        assert!(inside(&spectate, &spectate.join("Game_new.slp")).is_some());
        assert!(inside(&spectate, &spectate.join("notes.txt")).is_none());
        assert!(inside(&spectate, &dir.join("Game_elsewhere.slp")).is_none());
        assert!(inside(&spectate, &spectate.join("..").join("Game_up.slp")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_loopback_urls() {
        assert!(check_url("ws://127.0.0.1:49809").is_ok());
        assert!(check_url("ws://localhost:49809").is_ok());
        assert!(check_url("ws://[::1]:49809").is_ok());
        assert!(check_url("ws://10.0.0.2:49809").is_err());
        assert!(check_url("wss://127.0.0.1:49809").is_err());
        assert!(check_url("ws://example.org").is_err());
    }
}
