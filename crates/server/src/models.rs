//! The site models: `danger.bin`, `punish.bin` and `habits_pop.json`, read once at start-up
//! from `[models] dir`. A model is served to the pages, and used by the recap worker, only
//! when its id is approved (`[models] approved`), or with `serve_unapproved_locally` on a
//! loopback bind. `moments_cdf.json` (the moment library's ranking table, built offline by
//! `stats_engine`'s `moment_dist`) is read from the same directory and approved the same way,
//! by the first 12 hex digits of its SHA-256.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use stats_engine::moments::Cdf;
use stats_engine::Models;
use tracing::{info, warn};

use crate::config::ModelsConfig;

/// The files `/models/{file}` serves, with the model kind each one is.
pub const FILES: [(&str, &str); 3] =
    [("danger.bin", "danger"), ("punish.bin", "punish"), ("habits_pop.json", "habits")];

/// One loaded file: its id and bytes.
#[derive(Debug, Clone)]
pub struct Served {
    pub id: String,
    pub bytes: Arc<Vec<u8>>,
    pub json: bool,
}

#[derive(Debug, Default)]
pub struct ModelStore {
    /// `file -> served` of every file that loaded, approved or not.
    files: BTreeMap<&'static str, Served>,
    /// The approved ids, and whether every loaded model counts as approved.
    approved: Vec<String>,
    unapproved_ok: bool,
    /// The approved models, for the recap worker.
    analysis: Arc<Models>,
    /// The approved moments ranking table, for the highlight picker.
    moments: Option<Arc<Cdf>>,
}

/// The moments ranking table's file in `[models] dir`.
pub const MOMENTS_CDF: &str = "moments_cdf.json";

impl ModelStore {
    /// Reads whichever of [`FILES`] exist in `cfg.dir`; one that does not load is logged and
    /// left out.
    pub fn load(cfg: &ModelsConfig) -> ModelStore {
        let mut store = ModelStore {
            approved: cfg.approved.clone(),
            unapproved_ok: cfg.serve_unapproved_locally,
            ..ModelStore::default()
        };
        let Some(dir) = &cfg.dir else { return store };
        let mut analysis = Models::default();
        for (file, kind) in FILES {
            let bytes = match std::fs::read(Path::new(dir).join(file)) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    warn!(file, error = %e, "model file unreadable");
                    continue;
                }
            };
            // Loaded into a scratch set first, so the id is the engine's own.
            let mut probe = Models::default();
            let id = match probe.set(kind, &bytes) {
                // The population table is approved by its content, like the weights: the
                // first 12 hex digits of its SHA-256 (its `version` stays a label).
                Ok(_) if kind == "habits" => hex::encode(Sha256::digest(&bytes))[..12].to_owned(),
                Ok(id) => id,
                Err(e) => {
                    warn!(file, error = %e, "model file did not load");
                    continue;
                }
            };
            let served = Served { id: id.clone(), bytes: Arc::new(bytes.clone()), json: kind == "habits" };
            if store.servable_id(&id) {
                let _ = analysis.set(kind, &bytes);
            }
            info!(file, id, approved = store.servable_id(&id), "model loaded");
            store.files.insert(file, served);
        }
        store.analysis = Arc::new(analysis);
        match std::fs::read(Path::new(dir).join(MOMENTS_CDF)) {
            Ok(bytes) => match Cdf::from_json(&bytes) {
                Ok(cdf) => {
                    let id = hex::encode(Sha256::digest(&bytes))[..12].to_owned();
                    let approved = store.servable_id(&id);
                    info!(file = MOMENTS_CDF, id, approved, version = cdf.version, "moments table loaded");
                    if approved {
                        store.moments = Some(Arc::new(cdf));
                    }
                }
                Err(e) => warn!(file = MOMENTS_CDF, error = %e, "moments table did not load"),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => warn!(file = MOMENTS_CDF, error = %e, "moments table unreadable"),
        }
        store
    }

    /// The approved moments ranking table; `None` until one is in `[models] dir` and approved
    /// (the highlight picker waits for it).
    pub fn moments(&self) -> Option<&Arc<Cdf>> {
        self.moments.as_ref()
    }

    fn servable_id(&self, id: &str) -> bool {
        self.unapproved_ok || self.approved.iter().any(|a| a == id)
    }

    /// The file `file` when it is loaded and approved (or local dev).
    pub fn servable(&self, file: &str) -> Option<&Served> {
        self.files.get(file).filter(|s| self.servable_id(&s.id))
    }

    /// The id of each servable model kind, `danger`, `punish`, `habits`.
    pub fn servable_ids(&self) -> BTreeMap<&'static str, String> {
        FILES
            .iter()
            .filter_map(|&(file, kind)| self.servable(file).map(|s| (kind, s.id.clone())))
            .collect()
    }

    /// The approved models the recap worker runs.
    pub fn analysis(&self) -> &Arc<Models> {
        &self.analysis
    }

    /// Whether the worker has a danger or punish model to run.
    pub fn analysis_on(&self) -> bool {
        self.analysis.danger.is_some() || self.analysis.punish.is_some()
    }
}
