//! The on-disk cache of share images. One render per `(share, edition, panel, size)` at a
//! time (later requests for the same image wait for it and read the file), and at most
//! [`MAX_RENDERS`] renders at once across the process.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tokio::sync::Semaphore;

use super::image::ImageSize;

/// Renders running at once, across every image.
pub const MAX_RENDERS: usize = 2;

/// A temporary file older than this is left over from a failed write.
const STALE_TMP: Duration = Duration::from_secs(60);

type Inflight = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

fn inflight() -> &'static Inflight {
    static M: OnceLock<Inflight> = OnceLock::new();
    M.get_or_init(Default::default)
}

fn slots() -> &'static Semaphore {
    static S: Semaphore = Semaphore::const_new(MAX_RENDERS);
    &S
}

/// The cache file name of an image. `edition` is [`super::edition`]: the recap's version and
/// the names it shows, so a rebuild, a rename or an anonymised player each get a new image.
pub fn file_name(share_id: &str, edition: &str, idx: usize, size: ImageSize) -> String {
    format!("{share_id}-{edition}-{idx}-{}.png", size.as_str())
}

/// Takes the key's entry out of the in-flight map when the holder is done (or dropped), unless
/// a newer entry has replaced it.
struct Leave<'a> {
    key: &'a str,
    lock: &'a Arc<tokio::sync::Mutex<()>>,
}

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        let mut m = inflight().lock().unwrap_or_else(|e| e.into_inner());
        if m.get(self.key).is_some_and(|l| Arc::ptr_eq(l, self.lock)) {
            m.remove(self.key);
        }
    }
}

/// The image's PNG: from `dir` if it is there, otherwise from `render` (run on the blocking
/// pool), written to `dir` for next time. A failed cache write is logged and the PNG is still
/// returned.
pub async fn cached_png(
    dir: PathBuf,
    share_id: &str,
    edition: &str,
    idx: usize,
    size: ImageSize,
    render: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
) -> Result<Vec<u8>, String> {
    let name = file_name(share_id, edition, idx, size);
    let path = dir.join(&name);
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok(bytes);
    }
    let lock = inflight()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(name.clone())
        .or_default()
        .clone();
    let _leave = Leave {
        key: &name,
        lock: &lock,
    };
    let _one = lock.lock().await;
    // Whoever held the lock before may have written it.
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok(bytes);
    }
    let _slot = slots().acquire().await.map_err(|e| e.to_string())?;
    #[cfg(feature = "testkit")]
    count_render(&name);
    let share_id = share_id.to_owned();
    let edition = edition.to_owned();
    tokio::task::spawn_blocking(move || {
        let png = render()?;
        if let Err(e) = write(&dir, &path, &share_id, &edition, &png) {
            tracing::warn!(error = %e, "recap image cache write failed");
        }
        Ok(png)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Writes `png` to `path` through a temporary file (a reader never sees half a file), then
/// deletes `share_id`'s files of other editions and its temporary files left from failed writes.
fn write(dir: &Path, path: &Path, share_id: &str, edition: &str, png: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
    let tmp = dir.join(format!(".{share_id}-{}.tmp", hex::encode(nonce)));
    std::fs::write(&tmp, png)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    let keep = format!("{share_id}-{edition}-");
    let prefix = format!("{share_id}-");
    let tmp_prefix = format!(".{share_id}-");
    let now = SystemTime::now();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let old_version = name.starts_with(&prefix) && !name.starts_with(&keep);
        // Another image of this share may be mid-write: only old temporary files go.
        let stale_tmp = name.starts_with(&tmp_prefix)
            && name.ends_with(".tmp")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| now.duration_since(t).unwrap_or_default() > STALE_TMP);
        if old_version || stale_tmp {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(feature = "testkit")]
fn renders() -> &'static Mutex<HashMap<String, u32>> {
    static R: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

#[cfg(feature = "testkit")]
fn count_render(name: &str) {
    *renders()
        .lock()
        .unwrap()
        .entry(name.to_owned())
        .or_default() += 1;
}

/// Test hook: how many times the image cached as `file_name` has been rendered.
#[cfg(feature = "testkit")]
pub fn render_count(file_name: &str) -> u32 {
    renders()
        .lock()
        .unwrap()
        .get(file_name)
        .copied()
        .unwrap_or(0)
}
