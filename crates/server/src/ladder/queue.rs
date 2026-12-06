//! The quick queue: join, leave, status, pairing by rating with a widening window, and the
//! per-second tick (pairing, no-shows, abandoned sets, one-sided games).

use serde::Serialize;

use super::{current_season, rating, LadderConfig};
use crate::db::begin_write;
use crate::state::AppState;

/// Why a join was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotMember,
    NoCode,
    InSet(i64),
    Cooldown { until: i64 },
}

impl Refusal {
    /// The stable code a page maps to its own label.
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::NotMember => "not_member",
            Refusal::NoCode => "no_code",
            Refusal::InSet(_) => "in_set",
            Refusal::Cooldown { .. } => "cooldown",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Refusal::NotMember => "the ladder is for members of its Discord server".into(),
            Refusal::NoCode => "link your Slippi connect code first".into(),
            Refusal::InSet(id) => format!("you are in set {id}"),
            Refusal::Cooldown { until } => {
                format!("you cannot queue until {until} (missed set)")
            }
        }
    }
}

/// What the queue page shows.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Status {
    Idle,
    Queued {
        joined_at: i64,
        /// The current rating window (points either side).
        window: f64,
    },
    /// Paired: play the opponent on Slippi Direct by connect code, broadcasting to the ladder.
    Matched {
        set_id: i64,
        opponent: String,
        opponent_code: String,
        best_of: u8,
        /// `[me, opponent]`.
        wins: [i64; 2],
        /// The opponent's `[character, costume]` (external id) this season, if any game counted.
        opponent_main: Option<[i64; 2]>,
        /// The rules a game must follow to count: what a client sets up on its own.
        ruleset: Ruleset,
    },
    Cooldown {
        until: i64,
    },
}

/// The ruleset of the ladder's sets (`[ladder]`): best of, stocks, timer, legal stages
/// (external stage ids).
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Ruleset {
    pub best_of: u8,
    pub stocks: u8,
    pub timer_secs: u32,
    pub legal_stages: Vec<u16>,
}

impl Ruleset {
    pub fn of(cfg: &LadderConfig) -> Self {
        Ruleset {
            best_of: cfg.best_of,
            stocks: cfg.stocks,
            timer_secs: cfg.timer_secs,
            legal_stages: cfg.legal_stages.clone(),
        }
    }
}

pub fn window(cfg: &LadderConfig, waited: i64) -> f64 {
    (cfg.window_base + cfg.window_per_sec * waited.max(0) as f64).min(cfg.window_max)
}

