//! The replay collection's store (spec "Disk caps"): anonymised games as slpz files under
//! `[corpus] dir`, one row per identity key in `corpus_games`, and `(account, key)` rows in
//! `corpus_owners` for signed-in uploads (so they can be deleted on request). Intake stops at
//! 90% of `cap_bytes`, or when the disk has less than `min_free_bytes` free. Nothing stored is
//! ever deleted to make room.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use sqlx::SqlitePool;

use super::CorpusConfig;

/// Makes each temporary file name unique within the process.
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long a free-disk reading is trusted.
const FREE_TTL: Duration = Duration::from_secs(30);

pub struct Store {
    dir: PathBuf,
    cap_bytes: u64,
    min_free_bytes: u64,
    free_override: Option<u64>,
    db: SqlitePool,
    free_cache: Mutex<Option<(Instant, Option<u64>)>>,
}

/// Free bytes on the filesystem holding `dir`, from `df -Pk` (POSIX output); `None` when it
/// cannot be read (intake then counts as full: the safe direction).
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let out = std::process::Command::new("df").arg("-Pk").arg(dir).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.lines().nth(1)?;
    let kb: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    kb.checked_mul(1024)
}

impl Store {
    pub fn new(cfg: &CorpusConfig, dir: PathBuf, db: SqlitePool) -> Store {
        Store {
            dir,
            cap_bytes: cfg.cap_bytes,
            min_free_bytes: cfg.min_free_bytes,
            free_override: cfg.free_override,
            db,
            free_cache: Mutex::new(None),
        }
    }

    fn free(&self) -> Option<u64> {
        if let Some(f) = self.free_override {
            return Some(f);
        }
        let mut c = self.free_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, v)) = *c {
            if at.elapsed() < FREE_TTL {
                return v;
            }
        }
        let v = free_bytes(&self.dir);
        *c = Some((Instant::now(), v));
        v
    }

    /// The stored bytes in all.
    pub async fn used(&self) -> Result<u64, sqlx::Error> {
        let n: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(bytes), 0) FROM corpus_games").fetch_one(&self.db).await?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Whether intake stops: at 90% of the cap, or under the free-disk floor (or the free space
    /// cannot be read).
    pub async fn full(&self) -> Result<bool, sqlx::Error> {
        if self.free().is_none_or(|f| f < self.min_free_bytes) {
            return Ok(true);
        }
        Ok(self.used().await?.saturating_mul(10) >= self.cap_bytes.saturating_mul(9))
    }

    /// Which of `keys` are stored.
    pub async fn has(&self, keys: &[String]) -> Result<Vec<String>, sqlx::Error> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let list = serde_json::to_string(keys).expect("keys serialise");
        sqlx::query_scalar(
            "SELECT key FROM corpus_games WHERE key IN (SELECT value FROM json_each(?)) ORDER BY key",
        )
        .bind(list)
        .fetch_all(&self.db)
        .await
    }

    fn path_of(&self, key: &str) -> PathBuf {
        self.dir.join(&key[..2]).join(format!("{key}.slpz"))
    }

    /// Stores `slpz` under `key` (64 lowercase hex) unless it is there already, and records
    /// `owner` either way. Returns whether the game is new. The row is claimed first (an
    /// INSERT), and only the upload that claimed it writes the file, to a temporary name of its
    /// own, then renamed: two uploads of one game never write the same file (review M2). A
    /// write that fails gives the claim back.
    pub async fn put(&self, key: &str, slpz: &[u8], bucket: &str, owner: Option<i64>, now: i64) -> anyhow::Result<bool> {
        anyhow::ensure!(key.len() == 64 && key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "bad key");
        let claimed = sqlx::query(
            "INSERT INTO corpus_games (key, bytes, bucket, stored_at) VALUES (?, ?, ?, ?) ON CONFLICT (key) DO NOTHING",
        )
        .bind(key)
        .bind(i64::try_from(slpz.len()).unwrap_or(i64::MAX))
        .bind(bucket)
        .bind(now)
        .execute(&self.db)
        .await?
        .rows_affected()
            == 1;
        if claimed {
            let path = self.path_of(key);
            let n = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = path.with_extension(format!("tmp{}-{n}", std::process::id()));
            let wrote: std::io::Result<()> = async {
                tokio::fs::create_dir_all(path.parent().expect("parent")).await?;
                tokio::fs::write(&tmp, slpz).await?;
                tokio::fs::rename(&tmp, &path).await
            }
            .await;
            if let Err(e) = wrote {
                let _ = tokio::fs::remove_file(&tmp).await;
                sqlx::query("DELETE FROM corpus_games WHERE key = ?").bind(key).execute(&self.db).await?;
                return Err(e.into());
            }
        }
        if let Some(a) = owner {
            sqlx::query("INSERT INTO corpus_owners (account_id, key) VALUES (?, ?) ON CONFLICT DO NOTHING")
                .bind(a)
                .bind(key)
                .execute(&self.db)
                .await?;
        }
        Ok(claimed)
    }

    /// The database the store writes to.
    pub fn db(&self) -> &SqlitePool {
        &self.db
    }

    /// The stored file of `key`, for tests and the offline training export.
    pub async fn read(&self, key: &str) -> std::io::Result<Vec<u8>> {
        tokio::fs::read(self.path_of(key)).await
    }
}

