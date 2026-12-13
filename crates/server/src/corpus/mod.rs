//! The replay collection (spec `docs/superpowers/specs/2026-12-12-connected-moments-design.md`,
//! "Upload pipeline", "Disk caps", "Abuse limits"): Moonwalk sends a game's identity key first
//! (`POST /v1/corpus/keys`), then only new games (`POST /v1/corpus/games`). Each is checked
//! against the shared filter ([`stats_engine::corpus`]), anonymised ([`anon`]), stored as slpz
//! ([`store`]) and the original dropped. Off unless `[corpus] dir` is set. A signed-in player
//! whose "Save my replays" is off (`accounts.save_replays = 0`) is refused; that one switch
//! covers every source, ladder and bracket replays too ([`allowed_accounts`]).

pub mod anon;
pub mod routes;
pub mod store;

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Deserialize;
use sqlx::SqliteConnection;

/// The `[corpus]` table.
#[derive(Deserialize, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct CorpusConfig {
    /// Where the anonymised games are stored. Absent: the collection is off (its routes 404).
    pub dir: Option<PathBuf>,
    /// The collection's cap; intake stops at 90% of it (owner: 40 GB before R2).
    pub cap_bytes: u64,
    /// Intake stops when the disk has less free than this (owner: 20 GB).
    pub min_free_bytes: u64,
    /// Tests only: the free space to assume instead of asking the disk.
    pub free_override: Option<u64>,
    /// Gecko code lists (SHA-256, lowercase hex) that still count as vanilla (the netplay
    /// lists). A game with any other list is refused.
    pub allowed_gecko: Vec<String>,
}

impl Default for CorpusConfig {
    fn default() -> Self {
        CorpusConfig {
            dir: None,
            cap_bytes: 40_000_000_000,
            min_free_bytes: 20_000_000_000,
            free_override: None,
            allowed_gecko: Vec::new(),
        }
    }
}

/// Body cap per game (a real game is well under).
pub const MAX_GAME_BYTES: usize = 8 * 1024 * 1024;
/// Keys per key check.
pub const MAX_KEYS: usize = 500;
/// Signed-out, per client address and UTC day: games and bytes.
pub const IP_GAMES_PER_DAY: u32 = 2_000;
pub const IP_BYTES_PER_DAY: u64 = 3_000_000_000;
/// Signed-out uploads in flight from one client address.
pub const IP_CONCURRENT: u32 = 20;
/// Signed-in, per account and UTC day.
pub const ACCOUNT_GAMES_PER_DAY: u32 = 10_000;
/// Key checks per client address per minute (separate from the uploads).
pub const KEY_CHECKS_PER_MINUTE: u32 = 60;

/// Who an upload counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Who {
    Ip(IpAddr),
    Account(i64),
}

#[derive(Default)]
struct Counters {
    /// `who -> (day, games, bytes)`.
    daily: HashMap<Who, (i64, u32, u64)>,
    /// Uploads in flight per address.
    inflight: HashMap<IpAddr, u32>,
    /// `address -> (minute, key checks)`.
    keys: HashMap<IpAddr, (i64, u32)>,
}

/// The collection: its store and its in-memory limits.
pub struct Corpus {
    pub cfg: CorpusConfig,
    pub store: store::Store,
    counters: Mutex<Counters>,
}

/// An upload in flight from one address; ends when dropped.
pub struct Inflight<'a> {
    corpus: &'a Corpus,
    ip: IpAddr,
}

impl Drop for Inflight<'_> {
    fn drop(&mut self) {
        let mut c = self.corpus.counters.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = c.inflight.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                c.inflight.remove(&self.ip);
            }
        }
    }
}

