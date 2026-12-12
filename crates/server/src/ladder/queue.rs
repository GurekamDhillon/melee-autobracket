//! The quick queue: join, leave, status, pairing by rating with a widening window, and the
//! per-second tick (pairing, no-shows, abandoned sets, one-sided games).
//!
//! No broadcast, no pairing (`require_broadcast_to_pair`): an entry joined from the website's
//! queue page (`web`: stock Slippi, which plays through a Launcher broadcast) is paired only while
//! its player's broadcast is live ([`super::Runtime::is_broadcasting`]). Until then it waits in
//! the queue, and after `broadcast_wait_secs` of waiting it is dropped (no penalty). Any sighting
//! of our game client clears `web`: that client reports games directly and never waits.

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
    /// A bracket set in play (bracket.rs) that the game cannot connect (a player has no linked
    /// code yet): `(event, set)`.
    InBracket(i64, u32),
    Cooldown { until: i64 },
}

impl Refusal {
    /// The stable code a page maps to its own label.
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::NotMember => "not_member",
            Refusal::NoCode => "no_code",
            Refusal::InSet(_) => "in_set",
            Refusal::InBracket(..) => "in_bracket",
            Refusal::Cooldown { .. } => "cooldown",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Refusal::NotMember => "the ladder is for members of its Discord server".into(),
            Refusal::NoCode => "link your Slippi connect code first".into(),
            Refusal::InSet(id) => format!("you are in set {id}"),
            Refusal::InBracket(event, set) => format!("you are in set {set} of event {event}"),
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
        /// Waiting for the player's broadcast (a stock Slippi player not broadcasting yet): not
        /// paired until it is seen; absent when the player can be paired.
        #[serde(skip_serializing_if = "Option::is_none")]
        broadcast_wait: Option<BroadcastWait>,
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
        /// A bracket set's event (bracket.rs); absent for a ladder set. Its ruleset is the event's.
        #[serde(skip_serializing_if = "Option::is_none")]
        event: Option<super::bracket::EventRef>,
        /// A game was lost to a disconnect and the set waits for that player to come back for the
        /// next game (ingest.rs `settle`); absent when no wait is on.
        #[serde(skip_serializing_if = "Option::is_none")]
        rejoin: Option<Rejoin>,
        /// A bracket set's procedure (ladder/procedure.rs): its preset and version, so a client
        /// knows before it connects; absent for a ladder set (its stage stays random) and for a
        /// bracket set without one.
        #[serde(skip_serializing_if = "Option::is_none")]
        procedure: Option<ProcRef>,
        /// A ladder set's stage rule (procedure.rs `ladder_stage`), flattened: `stage_rule`,
        /// `stage_rev`, `stage_game`, `chosen_stage`, `picker`, `pick_deadline`,
        /// `excluded_stages`, `last_auto`; absent for a bracket set or without one. Present while
        /// the rule is pending too (not started yet), with nothing chosen and no picker.
        #[serde(flatten)]
        stage: Option<super::procedure::LadderStage>,
    },
    /// Paired, but the opponent's client has not been seen again yet (it may be finishing an online
    /// game): the set starts when both are seen, or is dropped at `until` (unix seconds) and both
    /// are re-queued. `seen` is `[me, opponent]`: whether each client has been seen since pairing.
    Waiting {
        set_id: i64,
        opponent: String,
        opponent_code: String,
        until: i64,
        seen: [bool; 2],
    },
    Cooldown {
        until: i64,
    },
}

/// The status' `broadcast_wait`: the entry is dropped at `until` (unix seconds) unless the
/// player's broadcast is seen first.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct BroadcastWait {
    pub until: i64,
}

/// The status' `procedure`: `{"preset": "melee-standard", "version": 1}`.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct ProcRef {
    pub preset: String,
    pub version: u16,
}

/// The between-games wait: until when (unix seconds), and who dropped: `me` or `opponent`.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Rejoin {
    pub until: i64,
    pub side: &'static str,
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

/// Who saw a player: their game client (a bearer poll; `busy` when it says it is in another online
/// game) or the website's queue page (a web session's `POST /ladder/api/presence`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    Client { busy: bool },
    Page,
}

impl Seen {
    /// Which queue column this sighting keeps alive (`client_until`, or `page_until` when true),
    /// and until when.
    fn alive(self, cfg: &LadderConfig, now: i64) -> (bool, i64) {
        match self {
            Seen::Client { busy: false } => (false, now + cfg.queue_client_alive_secs),
            Seen::Client { busy: true } => (false, now + cfg.queue_busy_alive_secs),
            Seen::Page => (true, now + cfg.queue_page_alive_secs),
        }
    }
}