/// `slp` as slpz.
pub fn to_slpz(slp: &[u8]) -> Result<Vec<u8>, String> {
    let mut c = slpz::Compressor::new(3).ok_or("slpz: no compressor")?;
    slpz::compress(&mut c, slp).map_err(|e| format!("slpz: {e:?}"))
}

/// slpz back to `slp`.
pub fn from_slpz(z: &[u8]) -> Result<Vec<u8>, String> {
    let mut d = slpz::Decompressor::new().ok_or("slpz: no decompressor")?;
    slpz::decompress(&mut d, z).map_err(|e| format!("slpz: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn store(cap: u64, free: u64) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join("a.sqlite")).await.unwrap();
        let cfg = CorpusConfig { cap_bytes: cap, min_free_bytes: 1_000, free_override: Some(free), ..CorpusConfig::default() };
        let s = Store::new(&cfg, dir.path().join("corpus"), db);
        (dir, s)
    }

    fn key(n: u8) -> String {
        format!("{n:02x}").repeat(32)
    }

    #[tokio::test]
    async fn full_at_ninety_percent_of_cap() {
        let (_d, s) = store(1_000, u64::MAX).await;
        assert!(!s.full().await.unwrap());
        assert!(s.put(&key(1), &[0; 899], "unknown", None, 1).await.unwrap());
        assert!(!s.full().await.unwrap());
        assert!(s.put(&key(2), &[0; 1], "unknown", None, 1).await.unwrap());
        assert!(s.full().await.unwrap(), "900 of 1000 is 90%");
        // Full never deletes anything.
        assert_eq!(s.has(&[key(1), key(2)]).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn full_when_below_free_floor() {
        let (_d, s) = store(u64::MAX, 999).await;
        assert!(s.full().await.unwrap());
        let (_d, s) = store(u64::MAX, 1_000).await;
        assert!(!s.full().await.unwrap());
    }

    #[tokio::test]
    async fn put_is_idempotent() {
        let (_d, s) = store(u64::MAX, u64::MAX).await;
        assert!(s.put(&key(3), b"one", "gold", Some(7), 1).await.unwrap());
        assert!(!s.put(&key(3), b"two!", "gold", Some(8), 2).await.unwrap());
        assert_eq!(s.read(&key(3)).await.unwrap(), b"one", "the first copy stays");
        assert_eq!(s.used().await.unwrap(), 3);
        let owners: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM corpus_owners ORDER BY account_id")
            .fetch_all(&s.db)
            .await
            .unwrap();
        assert_eq!(owners, [7, 8], "both uploaders may ask for deletion");
        assert!(s.put("nothex", b"x", "gold", None, 1).await.is_err());
        assert_eq!(s.has(&[]).await.unwrap(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn concurrent_puts_of_one_key_write_one_file() {
        let (_d, s) = store(u64::MAX, u64::MAX).await;
        let k = key(5);
        let bodies: Vec<Vec<u8>> = (0..16u8).map(|i| vec![i; 1_000 + usize::from(i)]).collect();
        let puts = bodies.iter().enumerate().map(|(i, b)| s.put(&k, b, "unknown", Some(i as i64 + 1), 1));
        let new: Vec<bool> = futures_util::future::join_all(puts).await.into_iter().map(Result::unwrap).collect();
        assert_eq!(new.iter().filter(|&&n| n).count(), 1, "one claim");
        let file = s.read(&k).await.unwrap();
        assert_eq!(i64::try_from(file.len()).unwrap(), i64::try_from(s.used().await.unwrap()).unwrap(), "the file is the claimed row's");
        assert!(file.iter().all(|&b| b == file[0]), "one upload's bytes, not a mix");
        let names: Vec<String> = std::fs::read_dir(s.path_of(&k).parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [format!("{k}.slpz")], "no temporary files left");
        let owners: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM corpus_owners").fetch_one(&s.db).await.unwrap();
        assert_eq!(owners, 16);
    }

    #[tokio::test]
    async fn a_failed_write_gives_the_claim_back() {
        let (d, s) = store(u64::MAX, u64::MAX).await;
        // A file where the key's directory should be: the write fails.
        std::fs::create_dir_all(d.path().join("corpus")).unwrap();
        std::fs::write(d.path().join("corpus").join("06"), b"in the way").unwrap();
        assert!(s.put(&key(6), b"x", "unknown", None, 1).await.is_err());
        assert!(s.has(&[key(6)]).await.unwrap().is_empty(), "no row without its file");
    }

    #[tokio::test]
    async fn stored_file_is_slpz_and_decompresses() {
        let (_d, s) = store(u64::MAX, u64::MAX).await;
        let slp = replay::testkit::punish_game(&[], 600);
        let z = to_slpz(&slp).unwrap();
        assert!(z.len() < slp.len());
        s.put(&key(4), &z, "unknown", None, 1).await.unwrap();
        let back = from_slpz(&s.read(&key(4)).await.unwrap()).unwrap();
        assert_eq!(back, slp);
        assert!(from_slpz(b"not slpz").is_err());
    }
}
