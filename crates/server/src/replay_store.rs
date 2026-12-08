//! Stored replays on disk: kept as `.slpz` (the Slippi community's compressed replay format,
//! the `slpz` crate) under the name the `.slp` had, next to where it was written.
//!
//! - **Names.** Code names a replay by its `.slp` path (the database keeps those paths); the
//!   file on disk is that path, or the same path with the `.slpz` extension once compressed.
//! - **Reading.** [`read`] and [`read_blocking`] answer the `.slp` bytes either way: the `.slp`
//!   when it is there, else the `.slpz` decompressed. The `.slpz` is in place before the `.slp`
//!   is removed, so a read racing a compression always finds one of them.
//! - **Compressing.** [`compress`] writes the `.slpz` through a temporary file, reads it back,
//!   decompresses it and compares it byte for byte with the `.slp`; only then is the `.slpz`
//!   renamed into place and the `.slp` removed. Any failure keeps the `.slp`. New uploads are
//!   compressed as they are stored ([`compress_upload`]); older ones by
//!   `autobracket admin replays compress` ([`compress_route`], [`compress_batch`]).

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::audit::{self, Actor};
use crate::auth::To;
use crate::logging::detail;
use crate::routes::ApiError;
use crate::state::AppState;

/// zstd level for the compressed events (the `slpz` tool's default).
pub const LEVEL: i32 = 3;

/// Extension of a compressed replay.
pub const SLPZ: &str = "slpz";

/// Suffix of a `.slpz` being written (a hidden file: `.<stem>-<nonce>.slpz.tmp`).
const TMP_SUFFIX: &str = ".slpz.tmp";

/// Suffix of a `.slp` being written by [`write_slp`] (`.<stem>-<nonce>.slp.tmp`).
const SLP_TMP_SUFFIX: &str = ".slp.tmp";

/// A temporary file older than this was left by a run that stopped; the migration removes it.
const STALE_TMP: Duration = Duration::from_secs(3600);

/// Where the compressed copy of the replay named `slp` lives: the same path, `.slpz`.
pub fn slpz_path(slp: &Path) -> PathBuf {
    slp.with_extension(SLPZ)
}

fn invalid(what: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// Runs `f`, a panic in the codec (it indexes malformed input unchecked) becoming `InvalidData`.
fn guarded(what: &str, f: impl FnOnce() -> io::Result<Vec<u8>>) -> io::Result<Vec<u8>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| Err(invalid(format_args!("{what}: malformed input"))))
}

/// `slp` as `.slpz` bytes.
pub fn encode(slp: &[u8]) -> io::Result<Vec<u8>> {
    guarded("slpz compress", || {
        let mut c = slpz::Compressor::new(LEVEL).ok_or_else(|| io::Error::other("zstd compressor"))?;
        slpz::compress(&mut c, slp).map_err(|e| invalid(format_args!("slpz compress: {e}")))
    })
}

/// `.slpz` bytes back as the `.slp` they were made from.
pub fn decode(slpz: &[u8]) -> io::Result<Vec<u8>> {
    guarded("slpz decompress", || {
        let mut d = slpz::Decompressor::new().ok_or_else(|| io::Error::other("zstd decompressor"))?;
        slpz::decompress(&mut d, slpz).map_err(|e| invalid(format_args!("slpz decompress: {e}")))
    })
}

/// The replay named `slp`: the `.slp`, else its `.slpz` decompressed. `NotFound` when neither
/// is there.
pub fn read_blocking(slp: &Path) -> io::Result<Vec<u8>> {
    match std::fs::read(slp) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match std::fs::read(slpz_path(slp)) {
            Ok(z) => decode(&z),
            Err(z) if z.kind() == io::ErrorKind::NotFound => Err(e),
            Err(z) => Err(z),
        },
        other => other,
    }
}

/// [`read_blocking`] for async code (a `.slpz` is decompressed on the blocking pool).
pub async fn read(slp: &Path) -> io::Result<Vec<u8>> {
    match tokio::fs::read(slp).await {
        Err(e) if e.kind() == io::ErrorKind::NotFound => match tokio::fs::read(slpz_path(slp)).await {
            Ok(z) => tokio::task::spawn_blocking(move || decode(&z)).await.map_err(io::Error::other)?,
            Err(z) if z.kind() == io::ErrorKind::NotFound => Err(e),
            Err(z) => Err(z),
        },
        other => other,
    }
}

