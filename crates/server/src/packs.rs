//! Card packs: ladder accounts are granted packs of trading cards (`crate::cards`), open them on
//! `/packs` (or over the page they are on), and the cards go into their collection, the binder
//! on `/players`.
//!
//! Three kinds, each granted once per account and source (`pack_grants`' unique key), so every
//! grant job may run again and again:
//! - **event**: after a complete event, one per entrant whose player an account owns: the
//!   podium's cards (places 1-3) and the entrant's own card, of the season the event was in;
//! - **season**: when a season has ended, one per account rated that season: their final card
//!   (foil if earned) and the cards of the players they beat that season;
//! - **collection**: for each ISO week (Monday 00:00 UTC), one per account that finished a set
//!   that week: the cards of the players they played.
//!
//! A pack's contents are a snapshot taken at the grant (each card's account, season, rarity and
//! foil); the face is drawn when it is asked for (`/cards/{account}/{season}.png`). Opening a pack
//! marks it opened and adds its cards to the collection, once.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use crate::cards::{Deck, Rarity};
use crate::db::{begin_write, now_unix};
use crate::ladder::LadderConfig;
use crate::routes::ApiError;
use crate::state::AppState;

/// The most cards a pack holds (the pack opener's limit).
pub const MAX_CARDS: usize = 14;
/// How far back the grant jobs look: events that started, and seasons that ended, this long ago
/// at most (so a server that gains packs does not grant a pack for every old event).
pub const LOOKBACK_SECS: i64 = 14 * 86_400;
const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Event,
    Season,
    Collection,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Event => "event",
            Kind::Season => "season",
            Kind::Collection => "collection",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "event" => Some(Kind::Event),
            "season" => Some(Kind::Season),
            "collection" => Some(Kind::Collection),
            _ => None,
        }
    }
}

/// One card in a pack's snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub account: i64,
    pub season: i64,
    pub rarity: Rarity,
    pub foil: bool,
}

/// The Monday 00:00 UTC that starts the ISO week holding `t`.
pub fn week_start(t: i64) -> i64 {
    let day = t.div_euclid(DAY);
    // 1970-01-01 was a Thursday: day 0 is 3 days after a Monday.
    (day - (day + 3).rem_euclid(7)) * DAY
}

/// The season `t` falls in: the latest that started at or before it.
async fn season_at(conn: &mut SqliteConnection, t: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM ladder_seasons WHERE started_at <= ? ORDER BY started_at DESC, id DESC LIMIT 1")
        .bind(t)
        .fetch_optional(&mut *conn)
        .await
}

/// The snapshot of `accounts`' cards in `deck`, in order, at most [`MAX_CARDS`]; accounts with
/// no card that season are left out.
pub async fn snapshot(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    deck: &Deck,
    accounts: &[i64],
) -> Result<Vec<Slot>, ApiError> {
    let mut out = Vec::new();
    for &a in accounts {
        if out.len() >= MAX_CARDS {
            break;
        }
        if let Some(c) = deck.card(conn, cfg, a).await? {
            out.push(Slot { account: a, season: deck.season, rarity: c.rarity(), foil: c.foil });
        }
    }
    Ok(out)
}