/// Players in the queue now: alive (seen recently enough) and not `away` (the public "players
/// queued" count).
pub async fn queued_count(conn: &mut sqlx::SqliteConnection, now: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT COUNT(*) FROM ladder_queue WHERE away = 0 AND MAX(client_until, page_until) > ?")
        .bind(now)
        .fetch_one(conn)
        .await
}

/// Drops queue entries whose player has not been seen in time (the game closed, the page shut):
/// they are not paired and not counted even before this runs (each query checks the same).
pub async fn drop_stale(state: &AppState, now: i64) -> Result<u64, sqlx::Error> {
    let done = sqlx::query("DELETE FROM ladder_queue WHERE MAX(client_until, page_until) <= ?")
        .bind(now)
        .execute(&state.db)
        .await?;
    if done.rows_affected() > 0 {
        tracing::info!(dropped = done.rows_affected(), "stale ladder queue entries dropped");
    }
    Ok(done.rows_affected())
}

pub fn window(cfg: &LadderConfig, waited: i64) -> f64 {
    (cfg.window_base + cfg.window_per_sec * waited.max(0) as f64).min(cfg.window_max)
}

pub async fn join(state: &AppState, account: i64, now: i64) -> Result<Result<(), Refusal>, sqlx::Error> {
    join_as(state, account, now, Seen::Client { busy: false }).await
}