impl Corpus {
    /// The collection of `cfg`, or `None` when it is off.
    pub fn from_config(cfg: &CorpusConfig, db: sqlx::SqlitePool) -> Option<Corpus> {
        let dir = cfg.dir.clone()?;
        Some(Corpus { cfg: cfg.clone(), store: store::Store::new(cfg, dir, db), counters: Mutex::default() })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Counters> {
        self.counters.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One more key check from `ip` at unix second `now`; `false` past the limit.
    pub fn key_check(&self, ip: IpAddr, now: i64) -> bool {
        let mut c = self.lock();
        let e = c.keys.entry(ip).or_insert((now / 60, 0));
        if e.0 != now / 60 {
            *e = (now / 60, 0);
        }
        e.1 += 1;
        e.1 <= KEY_CHECKS_PER_MINUTE
    }

    /// Starts a signed-out upload from `ip`; `None` past [`IP_CONCURRENT`].
    pub fn start(&self, ip: IpAddr) -> Option<Inflight<'_>> {
        let mut c = self.lock();
        let n = c.inflight.entry(ip).or_insert(0);
        if *n >= IP_CONCURRENT {
            return None;
        }
        *n += 1;
        drop(c);
        Some(Inflight { corpus: self, ip })
    }

    /// Whether `who` may send one more game of `bytes` today (UTC day of `now`); counts it when
    /// it may.
    pub fn take(&self, who: Who, bytes: u64, now: i64) -> bool {
        let day = now.div_euclid(86_400);
        let mut c = self.lock();
        let e = c.daily.entry(who).or_insert((day, 0, 0));
        if e.0 != day {
            *e = (day, 0, 0);
        }
        let ok = match who {
            Who::Ip(_) => e.1 < IP_GAMES_PER_DAY && e.2.saturating_add(bytes) <= IP_BYTES_PER_DAY,
            Who::Account(_) => e.1 < ACCOUNT_GAMES_PER_DAY,
        };
        if ok {
            e.1 += 1;
            e.2 = e.2.saturating_add(bytes);
        }
        // Yesterday's entries go.
        if c.daily.len() > 10_000 {
            c.daily.retain(|_, v| v.0 == day);
        }
        ok
    }
}

/// Whether `account`'s "Save my replays" is on (an unknown account: on, the default).
pub async fn saves_replays(conn: &mut SqliteConnection, account: i64) -> Result<bool, sqlx::Error> {
    let v: Option<i64> =
        sqlx::query_scalar("SELECT save_replays FROM accounts WHERE id = ?").bind(account).fetch_optional(conn).await?;
    Ok(v.is_none_or(|v| v != 0))
}

/// Of `accounts`, those whose replays may be used to improve rankings ("Save my replays" on).
/// A game of two players needs both: any ladder or bracket export to the collection keeps a
/// game only when both its accounts are in this set.
pub async fn allowed_accounts(conn: &mut SqliteConnection, accounts: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_string(accounts).expect("ids serialise");
    sqlx::query_scalar(
        "SELECT id FROM accounts WHERE id IN (SELECT value FROM json_each(?)) AND save_replays = 1 ORDER BY id",
    )
    .bind(ids)
    .fetch_all(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn corpus() -> (tempfile::TempDir, Corpus) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join("a.sqlite")).await.unwrap();
        let cfg = CorpusConfig { dir: Some(dir.path().join("c")), ..CorpusConfig::default() };
        let c = Corpus::from_config(&cfg, db).unwrap();
        (dir, c)
    }

    #[tokio::test]
    async fn signed_out_daily_games_cap() {
        let (_d, c) = corpus().await;
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let day = 20_000 * 86_400;
        for _ in 0..IP_GAMES_PER_DAY {
            assert!(c.take(Who::Ip(ip), 1_000, day));
        }
        assert!(!c.take(Who::Ip(ip), 1_000, day + 10));
        // Another address, an account, and the next day are counted apart.
        assert!(c.take(Who::Ip("203.0.113.8".parse().unwrap()), 1_000, day));
        assert!(c.take(Who::Account(1), 1_000, day));
        assert!(c.take(Who::Ip(ip), 1_000, day + 86_400));
        // The byte cap.
        let other: IpAddr = "198.51.100.1".parse().unwrap();
        assert!(c.take(Who::Ip(other), IP_BYTES_PER_DAY, day));
        assert!(!c.take(Who::Ip(other), 1, day));
        // Signed in: 10,000 a day.
        for _ in 1..ACCOUNT_GAMES_PER_DAY {
            assert!(c.take(Who::Account(1), 0, day));
        }
        assert!(!c.take(Who::Account(1), 0, day));
    }

    #[tokio::test]
    async fn concurrency_and_key_checks_are_limited() {
        let (_d, c) = corpus().await;
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let held: Vec<_> = (0..IP_CONCURRENT).map(|_| c.start(ip).unwrap()).collect();
        assert!(c.start(ip).is_none());
        drop(held);
        assert!(c.start(ip).is_some());
        for _ in 0..KEY_CHECKS_PER_MINUTE {
            assert!(c.key_check(ip, 600));
        }
        assert!(!c.key_check(ip, 659));
        assert!(c.key_check(ip, 660));
    }

    #[tokio::test]
    async fn allowed_accounts_need_save_replays_on() {
        let (_d, c) = corpus().await;
        let db = c.store.db();
        for (sub, on) in [("a", 1), ("b", 0), ("c", 1)] {
            sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at, save_replays) VALUES (?, 1, 1, ?)")
                .bind(sub)
                .bind(on)
                .execute(db)
                .await
                .unwrap();
        }
        let mut conn = db.acquire().await.unwrap();
        assert_eq!(allowed_accounts(&mut conn, &[1, 2, 3, 99]).await.unwrap(), [1, 3]);
        assert!(saves_replays(&mut conn, 1).await.unwrap());
        assert!(!saves_replays(&mut conn, 2).await.unwrap());
        assert!(saves_replays(&mut conn, 99).await.unwrap(), "unknown: the default");
        // A new account starts with it on.
        sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES ('d', 1, 1)").execute(db).await.unwrap();
        assert!(saves_replays(&mut conn, 4).await.unwrap());
    }
}
