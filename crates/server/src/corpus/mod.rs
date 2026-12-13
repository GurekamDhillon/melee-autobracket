//! The replay collection (spec `docs/superpowers/specs/2026-12-12-connected-moments-design.md`,
//! "Upload pipeline", "Disk caps", "Abuse limits"): Moonwalk sends a game's identity key first
//! (`POST /v1/corpus/keys`), then only new games (`POST /v1/corpus/games`). Each is checked
//! against the shared filter ([`stats_engine::corpus`]), anonymised ([`anon`]), stored as slpz
//! ([`store`]) and the original dropped. Off unless `[corpus] dir` is set. A signed-in player
//! whose "Save my replays" is off (`accounts.save_replays = 0`) is refused; that one switch
//! covers every source, ladder and bracket replays too, and either player's opt-out keeps the
//! game out ([`any_opted_out`]).

pub mod anon;
pub mod routes;
pub mod store;

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Deserialize;
use sqlx::SqliteConnection;

/// A secret from the config: never printed (its `Debug` is a placeholder).
#[derive(Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The shortest `key_secret` accepted.
pub const MIN_SECRET_LEN: usize = 32;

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
    /// The server secret (at least [`MIN_SECRET_LEN`] characters) the stored keys and file names
    /// are made with: HMAC-SHA256 of the client's identity key, so the stored names cannot be
    /// matched against a guessed seed and connect codes (review M4). Without it the collection
    /// stays off. Never logged.
    pub key_secret: Option<Secret>,
    /// Signed-in bytes per account and UTC day (default [`ACCOUNT_BYTES_PER_DAY`], 500 MB).
    pub daily_bytes_per_account: u64,
}

impl Default for CorpusConfig {
    fn default() -> Self {
        CorpusConfig {
            dir: None,
            cap_bytes: 40_000_000_000,
            min_free_bytes: 20_000_000_000,
            free_override: None,
            allowed_gecko: Vec::new(),
            key_secret: None,
            daily_bytes_per_account: ACCOUNT_BYTES_PER_DAY,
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
/// Signed-in, per account and UTC day: games and bytes.
pub const ACCOUNT_GAMES_PER_DAY: u32 = 10_000;
/// The default of `[corpus] daily_bytes_per_account` (stored files are compressed; a game is a
/// few MB raw).
pub const ACCOUNT_BYTES_PER_DAY: u64 = 500_000_000;
/// Signed-in uploads in flight from one account (review M5).
pub const ACCOUNT_CONCURRENT: u32 = 4;
/// Uploads parsed, checked and compressed at once, server-wide (the blocking step; review M5).
pub const BLOCKING_PERMITS: usize = 4;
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
    /// Uploads in flight per address or account.
    inflight: HashMap<Who, u32>,
    /// `address -> (minute, key checks)`.
    keys: HashMap<IpAddr, (i64, u32)>,
}

/// The collection: its store and its in-memory limits.
pub struct Corpus {
    pub cfg: CorpusConfig,
    pub store: store::Store,
    counters: Mutex<Counters>,
    /// The blocking step's permits ([`BLOCKING_PERMITS`]).
    pub blocking: tokio::sync::Semaphore,
}

/// An upload in flight from one address or account; ends when dropped.
pub struct Inflight<'a> {
    corpus: &'a Corpus,
    who: Who,
}

impl Drop for Inflight<'_> {
    fn drop(&mut self) {
        let mut c = self.corpus.counters.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = c.inflight.get_mut(&self.who) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                c.inflight.remove(&self.who);
            }
        }
    }
}

impl Corpus {
    /// The collection of `cfg`, or `None` when it is off.
    pub fn from_config(cfg: &CorpusConfig, db: sqlx::SqlitePool) -> Option<Corpus> {
        let dir = cfg.dir.clone()?;
        let Some(secret) = cfg.key_secret.as_ref().filter(|s| s.0.len() >= MIN_SECRET_LEN) else {
            tracing::warn!("[corpus] dir is set but key_secret is missing or short: the replay collection stays off");
            return None;
        };
        let store = store::Store::new(cfg, dir, db, secret.0.as_bytes());
        Some(Corpus { cfg: cfg.clone(), store, counters: Mutex::default(), blocking: tokio::sync::Semaphore::new(BLOCKING_PERMITS) })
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

    /// Starts an upload from `who`; `None` past [`IP_CONCURRENT`] or [`ACCOUNT_CONCURRENT`].
    pub fn start(&self, who: Who) -> Option<Inflight<'_>> {
        let cap = match who {
            Who::Ip(_) => IP_CONCURRENT,
            Who::Account(_) => ACCOUNT_CONCURRENT,
        };
        let mut c = self.lock();
        let n = c.inflight.entry(who).or_insert(0);
        if *n >= cap {
            return None;
        }
        *n += 1;
        drop(c);
        Some(Inflight { corpus: self, who })
    }

