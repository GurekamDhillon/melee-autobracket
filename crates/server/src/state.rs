use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use sqlx::SqlitePool;
use tokio::sync::Notify;
use tokio::task::AbortHandle;

use crate::config::Config;
use crate::jwks::Jwks;
use crate::logging::Rejections;
use crate::net::Cidr;
use crate::resim::Resim;

#[derive(Clone)]
pub struct AppState {
    pub cfg: Arc<Config>,
    pub db: SqlitePool,
    pub resim: Arc<dyn Resim>,
    /// Signalled when background work (judging, re-simulation) may be ready.
    pub wake: Arc<Notify>,
    /// The background tasks `build_app` spawned.
    pub tasks: Arc<Tasks>,
    /// Requests refused for their signature, summarised in the log.
    pub rejections: Arc<Rejections>,
    /// When this process started, unix seconds. The stall check counts a set's inactivity
    /// from here at the earliest: time the server was down is not inactivity it observed.
    pub started_at: i64,
    /// Set once a game counted peer-only because the configured verifier was unavailable has
    /// been logged at error level: that happens once per process, every such game after it
    /// only gets its own warning.
    pub peer_only_alarm: Arc<AtomicBool>,
    /// The live relay's streams (display only; never read for results).
    pub live: Arc<crate::live::LiveHub>,
    /// The ladder's in-memory state (who is broadcasting, linked codes).
    pub ladder: Arc<crate::ladder::Runtime>,
    /// Zitadel hook signatures already used.
    pub hook_seen: Arc<crate::routes::hooks::HookReplayCache>,
    /// Zitadel's API with the server's service token (`identity.zitadel_pat_file`), if set.
    pub zitadel: Option<Arc<crate::zitadel::ZitadelApi>>,
    /// `cfg.trusted_proxies`, parsed: the reverse proxies whose identity headers are read.
    pub trusted: Arc<[Cidr]>,
    /// The identity provider's signing keys (used only with `cfg.identity`).
    pub jwks: Arc<Jwks>,
    /// The site models loaded at start-up.
    pub models: Arc<crate::models::ModelStore>,
    /// The live relay's model stats (display only).
    pub live_stats: Arc<crate::live_stats::LiveStats>,
    /// The channel overlays' key and on-air set (display only).
    pub channel: Arc<crate::channel::Channel>,
    /// The replay collection (`[corpus]`); `None` when it is off.
    pub corpus: Option<Arc<crate::corpus::Corpus>>,
}

/// Abort handles of spawned background tasks, so an embedder (e.g. a test) can stop them.
#[derive(Default)]
pub struct Tasks(Mutex<Vec<AbortHandle>>);

impl Tasks {
    pub fn add(&self, handle: AbortHandle) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(handle);
    }

    /// Aborts every task added so far.
    pub fn abort_all(&self) {
        for handle in self.0.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            handle.abort();
        }
    }
}