/// Whether the replay named `slp` is stored, as `.slp` or `.slpz`.
pub fn exists_blocking(slp: &Path) -> bool {
    slp.exists() || slpz_path(slp).exists()
}

/// [`exists_blocking`] for async code.
pub async fn exists(slp: &Path) -> bool {
    tokio::fs::try_exists(slp).await.unwrap_or(false)
        || tokio::fs::try_exists(slpz_path(slp)).await.unwrap_or(false)
}

/// What [`compress`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compressed {
    /// The `.slp` (this many bytes) is now a verified `.slpz` (this many) and is gone.
    Done { slp: u64, slpz: u64 },
    /// No `.slp`; the `.slpz` is there.
    Already,
    /// Neither file is there.
    Missing,
}

/// Compresses the replay at `slp` in place: `.slpz` beside it, verified (read back,
/// decompressed, compared byte for byte) before the `.slp` is removed. Safe to run again at any
/// point: a `.slpz` left by a run stopped before the `.slp` was removed is verified and kept. An
/// `Err` leaves the `.slp` as it was.
pub fn compress(slp: &Path) -> io::Result<Compressed> {
    let dest = slpz_path(slp);
    let original = match std::fs::read(slp) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(if dest.exists() { Compressed::Already } else { Compressed::Missing });
        }
        Err(e) => return Err(e),
    };
    let dir = slp.parent().ok_or_else(|| io::Error::other("replay path has no directory"))?;
    let verified = |z: &[u8]| decode(z).is_ok_and(|d| d == original);
    let kept = match std::fs::read(&dest) {
        Ok(z) if verified(&z) => z.len(),
        _ => {
            let encoded = encode(&original)?;
            let tmp = tmp_beside(slp, TMP_SUFFIX)?;
            let written = write_verified(&tmp, &encoded, &verified).and_then(|()| std::fs::rename(&tmp, &dest));
            if let Err(e) = written {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            sync_dir(dir);
            encoded.len()
        }
    };
    match std::fs::remove_file(slp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    sync_dir(dir);
    Ok(Compressed::Done { slp: original.len() as u64, slpz: kept as u64 })
}

/// Writes `bytes` to the new file `tmp`, flushed to disk, and checks what reads back.
fn write_verified(tmp: &Path, bytes: &[u8], verified: &dyn Fn(&[u8]) -> bool) -> io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    if !verified(&std::fs::read(tmp)?) {
        return Err(invalid("slpz verify: the decompressed copy differs from the .slp"));
    }
    Ok(())
}

/// A hidden temporary file beside `path` for a write ending in `suffix`.
fn tmp_beside(path: &Path, suffix: &str) -> io::Result<PathBuf> {
    let dir = path.parent().ok_or_else(|| io::Error::other("replay path has no directory"))?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("replay");
    let mut nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
    Ok(dir.join(format!(".{stem}-{}{suffix}", hex::encode(nonce))))
}