pub async fn join(state: &AppState, account: i64, now: i64) -> Result<Result<(), Refusal>, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder routes only exist with [ladder]");
    let mut tx = begin_write(&state.db).await?;
    if !super::members::is_member(&mut tx, cfg.members_only, account).await? {
        return Ok(Err(Refusal::NotMember));
    }
    let code: Option<String> = sqlx::query_scalar("SELECT code FROM ladder_links WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
    if code.is_none() {
        return Ok(Err(Refusal::NoCode));
    }
    if let Some(id) = active_set(&mut tx, account).await? {
        return Ok(Err(Refusal::InSet(id)));
    }
    let until: Option<i64> = sqlx::query_scalar(
        "SELECT until FROM ladder_cooldowns WHERE account_id = ? AND until > ?",
    )
    .bind(account)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(until) = until {
        return Ok(Err(Refusal::Cooldown { until }));
    }
    sqlx::query("INSERT OR IGNORE INTO ladder_queue (account_id, joined_at) VALUES (?, ?)")
        .bind(account)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

pub async fn leave(state: &AppState, account: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM ladder_queue WHERE account_id = ?")
        .bind(account)
        .execute(&state.db)
        .await?;
    Ok(())
}

async fn active_set(conn: &mut sqlx::SqliteConnection, account: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state IN ('active', 'disputed') AND (a = ? OR b = ?)
         ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .bind(account)
    .fetch_optional(conn)
    .await
}

pub async fn status(state: &AppState, account: i64, now: i64) -> Result<Status, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder on");
    let mut conn = state.db.acquire().await?;
    let set: Option<(i64, i64, i64, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, best_of, wins_a, wins_b FROM ladder_sets
         WHERE state IN ('active', 'disputed') AND (a = ? OR b = ?) ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((id, a, b, code_a, code_b, best_of, wa, wb)) = set {
        let (opp, opp_code, wins) = if a == account {
            (b, code_b, [wa, wb])
        } else {
            (a, code_a, [wb, wa])
        };
        let season: i64 = sqlx::query_scalar("SELECT season_id FROM ladder_sets WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
        let opponent_main = super::mains(&mut conn, super::MainsOf::Season(season))
            .await?
            .get(&(0, opp))
            .map(|m| [m.0, m.1]);
        return Ok(Status::Matched {
            opponent_main,
            set_id: id,
            opponent: super::display_name(&mut conn, opp).await?,
            opponent_code: opp_code,
            best_of: u8::try_from(best_of).unwrap_or(3),
            wins,
            ruleset: Ruleset {
                best_of: u8::try_from(best_of).unwrap_or(cfg.best_of),
                ..Ruleset::of(cfg)
            },
        });
    }
    let joined: Option<i64> = sqlx::query_scalar("SELECT joined_at FROM ladder_queue WHERE account_id = ?")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(joined_at) = joined {
        return Ok(Status::Queued {
            joined_at,
            window: window(cfg, now - joined_at),
        });
    }
    let until: Option<i64> =
        sqlx::query_scalar("SELECT until FROM ladder_cooldowns WHERE account_id = ? AND until > ?")
            .bind(account)
            .bind(now)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(match until {
        Some(until) => Status::Cooldown { until },
        None => Status::Idle,
    })
}

/// Pairs queued players: oldest first, each with the closest-rated player both of whose
/// windows cover the gap. Returns the new set ids.
pub async fn pair(state: &AppState, now: i64) -> Result<Vec<i64>, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder on");
    let mut tx = begin_write(&state.db).await?;
    let season = current_season(&mut tx, now).await?;
    let queued: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT q.account_id, q.joined_at, l.code FROM ladder_queue q
         JOIN ladder_links l ON l.account_id = q.account_id ORDER BY q.joined_at, q.account_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut entries = Vec::new();
    for (acc, joined, code) in queued {
        let r = rating::current(&mut tx, cfg, acc, season, now).await?;
        entries.push((acc, joined, code, r.rating.rating));
    }
    let mut taken = vec![false; entries.len()];
    let mut sets = Vec::new();
    for i in 0..entries.len() {
        if taken[i] {
            continue;
        }
        let wi = window(cfg, now - entries[i].1);
        let best = (0..entries.len())
            .filter(|&j| j != i && !taken[j])
            .filter(|&j| {
                let gap = (entries[i].3 - entries[j].3).abs();
                gap <= wi && gap <= window(cfg, now - entries[j].1)
            })
            .min_by(|&x, &y| {
                let gx = (entries[i].3 - entries[x].3).abs();
                let gy = (entries[i].3 - entries[y].3).abs();
                gx.total_cmp(&gy)
            });
        let Some(j) = best else { continue };
        taken[i] = true;
        taken[j] = true;
        let (a, b) = (&entries[i], &entries[j]);
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state,
                 created_at, last_activity_at)
             VALUES (?, ?, ?, ?, ?, ?, 'active', ?, ?) RETURNING id",
        )
        .bind(season)
        .bind(a.0)
        .bind(b.0)
        .bind(&a.2)
        .bind(&b.2)
        .bind(i64::from(cfg.best_of))
        .bind(now)
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM ladder_queue WHERE account_id IN (?, ?)")
            .bind(a.0)
            .bind(b.0)
            .execute(&mut *tx)
            .await?;
        sets.push(id);
    }
    tx.commit().await?;
    Ok(sets)
}

