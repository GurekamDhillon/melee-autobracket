//! Live games from our game's headless Slippi viewer (`melee slippi-viewer`; docs/ladder.md,
//! "How games are followed").
//!
//! The viewer runs on the same machine, watches every broadcast sent to the ladder's Slippi
//! account, writes each game to `out_dir/<broadcastId>/Game_*.slp` as it is played, and POSTs one
//! JSON notice per event to `--notify http://<notify_listen>/ladder/internal/slp`. This module is
//! that listener: its own TCP listener on a loopback address, never the public one, so a reverse
//! proxy cannot route to it. Each notice becomes the same [`ViewerEvent`] the Launcher's Spectate
//! Remote Control yields, so the relay and ingest paths are shared:
//!
//! - `broadcast-start-event` / `broadcast-stop-event`: who is broadcasting (no-show and
//!   one-sided checks read it);
//! - `new-file-event`: a game began; its growing file is fed into the live relay;
//! - `game-end-event`: the file is complete; it is read and ingested (both players' copies of a
//!   game, each from its own folder, so they never clash).
//!
//! Refused: a peer that is not loopback, a request carrying proxy forwarding headers, a body that
//! is not JSON, and a `filePath` that is not an absolute `.slp` path inside `out_dir`.

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::post;
use axum::Router;
use bytes::Bytes;
use ladder_viewer::{Broadcast, Broadcaster, ViewerEvent};
use serde::Deserialize;

use super::config::ViewerSection;
use crate::state::AppState;

/// The notify route (the viewer's `--notify` URL path).
pub const NOTIFY_PATH: &str = "/ladder/internal/slp";

/// Largest notice body (a notice is a few hundred bytes).
const MAX_BODY: usize = 16 * 1024;

/// Headers a reverse proxy adds: a request carrying one came through a proxy, not from the
/// viewer, even when the proxy's own connection is loopback.
const FORWARDED: [&str; 4] = ["forwarded", "x-forwarded-for", "x-real-ip", "x-autobracket-proxy"];

struct Ctx {
    app: AppState,
    /// `out_dir`, resolved.
    out_dir: PathBuf,
    /// Live broadcasts by id (from start / stop notices, and any file notice).
    live: Mutex<BTreeMap<String, Broadcast>>,
    /// Files already ingested.
    done: Mutex<HashSet<PathBuf>>,
}

impl Ctx {
    fn publish(&self) {
        let list = self.live.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        self.app.ladder.set_broadcasts(list);
    }

    fn seen(&self, b: &Broadcast) {
        let added = self
            .live
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(b.id.clone(), b.clone())
            .is_none_or(|old| old != *b);
        if added {
            self.publish();
        }
    }

    /// `raw` as a file inside `out_dir`: absolute, no `..`, an `.slp`, its folder (and the
    /// file, once it exists) resolving inside `out_dir`.
    fn file(&self, raw: &str) -> Option<PathBuf> {
        let p = Path::new(raw);
        if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        let path = ladder_viewer::inside(&self.out_dir, p)?;
        match std::fs::canonicalize(&path) {
            // a link inside the folder must not lead out of it
            Ok(real) => real.starts_with(&self.out_dir).then_some(path),
            Err(_) => Some(path),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notice {
    op: String,
    broadcast_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    broadcaster: Option<Who>,
    #[serde(default)]
    file_path: Option<String>,
}

#[derive(Deserialize)]
struct Who {
    #[serde(default)]
    name: String,
    #[serde(default)]
    uid: String,
}

impl Notice {
    fn broadcast(&self) -> Broadcast {
        let who = self.broadcaster.as_ref();
        Broadcast {
            id: self.broadcast_id.clone(),
            name: self.name.clone(),
            broadcaster: Broadcaster {
                name: who.map(|w| w.name.clone()).unwrap_or_default(),
                uid: who.map(|w| w.uid.clone()).unwrap_or_default(),
            },
        }
    }
}

/// The notify listener's routes over `out_dir` (which must exist). Requests must carry
/// `ConnectInfo<SocketAddr>` ([`crate::serve`] adds it).
pub fn router(app: AppState, out_dir: &Path) -> std::io::Result<Router> {
    let ctx = Arc::new(Ctx {
        app,
        out_dir: std::fs::canonicalize(out_dir)?,
        live: Mutex::default(),
        done: Mutex::default(),
    });
    Ok(Router::new()
        .route(NOTIFY_PATH, post(notice))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(ctx))
}

/// Starts the notify listener on `v.notify_listen` and ingests finished games in `out_dir`
/// from the last hour (games that ended while the server was down). Returns at once; the bound
/// address goes to `state.ladder.notify_addr`.
pub fn start(state: &AppState, v: &ViewerSection) {
    let (Some(out_dir), Ok(addr)) = (v.out_dir.clone(), v.notify_addr()) else {
        tracing::error!("ladder viewer: out_dir or notify_listen missing (config validation should have refused it)");
        return;
    };
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        tracing::error!(error = %e, dir = %out_dir.display(), "ladder viewer: out_dir unusable");
        return;
    }
    let app = match router(state.clone(), &out_dir) {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, dir = %out_dir.display(), "ladder viewer: out_dir unusable");
            return;
        }
    };
    let listener = match std::net::TcpListener::bind(addr)
        .and_then(|l| l.set_nonblocking(true).map(|_| l))
        .and_then(tokio::net::TcpListener::from_std)
    {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, %addr, "ladder viewer: the notify listener could not bind");
            return;
        }
    };
    if let Ok(bound) = listener.local_addr() {
        let _ = state.ladder.notify_addr.set(bound);
        tracing::info!(addr = %bound, "ladder viewer notify listener");
    }
    let served = tokio::spawn(crate::serve(listener, app, 16));
    state.tasks.add(served.abort_handle());
    let st = state.clone();
    let scan = tokio::spawn(async move {
        let since = SystemTime::now() - Duration::from_secs(3600);
        scan_missed(&st, &out_dir, since).await;
    });
    state.tasks.add(scan.abort_handle());
}