/// Writes a new upload's `.slp` at `slp` (its directory created if missing) through a hidden
/// temporary file, flushed to disk and renamed, so the name never shows a partial file, not even
/// after a crash.
pub fn write_slp(slp: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let dir = slp.parent().ok_or_else(|| io::Error::other("replay path has no directory"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = tmp_beside(slp, SLP_TMP_SUFFIX)?;
    let written = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, slp)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written?;
    sync_dir(dir);
    Ok(())
}

/// Flushes a directory's entries (best effort: not every platform opens directories).
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Compresses a just-stored upload on the blocking pool. A failure keeps the `.slp` (every read
/// path takes either) and is logged.
pub async fn compress_upload(slp: PathBuf) {
    let shown = slp.display().to_string();
    match tokio::task::spawn_blocking(move || compress(&slp)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => tracing::warn!(path = %detail(&shown), error = %e, "compressing a stored replay failed; the .slp is kept"),
        Err(e) => tracing::warn!(path = %detail(&shown), error = %e, "compressing a stored replay panicked; the .slp is kept"),
    }
}

/// One run of [`compress_batch`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Batch {
    /// `.slp` files now verified `.slpz`.
    pub compressed: u64,
    /// Their sizes before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// `.slp` files that could not be compressed (kept), relative to the root.
    pub failed: Vec<String>,
    /// Stale temporary files removed.
    pub removed_tmp: u64,
    /// Where the next batch starts (pass it as `after`), or `None` when this was the last.
    pub next: Option<String>,
}

/// Compresses up to `limit` of the `.slp` files under `root` whose path (relative, `/`
/// separated) sorts after `after`, in that order. Hidden files and directories (the upload
/// staging area, temporary files) are skipped; a temporary `.slpz` or `.slp` older than an hour is
/// removed.
pub fn compress_batch(root: &Path, after: Option<&str>, limit: usize) -> io::Result<Batch> {
    let mut batch = Batch::default();
    let mut found = Vec::new();
    walk(root, "", &mut found, &mut batch.removed_tmp)?;
    found.sort();
    let mut todo = found.into_iter().filter(|rel| after.is_none_or(|a| rel.as_str() > a)).peekable();
    let mut done = 0;
    while done < limit {
        let Some(rel) = todo.next() else { break };
        done += 1;
        match compress(&root.join(&rel)) {
            Ok(Compressed::Done { slp, slpz }) => {
                batch.compressed += 1;
                batch.bytes_before += slp;
                batch.bytes_after += slpz;
            }
            Ok(Compressed::Already | Compressed::Missing) => {}
            Err(e) => {
                tracing::warn!(path = %detail(&rel), error = %e, "compressing a stored replay failed; the .slp is kept");
                batch.failed.push(rel.clone());
            }
        }
        if done == limit && todo.peek().is_some() {
            batch.next = Some(rel);
        }
    }
    Ok(batch)
}

/// Collects the `.slp` files under `dir` (as paths relative to the walk's root, `prefix` being
/// `dir`'s) and removes stale temporary `.slpz` files. Only the root must be readable: an
/// unreadable subdirectory (e.g. `lost+found`) or entry is logged and skipped.
fn walk(dir: &Path, prefix: &str, found: &mut Vec<String>, removed_tmp: &mut u64) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound && prefix.is_empty() => return Ok(()),
        Err(e) if prefix.is_empty() => return Err(e),
        Err(e) => {
            tracing::warn!(path = %detail(prefix), error = %e, "replay directory unreadable; skipped");
            return Ok(());
        }
    };
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            tracing::warn!(dir = %detail(prefix), "a file name that is not UTF-8; skipped");
            continue;
        };
        let Ok(kind) = entry.file_type() else { continue };
        if name.starts_with('.') {
            let stale = kind.is_file()
                && (name.ends_with(TMP_SUFFIX) || name.ends_with(SLP_TMP_SUFFIX))
                && entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= STALE_TMP);
            if stale && std::fs::remove_file(entry.path()).is_ok() {
                *removed_tmp += 1;
            }
            continue;
        }
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if kind.is_dir() {
            walk(&entry.path(), &rel, found, removed_tmp)?;
        } else if kind.is_file() && name.ends_with(".slp") {
            found.push(rel);
        }
    }
    Ok(())
}

/// Files one `POST /v1/admin/replays/compress` takes by default, and at most.
pub const BATCH_DEFAULT: usize = 100;
pub const BATCH_MAX: usize = 1000;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct CompressReq {
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

/// `POST /v1/admin/replays/compress` (organiser; `autobracket admin replays compress`), body
/// `{"after"?, "limit"?}` (empty for the first batch): one [`compress_batch`] over the replay
/// directory → `{"compressed", "bytes_before", "bytes_after", "failed", "removed_tmp", "next"}`.
pub async fn compress_route(State(state): State<AppState>, to: To) -> Result<Json<Value>, ApiError> {
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_request", "after: at most 1024 characters; limit: 1 to 1000");
    let req: CompressReq = if to.body.is_empty() {
        CompressReq::default()
    } else {
        serde_json::from_slice(&to.body).map_err(|_| bad())?
    };
    let limit = req.limit.unwrap_or(BATCH_DEFAULT);
    if !(1..=BATCH_MAX).contains(&limit) || req.after.as_ref().is_some_and(|a| a.len() > 1024) {
        return Err(bad());
    }
    let root = state.cfg.replay_dir.clone();
    let after = req.after;
    let b = tokio::task::spawn_blocking(move || compress_batch(&root, after.as_deref(), limit))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    let out = json!({
        "compressed": b.compressed,
        "bytes_before": b.bytes_before,
        "bytes_after": b.bytes_after,
        "failed": b.failed,
        "removed_tmp": b.removed_tmp,
        "next": b.next,
    });
    if b.compressed > 0 || !b.failed.is_empty() {
        let mut conn = state.db.acquire().await?;
        audit::record(&mut conn, &Actor::Key(to.key), "replays.compress", None, Some(out.clone())).await?;
    }
    Ok(Json(out))
}