/// Stores one grant unless the account already has that pack. Returns whether it was new. A
/// pack with no cards is not stored.
pub async fn grant(
    state: &AppState,
    account: i64,
    kind: Kind,
    source: i64,
    cards: &[Slot],
    now: i64,
) -> Result<bool, ApiError> {
    if cards.is_empty() {
        return Ok(false);
    }
    let json = serde_json::to_string(cards).map_err(ApiError::internal)?;
    let done = sqlx::query(
        "INSERT INTO pack_grants (account_id, kind, source_id, granted_at, contents_json)
         VALUES (?, ?, ?, ?, ?) ON CONFLICT (account_id, kind, source_id) DO NOTHING",
    )
    .bind(account)
    .bind(kind.as_str())
    .bind(source)
    .bind(now)
    .bind(json)
    .execute(&state.db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Accounts that already hold a `kind` pack from `source`.
async fn granted(conn: &mut SqliteConnection, kind: Kind, source: i64) -> Result<HashSet<i64>, sqlx::Error> {
    Ok(sqlx::query_scalar("SELECT account_id FROM pack_grants WHERE kind = ? AND source_id = ?")
        .bind(kind.as_str())
        .bind(source)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .collect())
}

/// Event packs for complete event `event`: one per entrant owned by an account. Returns how many
/// were new.
pub async fn grant_event(state: &AppState, event: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let ev = crate::results::load_events(&state.db).await?.into_iter().find(|e| e.summary.id == event);
    let Some(ev) = ev.filter(|e| e.summary.state == "complete") else { return Ok(0) };
    let mut conn = state.db.acquire().await?;
    let have = granted(&mut conn, Kind::Event, event).await?;
    let entrants: Vec<i64> = ev.accounts.iter().flatten().copied().filter(|a| !have.contains(a)).collect();
    if entrants.is_empty() {
        return Ok(0);
    }
    let start = ev.summary.starts_at.unwrap_or(ev.summary.created_at);
    let Some(season) = season_at(&mut conn, start).await? else { return Ok(0) };
    let Some(deck) = Deck::open(&state.db, &mut conn, cfg, season).await? else { return Ok(0) };
    let mut podium: Vec<(u32, i64)> = crate::results::placings(&ev)
        .into_iter()
        .filter(|p| p.place <= crate::ladder::finish::MEDAL_PLACES)
        .filter_map(|p| p.account_id.map(|a| (p.place, a)))
        .collect();
    podium.sort();
    let podium: Vec<i64> = podium.into_iter().map(|p| p.1).take(3).collect();
    let top = snapshot(&mut conn, cfg, &deck, &podium).await?;
    let mut n = 0;
    for a in entrants {
        let mut cards = top.clone();
        cards.extend(snapshot(&mut conn, cfg, &deck, &[a]).await?);
        if grant(state, a, Kind::Event, event, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// Season packs for ended season `season`: one per account rated that season. Returns how many
/// were new; none while the season is open.
pub async fn grant_season(state: &AppState, season: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let mut conn = state.db.acquire().await?;
    let ended: Option<Option<i64>> = sqlx::query_scalar("SELECT ended_at FROM ladder_seasons WHERE id = ?")
        .bind(season)
        .fetch_optional(&mut *conn)
        .await?;
    if !matches!(ended, Some(Some(_))) {
        return Ok(0);
    }
    let have = granted(&mut conn, Kind::Season, season).await?;
    let rated: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = ? ORDER BY account_id")
        .bind(season)
        .fetch_all(&mut *conn)
        .await?;
    let Some(deck) = Deck::open(&state.db, &mut conn, cfg, season).await? else { return Ok(0) };
    let mut n = 0;
    for a in rated.into_iter().filter(|a| !have.contains(a)) {
        // The players beaten, the most-beaten first.
        let beaten: Vec<i64> = sqlx::query_scalar(
            "SELECT CASE WHEN a = ?1 THEN b ELSE a END AS opp FROM ladder_sets
             WHERE season_id = ?2 AND state = 'done' AND winner = ?1 AND (a = ?1 OR b = ?1)
             GROUP BY opp ORDER BY COUNT(*) DESC, opp",
        )
        .bind(a)
        .bind(season)
        .fetch_all(&mut *conn)
        .await?;
        let mut accounts = vec![a];
        accounts.extend(beaten);
        let cards = snapshot(&mut conn, cfg, &deck, &accounts).await?;
        // No card of their own (anonymised): no pack.
        if cards.first().is_some_and(|c| c.account == a) && grant(state, a, Kind::Season, season, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// Collection packs for the ISO week starting `week` (a Monday 00:00 UTC, [`week_start`]): one
/// per account that finished a set that week, with the cards of the players they played (the
/// most-played first). Returns how many were new.
pub async fn grant_week(state: &AppState, week: i64, now: i64) -> Result<usize, ApiError> {
    let Some(cfg) = state.cfg.ladder.as_ref() else { return Ok(0) };
    let week = week_start(week);
    let mut conn = state.db.acquire().await?;
    let have = granted(&mut conn, Kind::Collection, week).await?;
    // (player, opponent, season, sets) for every finished set of the week.
    let rows: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT p, o, season_id, COUNT(*) FROM (
             SELECT a AS p, b AS o, season_id FROM ladder_sets WHERE state = 'done' AND ended_at >= ?1 AND ended_at < ?2
             UNION ALL
             SELECT b AS p, a AS o, season_id FROM ladder_sets WHERE state = 'done' AND ended_at >= ?1 AND ended_at < ?2)
         GROUP BY p, o, season_id ORDER BY p, COUNT(*) DESC, o",
    )
    .bind(week)
    .bind(week + WEEK)
    .fetch_all(&mut *conn)
    .await?;
    let mut decks: Vec<Deck> = Vec::new();
    let mut by_player: Vec<(i64, Vec<(i64, i64)>)> = Vec::new();
    for (p, o, season, _) in rows {
        match by_player.last_mut() {
            Some((q, v)) if *q == p => v.push((o, season)),
            _ => by_player.push((p, vec![(o, season)])),
        }
    }
    let mut n = 0;
    for (p, opps) in by_player.into_iter().filter(|(p, _)| !have.contains(p)) {
        let mut cards = Vec::new();
        let mut seen = HashSet::new();
        for (o, season) in opps {
            if cards.len() >= MAX_CARDS || !seen.insert(o) {
                continue;
            }
            if !decks.iter().any(|d| d.season == season) {
                if let Some(d) = Deck::open(&state.db, &mut conn, cfg, season).await? {
                    decks.push(d);
                }
            }
            let Some(deck) = decks.iter().find(|d| d.season == season) else { continue };
            cards.extend(snapshot(&mut conn, cfg, deck, &[o]).await?);
        }
        if grant(state, p, Kind::Collection, week, &cards, now).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// The grant jobs, run once a minute: event packs for events that finished in the last
/// [`LOOKBACK_SECS`], season packs for seasons that ended in it, and collection packs for the
/// last whole ISO week. Idempotent.
pub async fn tick(state: &AppState, now: i64) -> Result<usize, ApiError> {
    if state.cfg.ladder.is_none() {
        return Ok(0);
    }
    let since = now - LOOKBACK_SECS;
    let events: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM events WHERE state = 'complete' AND COALESCE(starts_at, created_at) >= ? ORDER BY id",
    )
    .bind(since)
    .fetch_all(&state.db)
    .await?;
    let mut n = 0;
    for e in events {
        n += grant_event(state, e, now).await?;
    }
    let seasons: Vec<i64> = sqlx::query_scalar("SELECT id FROM ladder_seasons WHERE ended_at >= ? ORDER BY id")
        .bind(since)
        .fetch_all(&state.db)
        .await?;
    for s in seasons {
        n += grant_season(state, s, now).await?;
    }
    n += grant_week(state, week_start(now) - WEEK, now).await?;
    Ok(n)
}

/// Spawns the once-a-minute grant job when `[ladder]` is configured.
pub fn start(state: &AppState) {
    if state.cfg.ladder.is_none() {
        return;
    }
    let st = state.clone();
    let job = tokio::spawn(async move {
        // The first run a minute after the start, then once a minute.
        let minute = std::time::Duration::from_secs(60);
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + minute, minute);
        loop {
            every.tick().await;
            match tick(&st, now_unix()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(packs = n, "card packs granted"),
                Err(e) => tracing::warn!(error = ?e, "card pack grants failed"),
            }
        }
    });
    state.tasks.add(job.abort_handle());
}

// ---- reading and opening ---------------------------------------------------------------------

/// One pack as its owner sees it.
#[derive(Clone, Debug, Serialize)]
pub struct Pack {
    pub id: i64,
    pub kind: Kind,
    pub source_id: i64,
    pub granted_at: i64,
    pub opened_at: Option<i64>,
    pub cards: Vec<Slot>,
}

type PackRow = (i64, String, i64, i64, Option<i64>, String);

fn pack_of(r: PackRow) -> Result<Pack, ApiError> {
    Ok(Pack {
        id: r.0,
        kind: Kind::parse(&r.1).ok_or_else(|| ApiError::internal(format_args!("pack {} kind {}", r.0, r.1)))?,
        source_id: r.2,
        granted_at: r.3,
        opened_at: r.4,
        cards: serde_json::from_str(&r.5).map_err(ApiError::internal)?,
    })
}

/// `account`'s unopened packs, oldest first.
pub async fn unopened(conn: &mut SqliteConnection, account: i64) -> Result<Vec<Pack>, ApiError> {
    let rows: Vec<PackRow> = sqlx::query_as(
        "SELECT id, kind, source_id, granted_at, opened_at, contents_json FROM pack_grants
         WHERE account_id = ? AND opened_at IS NULL ORDER BY granted_at, id",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter().map(pack_of).collect()
}

/// Pack `id` of `account` (another account's pack is not found).
pub async fn get(conn: &mut SqliteConnection, account: i64, id: i64) -> Result<Option<Pack>, ApiError> {
    let row: Option<PackRow> = sqlx::query_as(
        "SELECT id, kind, source_id, granted_at, opened_at, contents_json FROM pack_grants
         WHERE id = ? AND account_id = ?",
    )
    .bind(id)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(pack_of).transpose()
}

/// Opens `account`'s pack `id`: marks it opened and adds its cards to the collection, the first
/// time only. Returns the pack (`None`: no such pack of theirs).
pub async fn open(state: &AppState, account: i64, id: i64, now: i64) -> Result<Option<Pack>, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let done = sqlx::query("UPDATE pack_grants SET opened_at = ? WHERE id = ? AND account_id = ? AND opened_at IS NULL")
        .bind(now)
        .bind(id)
        .bind(account)
        .execute(&mut *tx)
        .await?;
    let Some(pack) = get(&mut tx, account, id).await? else { return Ok(None) };
    if done.rows_affected() == 1 {
        for c in &pack.cards {
            let rarity = serde_json::to_value(c.rarity).map_err(ApiError::internal)?;
            sqlx::query(
                "INSERT INTO card_collection (account_id, card_account, season_id, count, rarity, foil, first_at, last_at)
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?6)
                 ON CONFLICT (account_id, card_account, season_id) DO UPDATE SET
                     count = count + 1, last_at = ?6,
                     rarity = CASE WHEN instr('commonrareultrasecret', excluded.rarity) > instr('commonrareultrasecret', rarity)
                         THEN excluded.rarity ELSE rarity END,
                     foil = MAX(foil, excluded.foil)",
            )
            .bind(account)
            .bind(c.account)
            .bind(c.season)
            .bind(rarity.as_str().unwrap_or("common"))
            .bind(c.foil)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(Some(pack))
}

/// One card an account owns.
#[derive(Clone, Debug, Serialize)]
pub struct Owned {
    pub account: i64,
    pub season: i64,
    pub count: i64,
    pub rarity: String,
    pub foil: bool,
    pub first_at: i64,
}

/// `account`'s collection, newest first.
pub async fn collection(conn: &mut SqliteConnection, account: i64) -> Result<Vec<Owned>, ApiError> {
    let rows: Vec<(i64, i64, i64, String, bool, i64)> = sqlx::query_as(
        "SELECT card_account, season_id, count, rarity, foil, first_at FROM card_collection
         WHERE account_id = ? ORDER BY last_at DESC, season_id DESC, card_account",
    )
    .bind(account)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(a, s, count, rarity, foil, first_at)| Owned { account: a, season: s, count, rarity, foil, first_at })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_start_on_monday_utc() {
        // 2026-12-07 00:00 UTC is a Monday.
        let monday = 1_796_601_600;
        assert_eq!(week_start(monday), monday);
        assert_eq!(week_start(monday + 6 * DAY + 86_399), monday);
        assert_eq!(week_start(monday - 1), monday - WEEK);
    }
}