/// One notice. 204 when taken; 403 for a refused sender or path; 400 / 415 for a bad body.
async fn notice(
    State(ctx): State<Arc<Ctx>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    if !peer.ip().is_loopback() || FORWARDED.iter().any(|h| headers.contains_key(*h)) {
        tracing::warn!(%peer, "ladder viewer notify refused: not a local sender");
        return StatusCode::FORBIDDEN;
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json")));
    if !json {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE;
    }
    let Ok(n) = serde_json::from_slice::<Notice>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    if n.broadcast_id.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    let b = n.broadcast();
    match n.op.as_str() {
        "broadcast-start-event" => ctx.seen(&b),
        "broadcast-stop-event" => {
            let removed = ctx.live.lock().unwrap_or_else(|e| e.into_inner()).remove(&b.id).is_some();
            if removed {
                ctx.publish();
            }
        }
        "new-file-event" | "game-end-event" => {
            let raw = n.file_path.as_deref().unwrap_or("");
            let Some(path) = ctx.file(raw) else {
                tracing::warn!(op = %n.op, "ladder viewer notify refused: file outside out_dir");
                return StatusCode::FORBIDDEN;
            };
            ctx.seen(&b);
            if n.op == "new-file-event" {
                super::handle_viewer_event(&ctx.app, ViewerEvent::GameStarted { broadcast: b, path }).await;
            } else {
                if !ctx.done.lock().unwrap_or_else(|e| e.into_inner()).insert(path.clone()) {
                    return StatusCode::NO_CONTENT;
                }
                // Answer at once: the viewer waits on this POST (5 s timeout).
                let app = ctx.app.clone();
                let task = tokio::spawn(async move { finish(&app, Some(b), path).await });
                ctx.app.tasks.add(task.abort_handle());
            }
        }
        _ => return StatusCode::BAD_REQUEST,
    }
    StatusCode::NO_CONTENT
}

/// Reads a finished game and ingests it.
async fn finish(state: &AppState, broadcast: Option<Broadcast>, path: PathBuf) {
    match ladder_viewer::read_slp(&path).await {
        Ok(bytes) => {
            super::handle_viewer_event(state, ViewerEvent::Game { broadcast, path, bytes }).await;
        }
        Err(e) => tracing::warn!(error = %e, file = %path.display(), "ladder viewer: reading a finished game failed"),
    }
}

/// Whether `bytes` start like a finished .slp (the raw length at offset 11 is set).
fn complete(head: &[u8]) -> bool {
    head.len() >= 15 && head.starts_with(b"{U\x03raw[$U#l") && head[11..15] != [0, 0, 0, 0]
}

/// Ingests finished files in `out_dir/*/` modified since `since` (their broadcast is unknown:
/// they count as a copy from an unknown stream, as the Launcher path's reconnect scan does).
async fn scan_missed(state: &AppState, out_dir: &Path, since: SystemTime) {
    let mut found = Vec::new();
    let Ok(mut dirs) = tokio::fs::read_dir(out_dir).await else { return };
    while let Ok(Some(d)) = dirs.next_entry().await {
        if !d.file_type().await.is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(mut files) = tokio::fs::read_dir(d.path()).await else { continue };
        while let Ok(Some(f)) = files.next_entry().await {
            let Ok(meta) = f.metadata().await else { continue };
            if !meta.is_file() || meta.modified().map_or(true, |m| m < since) {
                continue;
            }
            if let Some(p) = ladder_viewer::inside(out_dir, &f.path()) {
                found.push(p);
            }
        }
    }
    found.sort();
    for path in found {
        let mut head = [0u8; 15];
        let ok = match tokio::fs::File::open(&path).await {
            Ok(mut f) => {
                use tokio::io::AsyncReadExt;
                f.read_exact(&mut head).await.is_ok() && complete(&head)
            }
            Err(_) => false,
        };
        if ok {
            finish(state, None, path).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_file_is_not_complete() {
        let mut h = b"{U\x03raw[$U#l".to_vec();
        h.extend([0, 0, 0, 0]);
        assert!(!complete(&h));
        h[14] = 9;
        assert!(complete(&h));
        assert!(!complete(b"{U\x03raw"));
    }
}