/// Joins, the join itself being a sighting by `seen` (the client or the queue page).
pub async fn join_as(
    state: &AppState,
    account: i64,
    now: i64,
    seen: Seen,
) -> Result<Result<(), Refusal>, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder routes only exist with [ladder]");
    let mut tx = begin_write(&state.db).await?;
    if !super::members::is_member(&mut tx, cfg.members_only, &cfg.member_allow, account).await? {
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
    // A bracket set in play comes first (bracket.rs), even one the game cannot connect yet.
    if let Some((event, set)) = super::bracket::pending_for(&mut tx, account).await? {
        return Ok(Err(Refusal::InBracket(event, set)));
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
    // Joining again is also a sign of life: it clears `away`. A stale entry not dropped yet is
    // joined afresh (a new queue time). A join from the page is a `web` entry unless the player's
    // game client is alive in the queue; a join from the client never is. (SET reads the old row.)
    let (page, until) = seen.alive(cfg, now);
    sqlx::query(
        "INSERT INTO ladder_queue (account_id, joined_at, client_until, page_until, web, wait_since)
             VALUES (?1, ?2, CASE WHEN ?4 THEN 0 ELSE ?3 END, CASE WHEN ?4 THEN ?3 ELSE 0 END,
                     ?4, CASE WHEN ?4 THEN ?2 END)
         ON CONFLICT (account_id) DO UPDATE SET away = 0,
             client_until = CASE WHEN ?4 THEN client_until ELSE ?3 END,
             page_until = CASE WHEN ?4 THEN ?3 ELSE page_until END,
             joined_at = CASE WHEN MAX(client_until, page_until) > ?2 THEN joined_at ELSE ?2 END,
             web = CASE WHEN ?4 THEN client_until <= ?2 ELSE 0 END,
             wait_since = CASE WHEN NOT ?4 OR client_until > ?2 THEN NULL
                               WHEN MAX(client_until, page_until) > ?2 THEN COALESCE(wait_since, ?2)
                               ELSE ?2 END",
    )
        .bind(account)
        .bind(now)
        .bind(until)
        .bind(page)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// Leaves the queue. A player in a pending pairing drops it: the other player goes back in the
/// queue (with their original time; `away` unless their client was seen).
pub async fn leave(state: &AppState, account: i64, now: i64) -> Result<(), sqlx::Error> {
    let mut tx = begin_write(&state.db).await?;
    let set: Option<PendingRow> = sqlx::query_as(
        "SELECT id, a, b, joined_a, joined_b, seen_a <> 0, seen_b <> 0, web_a <> 0, web_b <> 0 FROM ladder_sets
         WHERE state = 'pending' AND (a = ?1 OR b = ?1) ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, a, b, ja, jb, sa, sb, wa, wb)) = set {
        sqlx::query("DELETE FROM ladder_sets WHERE id = ? AND state = 'pending'")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let (other, joined, seen, web) = if a == account { (b, jb, sb, wb) } else { (a, ja, sa, wa) };
        requeue(&mut tx, state, other, joined, !seen, web, now).await?;
    }
    sqlx::query("DELETE FROM ladder_queue WHERE account_id = ?")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// A pending set as a dropped pairing reads it: id, a, b, their join times, whether each was seen,
/// and whether each was a `web` entry.
type PendingRow = (i64, i64, i64, Option<i64>, Option<i64>, bool, bool, bool, bool);

/// Puts a player back in the queue with their original join time. Their entry lives until their
/// next sighting sets it: long enough for a hidden queue page's heartbeat, and for an `away` player
/// (perhaps in an online fight, when the client does not poll) one fight's length. An `away` entry
/// is neither paired nor counted meanwhile.
async fn requeue(
    conn: &mut sqlx::SqliteConnection,
    state: &AppState,
    account: i64,
    joined: Option<i64>,
    away: bool,
    web: bool,
    now: i64,
) -> Result<(), sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder on");
    let grace = if away {
        cfg.queue_page_alive_secs.max(cfg.queue_busy_alive_secs)
    } else {
        cfg.queue_page_alive_secs.max(cfg.queue_client_alive_secs)
    };
    sqlx::query(
        "INSERT INTO ladder_queue (account_id, joined_at, away, client_until, web) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (account_id) DO UPDATE SET away = excluded.away,
             client_until = MAX(client_until, excluded.client_until), web = web AND excluded.web",
    )
    .bind(account)
    .bind(joined.unwrap_or(now))
    .bind(i64::from(away))
    .bind(now + grace)
    .bind(web)
    .execute(conn)
    .await?;
    Ok(())
}

/// A player's client was seen (`GET queue` / `GET me`): they are no longer `away`, and their side
/// of a pending pairing is ready; when both sides are, the set starts (the no-show clock too).
/// `busy` (the client says it is still in another game) is no sign of readiness: only the queue
/// entry is kept alive (a longer while, [`Seen::Client`]). Cheap when there is nothing to do: one
/// update of the player's own queue row, no write transaction.
pub async fn touch(state: &AppState, account: i64, now: i64, busy: bool) -> Result<(), sqlx::Error> {
    touch_as(state, account, now, Seen::Client { busy }).await
}

/// A sighting by the game client or the queue page: the queue entry stays alive, and (unless the
/// client is busy) the player is ready, as [`touch`] says. Any sighting of the game client (busy or
/// not) makes the entry an our-client one: it never waits for a broadcast.
pub async fn touch_as(state: &AppState, account: i64, now: i64, seen: Seen) -> Result<(), sqlx::Error> {
    if let Some(cfg) = state.cfg.ladder.as_ref() {
        let (page, until) = seen.alive(cfg, now);
        sqlx::query(
            "UPDATE ladder_queue SET client_until = CASE WHEN ?3 THEN client_until ELSE ?1 END,
                 page_until = CASE WHEN ?3 THEN ?1 ELSE page_until END,
                 web = CASE WHEN ?3 THEN web ELSE 0 END,
                 wait_since = CASE WHEN ?3 THEN wait_since END
             WHERE account_id = ?2",
        )
            .bind(until)
            .bind(account)
            .bind(page)
            .execute(&state.db)
            .await?;
    }
    // Presence in an active ladder set (any sighting, busy too): see [`presence`]. A poll of the
    // game client is also a client sighting, the only kind [`left`] counts.
    let client = matches!(seen, Seen::Client { .. });
    sqlx::query(
        "UPDATE ladder_sets SET alive_a = CASE WHEN a = ?1 THEN MAX(alive_a, ?2) ELSE alive_a END,
             alive_b = CASE WHEN b = ?1 THEN MAX(alive_b, ?2) ELSE alive_b END,
             client_a = CASE WHEN a = ?1 AND ?3 THEN MAX(client_a, ?2) ELSE client_a END,
             client_b = CASE WHEN b = ?1 AND ?3 THEN MAX(client_b, ?2) ELSE client_b END
         WHERE state = 'active' AND event_id IS NULL AND (a = ?1 OR b = ?1)",
    )
    .bind(account)
    .bind(now)
    .bind(client)
    .execute(&state.db)
    .await?;
    if seen == (Seen::Client { busy: true }) {
        return Ok(());
    }
    let work: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM ladder_queue WHERE account_id = ?1 AND away <> 0)
             OR EXISTS (SELECT 1 FROM ladder_sets WHERE state = 'pending' AND (a = ?1 OR b = ?1)
                        AND ((a = ?1 AND seen_a = 0) OR (b = ?1 AND seen_b = 0)))",
    )
    .bind(account)
    .fetch_one(&state.db)
    .await?;
    if !work {
        return Ok(());
    }
    let mut tx = begin_write(&state.db).await?;
    sqlx::query("UPDATE ladder_queue SET away = 0 WHERE account_id = ? AND away <> 0")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    // A set past its deadline is left to the tick.
    let set: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, a FROM ladder_sets WHERE state = 'pending' AND (a = ?1 OR b = ?1) AND ready_by > ?2
         ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, a)) = set {
        sqlx::query(
            "UPDATE ladder_sets SET seen_a = seen_a OR ?2, seen_b = seen_b OR NOT ?2 WHERE id = ?1",
        )
        .bind(id)
        .bind(a == account)
        .execute(&mut *tx)
        .await?;
        let activated = sqlx::query(
            "UPDATE ladder_sets SET state = 'active', created_at = ?, last_activity_at = ?, ready_by = NULL
             WHERE id = ? AND state = 'pending' AND seen_a <> 0 AND seen_b <> 0",
        )
        .bind(now)
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        // The ladder's stage rule starts with the set (procedure.rs, its cut-off).
        if activated.rows_affected() > 0 {
            if let Some(cfg) = state.cfg.ladder.as_ref() {
                super::procedure::assign_ladder_def(&mut tx, cfg, id).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Drops pending pairings past their deadline: no games exist, so no post, cooldown or strike.
/// Both players go back in the queue with their original times; the one whose client was not seen
/// is `away` (not paired again until they poll).
async fn expire_pending(state: &AppState, now: i64) -> Result<(), sqlx::Error> {
    let due: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM ladder_sets WHERE state = 'pending' AND ready_by <= ?)",
    )
    .bind(now)
    .fetch_one(&state.db)
    .await?;
    if !due {
        return Ok(());
    }
    let mut tx = begin_write(&state.db).await?;
    let sets: Vec<PendingRow> = sqlx::query_as(
        "SELECT id, a, b, joined_a, joined_b, seen_a <> 0, seen_b <> 0, web_a <> 0, web_b <> 0 FROM ladder_sets
         WHERE state = 'pending' AND ready_by <= ?",
    )
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    for (id, a, b, ja, jb, sa, sb, wa, wb) in sets {
        sqlx::query("DELETE FROM ladder_sets WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        requeue(&mut tx, state, a, ja, !sa, wa, now).await?;
        requeue(&mut tx, state, b, jb, !sb, wb, now).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The set that keeps `account` out of the queue: pending or active, or a bracket set under
/// review. A disputed ladder set stays for an organiser and does not block (owner Dec 11).
async fn active_set(conn: &mut sqlx::SqliteConnection, account: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM ladder_sets
         WHERE (state IN ('pending', 'active') OR (state = 'disputed' AND event_id IS NOT NULL)) AND (a = ? OR b = ?)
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
    // A bracket set first (bracket.rs), then the newest ladder set. A disputed ladder set is
    // under review, not a set to resume: the client must not connect for it (owner Dec 11).
    let set: Option<(i64, i64, i64, String, String, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, best_of, wins_a, wins_b FROM ladder_sets
         WHERE (state = 'active' OR (state = 'disputed' AND event_id IS NOT NULL)) AND (a = ? OR b = ?)
         ORDER BY event_id IS NULL, id DESC LIMIT 1",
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
        let wait: Option<(i64, i64)> = sqlx::query_as(
            "SELECT rejoin_by, rejoin_side FROM ladder_sets
             WHERE id = ? AND rejoin_by IS NOT NULL AND rejoin_side IS NOT NULL",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        let mine = if a == account { 0 } else { 1 };
        let rejoin = wait.map(|(until, side)| Rejoin { until, side: if side == mine { "me" } else { "opponent" } });
        if let Some(link) = super::bracket::link_of(&mut conn, id).await? {
            let r = &link.ruleset;
            let started: i64 = sqlx::query_scalar("SELECT proc_game FROM ladder_sets WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
            let procedure = (started > 0).then(|| {
                let p = r.procedure();
                ProcRef { preset: p.preset, version: p.version }
            });
            return Ok(Status::Matched {
                opponent_main: None,
                set_id: id,
                opponent: super::display_name(&mut conn, opp).await?,
                opponent_code: opp_code,
                best_of: u8::try_from(best_of).unwrap_or(r.best_of),
                wins,
                ruleset: Ruleset {
                    best_of: u8::try_from(best_of).unwrap_or(r.best_of),
                    stocks: r.stocks,
                    timer_secs: r.timer_secs,
                    legal_stages: r.legal_stages.clone(),
                },
                event: Some(super::bracket::EventRef {
                    id: link.event_id,
                    name: link.event.clone(),
                    set: link.set,
                    direct: super::bracket::direct_ok(r),
                }),
                rejoin,
                procedure,
                stage: None,
            });
        }
        let opponent_main = super::mains(&mut conn, super::MainsOf::Season(season))
            .await?
            .get(&(0, opp))
            .map(|m| [m.0, m.1]);
        return Ok(Status::Matched {
            event: None,
            rejoin,
            procedure: None,
            stage: super::procedure::ladder_stage(&mut conn, cfg, id, u8::from(a != account), now).await?,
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
    // A pairing waiting for the opponent's client (a pending set has no games yet).
    let pending: Option<(i64, i64, i64, String, String, i64, bool, bool)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, COALESCE(ready_by, 0), seen_a <> 0, seen_b <> 0 FROM ladder_sets
         WHERE state = 'pending' AND (a = ?1 OR b = ?1) ORDER BY id DESC LIMIT 1",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((id, a, b, code_a, code_b, until, sa, sb)) = pending {
        let (opp, opp_code, seen) = if a == account { (b, code_b, [sa, sb]) } else { (a, code_a, [sb, sa]) };
        return Ok(Status::Waiting {
            set_id: id,
            opponent: super::display_name(&mut conn, opp).await?,
            opponent_code: opp_code,
            until,
            seen,
        });
    }
    let joined: Option<(i64, bool, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT q.joined_at, q.web <> 0, q.wait_since, l.code FROM ladder_queue q
         LEFT JOIN ladder_links l ON l.account_id = q.account_id WHERE q.account_id = ?",
    )
    .bind(account)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((joined_at, web, wait_since, code)) = joined {
        let broadcast_wait = waits_for_broadcast(state, cfg, web, code.as_deref())
            .then(|| BroadcastWait { until: wait_since.unwrap_or(now) + cfg.broadcast_wait_secs });
        return Ok(Status::Queued {
            joined_at,
            window: window(cfg, now - joined_at),
            broadcast_wait,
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

/// Whether a queue entry waits for its player's broadcast: the gate is on, the entry was joined
/// from the website (`web`), and its code is not broadcasting now.
fn waits_for_broadcast(state: &AppState, cfg: &LadderConfig, web: bool, code: Option<&str>) -> bool {
    cfg.require_broadcast_to_pair && web && !code.is_some_and(|c| state.ladder.is_broadcasting(c))
}

/// Keeps each `web` entry's broadcast wait in step with who is broadcasting now: a broadcasting
/// player's wait is cleared, a waiting player's starts (again, after a broadcast stopped), and an
/// entry that has waited `broadcast_wait_secs` is dropped (no cooldown, no post). Returns the
/// number dropped. Cheap when nobody joined from the website.
pub async fn broadcast_waits(state: &AppState, now: i64) -> Result<u64, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder on");
    if !cfg.require_broadcast_to_pair {
        return Ok(0);
    }
    let rows: Vec<(i64, Option<i64>, String)> = sqlx::query_as(
        "SELECT q.account_id, q.wait_since, l.code FROM ladder_queue q
         JOIN ladder_links l ON l.account_id = q.account_id WHERE q.web <> 0",
    )
    .fetch_all(&state.db)
    .await?;
    let mut clear = Vec::new();
    let mut start = Vec::new();
    let mut drop = Vec::new();
    for (acc, since, code) in rows {
        let live = state.ladder.is_broadcasting(&code);
        match (live, since) {
            (true, Some(_)) => clear.push(acc),
            (false, None) => start.push(acc),
            (false, Some(t)) if now - t >= cfg.broadcast_wait_secs => drop.push(acc),
            _ => {}
        }
    }
    if clear.is_empty() && start.is_empty() && drop.is_empty() {
        return Ok(0);
    }
    let mut tx = begin_write(&state.db).await?;
    for acc in clear {
        sqlx::query("UPDATE ladder_queue SET wait_since = NULL WHERE account_id = ?")
            .bind(acc)
            .execute(&mut *tx)
            .await?;
    }
    for acc in start {
        sqlx::query("UPDATE ladder_queue SET wait_since = ? WHERE account_id = ? AND wait_since IS NULL")
            .bind(now)
            .bind(acc)
            .execute(&mut *tx)
            .await?;
    }
    let mut dropped = 0;
    for acc in &drop {
        // Only a web entry still waiting that long (a client sighting may have cleared it).
        dropped += sqlx::query("DELETE FROM ladder_queue WHERE account_id = ? AND web <> 0 AND wait_since <= ?")
            .bind(acc)
            .bind(now - cfg.broadcast_wait_secs)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    }
    tx.commit().await?;
    if dropped > 0 {
        tracing::info!(dropped, "ladder queue entries dropped: no broadcast in time");
    }
    Ok(dropped)
}

/// Pairs queued players: oldest first, each with the closest-rated player both of whose
/// windows cover the gap; the only two eligible waiters after `solo_pair_secs` regardless. Returns the new set ids.
pub async fn pair(state: &AppState, now: i64) -> Result<Vec<i64>, sqlx::Error> {
    let cfg = state.cfg.ladder.as_ref().expect("ladder on");
    let mut tx = begin_write(&state.db).await?;
    let season = current_season(&mut tx, now).await?;
    // Never a stale entry (a player not seen in time), even before the tick drops it, and never
    // one waiting for its broadcast.
    let queued: Vec<(i64, i64, String, bool)> = sqlx::query_as(
        "SELECT q.account_id, q.joined_at, l.code, q.web <> 0 FROM ladder_queue q
         JOIN ladder_links l ON l.account_id = q.account_id
         WHERE q.away = 0 AND MAX(q.client_until, q.page_until) > ?
         ORDER BY q.joined_at, q.account_id",
    )
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    let mut entries = Vec::new();
    for (acc, joined, code, web) in queued {
        if waits_for_broadcast(state, cfg, web, Some(&code)) {
            continue;
        }
        let r = rating::current(&mut tx, cfg, acc, season, now).await?;
        entries.push((acc, joined, code, r.rating.rating, web));
    }
    // The only two waiters, both waiting long enough: paired whatever the gap (owner Dec 11).
    let solo = cfg.solo_pair_secs > 0
        && entries.len() == 2
        && entries.iter().all(|e| now - e.1 >= cfg.solo_pair_secs);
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
                solo || (gap <= wi && gap <= window(cfg, now - entries[j].1))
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
                 created_at, last_activity_at, ready_by, seen_a, seen_b, joined_a, joined_b, web_a, web_b)
             VALUES (?, ?, ?, ?, ?, ?, 'pending', ?, ?, ?, 0, 0, ?, ?, ?, ?) RETURNING id",
        )
        .bind(season)
        .bind(a.0)
        .bind(b.0)
        .bind(&a.2)
        .bind(&b.2)
        .bind(i64::from(cfg.best_of))
        .bind(now)
        .bind(now)
        .bind(now + cfg.ready_secs)
        .bind(a.1)
        .bind(b.1)
        .bind(a.4)
        .bind(b.4)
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

    // Pairings whose opponent never came back are dropped first (pending sets have no broadcast,
    // so none of the active-set bookkeeping above sees them).
    expire_pending(state, now).await?;
    // Players no longer seen (the game closed, the queue page shut) leave the queue.
    drop_stale(state, now).await?;
    // No broadcast, no pairing: stock-Slippi entries wait for their broadcast, or time out.
    broadcast_waits(state, now).await?;

    // Bracket sets in play first: their players leave the queue before pairing (bracket.rs).
    {
        let mut tx = begin_write(&state.db).await?;
        super::bracket::sync(&mut tx, now).await?;
        // A new bracket set's procedure starts with its row, coin included (procedure.rs); a
        // ladder set's stage rule too, unless its game is already live on the relay.
        let waiting: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM ladder_sets WHERE state = 'active' AND event_id IS NULL AND proc_game = 0",
        )
        .fetch_all(&mut *tx)
        .await?;
        let live: Vec<i64> = waiting.into_iter().filter(|id| state.ladder.relay.following(*id)).collect();
        super::procedure::start_new_except(&mut tx, cfg, now, &live).await?;
        tx.commit().await?;
    }
    pair(state, now).await?;

    let active: Vec<(i64, i64, i64, String, String, i64, i64, bool)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b, created_at, last_activity_at, event_id IS NOT NULL FROM ladder_sets
         WHERE state = 'active' AND id NOT IN (SELECT id FROM test_data WHERE kind = 'ladder_set')",
    )
    .fetch_all(&state.db)
    .await?;
    let live: Vec<i64> = active.iter().map(|r| r.0).collect();
    presence(state, &active, now).await?;
    for (id, a, b, code_a, code_b, created, last, bracket_set) in active {
        let mut tx = begin_write(&state.db).await?;
        super::ingest::settle(&mut tx, cfg, id, now).await?;
        // The procedure (a ladder set's stage rule too): due moves, pauses, and the revision to
        // its long-polls.
        let rev = super::procedure::tick_set(&mut tx, cfg, id, now).await?;
        if bracket_set {
            // No ladder no-show or abandoned voiding: the bracket's stalled-set check decides.
            tx.commit().await?;
            if let Some(rev) = rev {
                state.ladder.procs.publish(id, rev);
            }
            continue;
        }

        let games: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let still: String = sqlx::query_scalar("SELECT state FROM ladder_sets WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        // (alive a, alive b, client a, client b, web a, web b, a game pending or held, the
        // latest game end: a game's arrival or an upload)
        type Presence = (i64, i64, i64, i64, bool, bool, bool, i64);
        let (alive_a, alive_b, client_a, client_b, web_a, web_b, open_game, game_end): Presence = sqlx::query_as(
            "SELECT s.alive_a, s.alive_b, s.client_a, s.client_b, s.web_a <> 0, s.web_b <> 0,
                    EXISTS (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id AND (g.state = 'pending' OR g.held <> 0)),
                    MAX(COALESCE((SELECT MAX(first_seen_at) FROM ladder_games g WHERE g.set_id = s.id), 0),
                        COALESCE((SELECT MAX(created_at) FROM ladder_uploads u WHERE u.set_id = s.id), 0))
             FROM ladder_sets s WHERE s.id = ?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let both_gone = gone(cfg, now, created, last, [alive_a, alive_b]) == Gone::Both;
        // The left-set forfeit: never before a game is in (the no-show rule's), never while a
        // game is pending or held (a lone upload waiting could decide the set).
        let leaver = (games > 0 && !open_game)
            .then(|| left(cfg, now, created, [client_a, client_b], [web_a, web_b], game_end))
            .flatten();
        if still == "active" && both_gone {
            let reason = "abandoned: both players gone";
            end_void(&mut tx, id, reason, now).await?;
            super::posts::queue(&mut tx, &format!("Ladder set {id} void: {reason}."), now).await?;
            tracing::info!(set = id, alive_a, alive_b, "ladder set void: both players gone");
        } else if let (true, Some(side)) = (still == "active", leaver) {
            super::ingest::forfeit(&mut tx, cfg, id, side, "forfeit: left the set", now).await?;
            tracing::info!(set = id, side, client_a, client_b, "ladder set forfeited: a player left the set");
        } else if still == "active" && games == 0 && now - created >= cfg.no_show_secs {
            // Who did not show: the player not seen at all while the opponent was (a game client
            // never broadcasts), else a player not broadcasting while the opponent was.
            let a_live = state.ladder.is_broadcasting(&code_a);
            let b_live = state.ladder.is_broadcasting(&code_b);
            let blamed = match (alive_a > 0, alive_b > 0, a_live, b_live) {
                (false, true, _, _) => Some(a),
                (true, false, _, _) => Some(b),
                (_, _, true, false) => Some(b),
                (_, _, false, true) => Some(a),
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
        if rev.is_some() {
            // Read again: a void above bumped it (`end_void`), and the set page should see it.
            let now_rev: i64 = sqlx::query_scalar("SELECT proc_rev FROM ladder_sets WHERE id = ?")
                .bind(id)
                .fetch_one(&state.db)
                .await?;
            state.ladder.procs.publish(id, now_rev);
        }
    }
    // The procedure long-polls' watches of sets no longer active, with no one waiting.
    state.ladder.procs.prune(&live);
    Ok(())
}

/// Whether both of an active ladder set's players are gone ([`gone`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    Nobody,
    Both,
}

/// The side (0 = a, 1 = b) that left the set at `now`, for the rated "forfeit: left the set"
/// (owner Dec 11; the caller checks a game is in and none is pending or held). Only the game
/// client's polls and uploads count here (`client`, last sighting each; 0: none since the set
/// started), on both sides: a web page's heartbeat or a broadcast never makes a player look
/// present, so a player in a fight (the client does not poll then) is never measured against an
/// opponent whose page keeps ticking. A side is gone when:
/// - it is a client side (`web` false: a website / stock Slippi side may be unseeable and is
///   never forfeited for it);
/// - the other side's client was seen within `left_set_secs`;
/// - a game ended (`game_end`: a game's arrival or an upload) after its last poll and it has not
///   polled for `left_set_secs` since; or no game ended since its last poll (it may be in one)
///   and it has not polled for the longest a game can run (`timer_secs` + 120 s) or
///   `left_set_secs`, whichever is longer.
pub fn left(cfg: &LadderConfig, now: i64, created: i64, client: [i64; 2], web: [bool; 2], game_end: i64) -> Option<i64> {
    if cfg.left_set_secs <= 0 {
        return None;
    }
    let max_game = i64::from(cfg.timer_secs) + 120;
    (0..2usize).find_map(|side| {
        let other = 1 - side;
        if web[side] || client[other] == 0 || now - client[other] >= cfg.left_set_secs {
            return None;
        }
        let quiet = client[side].max(created);
        let gone = if game_end > quiet {
            now - game_end >= cfg.left_set_secs
        } else {
            now - quiet >= cfg.left_set_secs.max(max_game)
        };
        gone.then_some(side as i64)
    })
}

/// Whether both players are gone at `now` in a set created at `created` whose last game came at
/// `last`, with each side's last sighting of any kind `alive` (client poll or upload, page
/// heartbeat, broadcast, live push, a game on the relay; 0: none since the set started): neither
/// seen nor a game for `abandoned_set_secs`. The set is then void (no rating change, no strike).
pub fn gone(cfg: &LadderConfig, now: i64, created: i64, last: i64, alive: [i64; 2]) -> Gone {
    let seen = alive[0].max(alive[1]).max(created).max(last);
    if cfg.abandoned_set_secs > 0 && now - seen >= cfg.abandoned_set_secs {
        return Gone::Both;
    }
    Gone::Nobody
}

/// Presence the tick sees itself: a player broadcasting now ([`super::Runtime::is_broadcasting`])
/// or pushing their live game into the relay ([`super::relay::Followers::pusher`]) is here, and
/// while a game of the set is on the relay (not ended, fed within [`crate::live::STALE_AFTER`])
/// both players are: they are playing it. So a long game never reads as a player gone, even for
/// a client that does not poll mid-fight and whose push the viewer's broadcast took the place of.
/// Polls, heartbeats ([`touch_as`]) and uploads mark it where they happen.
async fn presence(
    state: &AppState,
    active: &[(i64, i64, i64, String, String, i64, i64, bool)],
    now: i64,
) -> Result<(), sqlx::Error> {
    let mut seen: Vec<(i64, bool)> = Vec::new();
    for (id, a, b, code_a, code_b, _, _, bracket_set) in active {
        if *bracket_set {
            continue;
        }
        let pusher = state.ladder.relay.pusher(*id);
        let playing = state
            .live
            .get(super::relay::LADDER_EVENT, *id)
            .is_some_and(|l| l.playing());
        if playing || state.ladder.is_broadcasting(code_a) || pusher == Some(*a) {
            seen.push((*id, true));
        }
        if playing || state.ladder.is_broadcasting(code_b) || pusher == Some(*b) {
            seen.push((*id, false));
        }
    }
    if seen.is_empty() {
        return Ok(());
    }
    let mut tx = begin_write(&state.db).await?;
    for (id, side_a) in seen {
        sqlx::query(
            "UPDATE ladder_sets SET alive_a = CASE WHEN ?3 THEN MAX(alive_a, ?1) ELSE alive_a END,
                 alive_b = CASE WHEN ?3 THEN alive_b ELSE MAX(alive_b, ?1) END
             WHERE id = ?2 AND state = 'active'",
        )
            .bind(now)
            .bind(id)
            .bind(side_a)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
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
        // The revision too: a set page's procedure long-poll sees the set end at once.
        "UPDATE ladder_sets SET state = 'void', reason = ?, ended_at = ?, proc_rev = proc_rev + 1
         WHERE id = ? AND state = 'active'",
    )
    .bind(reason)
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}