    /// Whether `who` has room left today for one more game, before its body is read (the byte
    /// count is checked by [`Self::take`] once it is known).
    pub fn may_take(&self, who: Who, now: i64) -> bool {
        let day = now.div_euclid(86_400);
        let c = self.lock();
        match c.daily.get(&who) {
            Some(&(d, games, bytes)) if d == day => match who {
                Who::Ip(_) => games < IP_GAMES_PER_DAY && bytes < IP_BYTES_PER_DAY,
                Who::Account(_) => games < ACCOUNT_GAMES_PER_DAY && bytes < self.cfg.daily_bytes_per_account,
            },
            _ => true,
        }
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
            Who::Account(_) => e.1 < ACCOUNT_GAMES_PER_DAY && e.2.saturating_add(bytes) <= self.cfg.daily_bytes_per_account,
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

/// Rated players a season needs before its bands are used (each band then holds a dozen or
/// more): below it every upload is `unknown`, so a band cannot point at one player (review L2).
pub const BAND_MIN_POPULATION: i64 = 50;

/// The uploader's skill band in their latest rated season: its quartile by rating, named
/// `low`, `mid`, `high` or `top`; `unknown` when unrated or the season has fewer than
/// [`BAND_MIN_POPULATION`] rated players. No number is written (review L2).
pub async fn skill_band(conn: &mut SqliteConnection, account: i64) -> Result<String, sqlx::Error> {
    let mine: Option<(i64, f64)> = sqlx::query_as(
        "SELECT season_id, rating FROM ladder_ratings WHERE account_id = ? ORDER BY season_id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((season, rating)) = mine.filter(|m| m.1.is_finite()) else { return Ok("unknown".into()) };
    let (all, below): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(rating < ?), 0) FROM ladder_ratings WHERE season_id = ?",
    )
    .bind(rating)
    .bind(season)
    .fetch_one(&mut *conn)
    .await?;
    if all < BAND_MIN_POPULATION {
        return Ok("unknown".into());
    }
    let q = below as f64 / all as f64;
    Ok(match q {
        q if q < 0.25 => "low",
        q if q < 0.5 => "mid",
        q if q < 0.75 => "high",
        _ => "top",
    }
    .into())
}

/// The players' connect codes in `f` (Game Start's, then the metadata's), normalised, deduped.
pub fn game_codes(f: &replay::ReplayFacts) -> Vec<String> {
    let mut codes: Vec<String> = f
        .online
        .iter()
        .map(|o| o.code.as_str())
        .chain(f.codes.iter().map(|(_, c)| c.as_str()))
        .filter_map(replay::normalize_code)
        .collect();
    codes.sort();
    codes.dedup();
    codes
}

/// Whether any account holding one of `codes` (its own connect code, or its ladder link) has
/// "Save my replays" off. A game of two players is kept only when neither has opted out,
/// whoever sends it, signed in or not (review H1).
pub async fn any_opted_out(conn: &mut SqliteConnection, codes: &[String]) -> Result<bool, sqlx::Error> {
    if codes.is_empty() {
        return Ok(false);
    }
    let list = serde_json::to_string(codes).expect("codes serialise");
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM accounts a
          WHERE a.save_replays = 0
            AND (a.connect_code IN (SELECT value FROM json_each(?1))
                 OR a.id IN (SELECT account_id FROM ladder_links WHERE code IN (SELECT value FROM json_each(?1))))",
    )
    .bind(list)
    .fetch_one(conn)
    .await?;
    Ok(n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn corpus() -> (tempfile::TempDir, Corpus) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join("a.sqlite")).await.unwrap();
        let cfg = CorpusConfig {
            dir: Some(dir.path().join("c")),
            key_secret: Some(Secret("test-corpus-secret-test-corpus-secret".into())),
            ..CorpusConfig::default()
        };
        let c = Corpus::from_config(&cfg, db).unwrap();
        (dir, c)
    }

    #[tokio::test]
    async fn off_without_a_secret_and_the_secret_is_not_printed() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::open(&dir.path().join("a.sqlite")).await.unwrap();
        let mut cfg = CorpusConfig { dir: Some(dir.path().join("c")), ..CorpusConfig::default() };
        assert!(Corpus::from_config(&cfg, db.clone()).is_none());
        cfg.key_secret = Some(Secret("short".into()));
        assert!(Corpus::from_config(&cfg, db.clone()).is_none());
        cfg.key_secret = Some(Secret("x".repeat(MIN_SECRET_LEN)));
        assert!(Corpus::from_config(&cfg, db).is_some());
        assert!(!format!("{cfg:?}").contains("xxxx"));
    }

    #[tokio::test]
    async fn skill_bands_need_a_population() {
        let (_d, c) = corpus().await;
        let db = c.store.db();
        let rate = |id: i64, r: f64| {
            sqlx::query("INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, rated_at) VALUES (?, 1, ?, 50, 0.06, 1)")
                .bind(id)
                .bind(r)
                .execute(db)
        };
        let mut conn = db.acquire().await.unwrap();
        assert_eq!(skill_band(&mut conn, 1).await.unwrap(), "unknown", "unrated");
        for id in 1..BAND_MIN_POPULATION {
            rate(id, 1000.0 + id as f64).await.unwrap();
        }
        assert_eq!(skill_band(&mut conn, 49).await.unwrap(), "unknown", "49 players: too few");
        for id in BAND_MIN_POPULATION..=100 {
            rate(id, 1000.0 + id as f64).await.unwrap();
        }
        assert_eq!(skill_band(&mut conn, 1).await.unwrap(), "low");
        assert_eq!(skill_band(&mut conn, 30).await.unwrap(), "mid");
        assert_eq!(skill_band(&mut conn, 60).await.unwrap(), "high");
        assert_eq!(skill_band(&mut conn, 100).await.unwrap(), "top");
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
        // Signed in: 10,000 a day, and a byte cap (review M5); the pre-body check agrees.
        for _ in 1..ACCOUNT_GAMES_PER_DAY {
            assert!(c.take(Who::Account(1), 0, day));
        }
        assert!(!c.may_take(Who::Account(1), day));
        assert!(!c.take(Who::Account(1), 0, day));
        assert!(c.may_take(Who::Account(2), day));
        assert_eq!(c.cfg.daily_bytes_per_account, 500_000_000, "the default");
        assert!(c.take(Who::Account(2), ACCOUNT_BYTES_PER_DAY, day));
        assert!(!c.may_take(Who::Account(2), day));
        assert!(!c.take(Who::Account(2), 1, day));
        assert!(!c.may_take(Who::Ip(other), day), "the address cap, before a body is read");
        assert!(c.may_take(Who::Ip(ip), day + 86_400 * 2));
    }

    #[tokio::test]
    async fn concurrency_and_key_checks_are_limited() {
        let (_d, c) = corpus().await;
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let held: Vec<_> = (0..IP_CONCURRENT).map(|_| c.start(Who::Ip(ip)).unwrap()).collect();
        assert!(c.start(Who::Ip(ip)).is_none());
        drop(held);
        assert!(c.start(Who::Ip(ip)).is_some());
        // An account: four at once (review M5), apart from the addresses.
        let held: Vec<_> = (0..ACCOUNT_CONCURRENT).map(|_| c.start(Who::Account(1)).unwrap()).collect();
        assert!(c.start(Who::Account(1)).is_none());
        assert!(c.start(Who::Account(2)).is_some());
        drop(held);
        assert!(c.start(Who::Account(1)).is_some());
        for _ in 0..KEY_CHECKS_PER_MINUTE {
            assert!(c.key_check(ip, 600));
        }
        assert!(!c.key_check(ip, 659));
        assert!(c.key_check(ip, 660));
    }

    #[tokio::test]
    async fn either_players_opt_out_counts() {
        let (_d, c) = corpus().await;
        let db = c.store.db();
        for (sub, code, on) in [("a", "AAA#1", 1), ("b", "BBB#2", 0), ("c", "", 1)] {
            sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at, save_replays, connect_code) VALUES (?, 1, 1, ?, NULLIF(?, ''))")
                .bind(sub)
                .bind(on)
                .bind(code)
                .execute(db)
                .await
                .unwrap();
        }
        // Account 3 is opted out through its ladder link only.
        sqlx::query("UPDATE accounts SET save_replays = 0 WHERE id = 3").execute(db).await.unwrap();
        sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (3, 'CCC#3', 1)").execute(db).await.unwrap();
        let mut conn = db.acquire().await.unwrap();
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!any_opted_out(&mut conn, &v(&["AAA#1", "ZZZ#9"])).await.unwrap());
        assert!(any_opted_out(&mut conn, &v(&["AAA#1", "BBB#2"])).await.unwrap(), "the opponent opted out");
        assert!(any_opted_out(&mut conn, &v(&["CCC#3"])).await.unwrap(), "by ladder link");
        assert!(!any_opted_out(&mut conn, &[]).await.unwrap());
        assert!(saves_replays(&mut conn, 1).await.unwrap());
        assert!(!saves_replays(&mut conn, 2).await.unwrap());
        assert!(saves_replays(&mut conn, 99).await.unwrap(), "unknown: the default");
        // A new account starts with it on.
        sqlx::query("INSERT INTO accounts (sub, created_at, last_seen_at) VALUES ('d', 1, 1)").execute(db).await.unwrap();
        assert!(saves_replays(&mut conn, 4).await.unwrap());
    }
}