/// Once a second: refresh the linked-code cache, pair, count one-sided games whose wait is
/// over, and end sets nobody played (no-show) or stopped playing (abandoned).
pub async fn tick(state: &AppState, now: i64) -> Result<(), sqlx::Error> {
    let Some(cfg) = state.cfg.ladder.as_ref() else {
        return Ok(());
    };
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM ladder_links")
        .fetch_all(&state.db)
        .await?;
    *state.ladder.linked.lock().unwrap_or_else(|e| e.into_inner()) = codes.into_iter().collect();
    let sets: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, code_a, code_b FROM ladder_sets WHERE state = 'active'")
            .fetch_all(&state.db)
            .await?;
    {
        let mut next = state.ladder.next_b.lock().unwrap_or_else(|e| e.into_inner());
        next.retain(|id, _| sets.iter().any(|s| s.0 == *id));
    }
    super::relay::prune(state, &sets);
    *state.ladder.sets.lock().unwrap_or_else(|e| e.into_inner()) = sets;

    pair(state, now).await?;

    let active: Vec<(i64, i64, i64, String, String, i64, i64)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, created_at, last_activity_at FROM ladder_sets
         WHERE state = 'active' AND id NOT IN (SELECT id FROM test_data WHERE kind = 'ladder_set')",
    )
    .fetch_all(&state.db)
    .await?;
    for (id, a, b, code_a, code_b, created, last) in active {
        let mut tx = begin_write(&state.db).await?;
        super::ingest::settle(&mut tx, cfg, id, now).await?;
        let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let still: String = sqlx::query_scalar("SELECT state FROM ladder_sets WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        if still == "active" && games == 0 && now - created >= cfg.no_show_secs {
            // Who did not show: a player not broadcasting while the opponent was.
            let a_live = state.ladder.is_broadcasting(&code_a);
            let b_live = state.ladder.is_broadcasting(&code_b);
            let blamed = match (a_live, b_live) {
                (true, false) => Some(b),
                (false, true) => Some(a),
                _ => None,
            };
            let reason = match blamed {
                Some(_) => "no-show: one player never broadcast a game",
                None => "no-show: no game was broadcast",
            };
            end_void(&mut tx, id, reason, now).await?;
            if let Some(p) = blamed {
                let prior: Option<(i64, i64)> = sqlx::query_as(
                    "SELECT strikes, last_at FROM ladder_cooldowns WHERE account_id = ?",
                )
                .bind(p)
                .fetch_optional(&mut *tx)
                .await?;
                let strikes = match prior {
                    Some((n, last)) if now - last < cfg.no_show_memory_secs => n + 1,
                    _ => 1,
                };
                let secs = cooldown_secs(cfg, strikes);
                sqlx::query(
                    "INSERT INTO ladder_cooldowns (account_id, until, reason, strikes, last_at)
                     VALUES (?, ?, 'no-show', ?, ?)
                     ON CONFLICT (account_id) DO UPDATE SET until = excluded.until,
                         reason = excluded.reason, strikes = excluded.strikes,
                         last_at = excluded.last_at",
                )
                .bind(p)
                .bind(now + secs)
                .bind(strikes)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
            let body = format!("Ladder set {id} void: {reason}.");
            super::posts::queue(&mut tx, &body, now).await?;
        } else if still == "active" && games > 0 && now - last >= cfg.idle_secs {
            end_void(&mut tx, id, "abandoned: no game for too long (disconnect?)", now).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

/// The queue ban for a player's `strikes`-th no-show: the base, doubled per further strike,
/// capped.
pub fn cooldown_secs(cfg: &LadderConfig, strikes: i64) -> i64 {
    let doublings = u32::try_from((strikes - 1).clamp(0, 30)).unwrap_or(30);
    cfg.no_show_cooldown_secs
        .saturating_mul(1i64 << doublings)
        .min(cfg.no_show_cooldown_max_secs)
}

async fn end_void(
    conn: &mut sqlx::SqliteConnection,
    id: i64,
    reason: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE ladder_sets SET state = 'void', reason = ?, ended_at = ? WHERE id = ? AND state = 'active'",
    )
    .bind(reason)
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}
