//! Bracket sets played from the game, the way ladder sets are (docs/ladder.md, "Bracket sets in the
//! game").
//!
//! A bracket set that is ready (both entrants known, not decided) between two accounts with linked
//! connect codes gets a ladder set row standing for it (`ladder_sets.event_id` / `bracket_set`,
//! season [`SEASON`], side a = the bracket's slot 0). The game's queue status shows it as `matched`
//! with the event, so the client connects over Slippi Direct exactly as for a ladder pairing, and
//! its signed uploads, both players' copies, the lone-upload wait, disputes and the disconnect
//! rules all run on that row unchanged (upload.rs, ingest.rs). What differs:
//!
//! - The rules: the event's own ruleset (`judge::legality`, any two ports), Gecko codes not checked
//!   (stock Slippi's netplay codes are fixed), then the ladder's finish checks (a Game End, a
//!   winner). An illegal game is excluded and sends the set to the organiser review queue; a game
//!   cut short is replayed, as on the ladder.
//! - The result: each counted game updates the bracket set's score; the set's last game advances
//!   the bracket ([`finish`], `lifecycle::award_on`). No rating, no ladder post, no recap.
//! - Disputes (disagreeing copies, an opponent's dispute, a verifier divergence) and illegal games
//!   go to the bracket's review queue ([`to_review`]), not the ladder's; the bracket set's state
//!   leads ([`sync`]): review holds the row as `disputed`, Replay makes it `active` again, a set
//!   decided otherwise (Award, DQ) ends it as `void`.
//! - No ladder no-show or abandoned-set voiding: the bracket's stalled-set check covers it.
//!
//! While a player has a ready bracket set the ladder queue refuses them (`in_set` / `in_bracket`)
//! and drops them from it. An event whose ruleset Slippi Direct cannot play ([`direct_ok`]: 4 stocks,
//! 8:00) still shows the set; the client does not auto-connect and shows `Ruleset`.

use std::collections::HashMap;

use bracket::{Bracket, SetState, Side, Slot};
use proto::Ruleset;
use replay::ReplayFacts;
use serde::Serialize;
use sqlx::SqliteConnection;

use super::LadderConfig;
use crate::lifecycle::{award_on, read_bracket, LifecycleError};
use crate::logging::Journal;
use crate::review;

/// The season of a ladder set row that stands for a bracket set: none (seasons count from 1).
pub const SEASON: i64 = 0;
/// The review queue reason of an illegal game (as the judge's verdict name).
pub const ILLEGAL: &str = "Illegal";
/// The review queue reason of a disputed game.
pub const DISPUTED: &str = "Disputed";

/// Whether Slippi Direct can play the ruleset: its match setup is fixed at 4 stocks and 8:00.
pub fn direct_ok(r: &Ruleset) -> bool {
    r.stocks == 4 && r.timer_secs == 480
}

fn db(e: LifecycleError) -> sqlx::Error {
    match e {
        LifecycleError::Db(e) => e,
        other => sqlx::Error::Protocol(other.to_string()),
    }
}

/// The bracket set a ladder set row stands for.
#[derive(Clone, Debug)]
pub struct Link {
    pub event_id: i64,
    pub set: u32,
    pub event: String,
    pub ruleset: Ruleset,
}

/// The event of the queue status' `matched` for a bracket set.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct EventRef {
    pub id: i64,
    pub name: String,
    /// The set's id in the event's bracket.
    pub set: u32,
    /// Whether Slippi Direct can play the event's ruleset ([`direct_ok`]).
    pub direct: bool,
}

/// The bracket set ladder set `id` stands for; `None` for a ladder set.
pub async fn link_of(conn: &mut SqliteConnection, id: i64) -> Result<Option<Link>, sqlx::Error> {
    let row: Option<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT s.event_id, s.bracket_set, e.name, e.ruleset_json FROM ladder_sets s
         JOIN events e ON e.id = s.event_id WHERE s.id = ? AND s.event_id IS NOT NULL",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((event_id, set, event, json)) = row else {
        return Ok(None);
    };
    let ruleset: Ruleset = serde_json::from_str(&json)
        .map_err(|e| sqlx::Error::Protocol(format!("event {event_id} ruleset_json: {e}")))?;
    let set = u32::try_from(set).map_err(|_| sqlx::Error::Protocol(format!("bracket set {set}")))?;
    Ok(Some(Link { event_id, set, event, ruleset }))
}

/// Why a game does not count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// Replay it (a disconnect, a tie, the ladder's ruleset): the game is excluded, nothing more.
    Replay(String),
    /// Against the event's ruleset (`judge::legality`'s word): excluded, and the set is reviewed.
    Illegal(&'static str),
}

impl Rejected {
    pub fn reason(&self) -> String {
        match self {
            Rejected::Replay(r) => r.clone(),
            Rejected::Illegal(w) => format!("illegal ({w}); an organiser decides"),
        }
    }
}

/// The rules a game of a set must follow: the ladder's (`link` `None`), or the event's.
pub fn check(cfg: &LadderConfig, link: Option<&Link>, f: &ReplayFacts) -> Result<(), Rejected> {
    let Some(link) = link else {
        return super::ingest::rule_check(cfg, f).map_err(Rejected::Replay);
    };
    match crate::judge::legality_with(f, &link.ruleset, true) {
        Ok(()) | Err("gecko") => {}
        Err(word) => return Err(Rejected::Illegal(word)),
    }
    super::ingest::finish_check(cfg, f).map_err(Rejected::Replay)
}

/// Sends the bracket set of ladder set `id` to the organiser review queue (`reason`: [`ILLEGAL`]
/// or [`DISPUTED`]), the row held as `disputed`. Nothing for a ladder set, or a bracket set
/// already in review or decided.
pub async fn to_review(
    conn: &mut SqliteConnection,
    id: i64,
    reason: &str,
    detail: &str,
) -> Result<(), sqlx::Error> {
    let Some(link) = link_of(conn, id).await? else {
        return Ok(());
    };
    sqlx::query("UPDATE ladder_sets SET state = 'disputed', reason = ? WHERE id = ? AND state = 'active'")
        .bind(format!("{detail}; an organiser decides"))
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let ready: Option<String> = sqlx::query_scalar("SELECT state FROM sets WHERE event_id = ? AND set_id = ?")
        .bind(link.event_id)
        .bind(link.set)
        .fetch_optional(&mut *conn)
        .await?;
    if ready.as_deref() != Some("ready") {
        return Ok(());
    }
    let mut journal = Journal::default();
    let note = format!("ladder set {id}: {detail}");
    review::send_to_review(conn, link.event_id, link.set, reason, Some(&note), &mut journal)
        .await
        .map_err(db)?;
    journal.emit();
    Ok(())
}

/// The counted score of ladder set `id` (`[a, b]`) onto its bracket set while that is in play. A
/// change counts as the set's activity (the stalled-set check). Nothing for a ladder set.
pub async fn score(conn: &mut SqliteConnection, id: i64, wins: [i64; 2], now: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE sets SET wins0 = ?1, wins1 = ?2, updated_at = ?3
         WHERE state = 'ready' AND (wins0 <> ?1 OR wins1 <> ?2)
           AND (event_id, set_id) = (SELECT event_id, bracket_set FROM ladder_sets WHERE id = ?4)",
    )
    .bind(wins[0])
    .bind(wins[1])
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// A game of ladder set `id` arrived: activity on its bracket set. Nothing for a ladder set.
pub async fn touch(conn: &mut SqliteConnection, id: i64, now: i64) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE sets SET updated_at = ? WHERE state = 'ready'
           AND (event_id, set_id) = (SELECT event_id, bracket_set FROM ladder_sets WHERE id = ?)",
    )
    .bind(now)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Ends ladder set `id` (a bracket set's) for side a (`a_won`) or b, with `reason`, and advances the
/// bracket as a played set. A bracket set no longer in play (in review, decided) is not changed;
/// the row is then held as `disputed` until [`sync`] follows the bracket.
pub async fn finish(
    conn: &mut SqliteConnection,
    id: i64,
    a_won: bool,
    reason: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    let Some(link) = link_of(conn, id).await? else {
        return Ok(());
    };
    let (wa, wb): (i64, i64) = sqlx::query_as("SELECT wins_a, wins_b FROM ladder_sets WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    let bracket = read_bracket(conn, link.event_id).await.map_err(db)?;
    let in_play = bracket.sets.get(link.set as usize).is_some_and(|s| s.state == SetState::Ready);
    let ready: Option<String> = sqlx::query_scalar("SELECT state FROM sets WHERE event_id = ? AND set_id = ?")
        .bind(link.event_id)
        .bind(link.set)
        .fetch_optional(&mut *conn)
        .await?;
    if !in_play || ready.as_deref() != Some("ready") {
        sqlx::query("UPDATE ladder_sets SET state = 'disputed', reason = 'the bracket set is not in play' WHERE id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        return Ok(());
    }
    sqlx::query(
        "UPDATE ladder_sets SET state = 'done', winner = CASE WHEN ? THEN a ELSE b END, ended_at = ?, reason = ?
         WHERE id = ?",
    )
    .bind(a_won)
    .bind(now)
    .bind(reason)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE sets SET wins0 = ?, wins1 = ?, updated_at = ? WHERE event_id = ? AND set_id = ?")
        .bind(wa)
        .bind(wb)
        .bind(now)
        .bind(link.event_id)
        .bind(link.set)
        .execute(&mut *conn)
        .await?;
    let mut journal = Journal::default();
    award_on(conn, link.event_id, bracket, link.set, if a_won { 0 } else { 1 }, None, &mut journal)
        .await
        .map_err(db)?;
    journal.emit();
    tracing::info!(set = id, event = link.event_id, bracket_set = link.set, a_won, "bracket set played from the game");
    Ok(())
}

/// A bracket set in play (`ready` or `review`) of a running event.
#[derive(Clone, Debug)]
pub struct Pending {
    pub event_id: i64,
    pub set: u32,
    /// `ready` or `review`.
    pub state: String,
    /// Per slot: the entrant's account, if their player has one.
    pub accounts: [Option<i64>; 2],
    /// Per slot: the account's linked connect code.
    pub codes: [Option<String>; 2],
    pub best_of: u8,
}

/// Every bracket set in play, in event and set order.
pub async fn pending(conn: &mut SqliteConnection) -> Result<Vec<Pending>, sqlx::Error> {
    let rows: Vec<(i64, i64, String, String)> = sqlx::query_as(
        "SELECT s.event_id, s.set_id, s.state, e.ruleset_json FROM sets s JOIN events e ON e.id = s.event_id
         WHERE e.state = 'running' AND s.state IN ('ready', 'review') ORDER BY s.event_id, s.set_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut brackets: HashMap<i64, Option<Bracket>> = HashMap::new();
    let mut out = Vec::with_capacity(rows.len());
    for (event_id, set, state, json) in rows {
        if !brackets.contains_key(&event_id) {
            // A bracket that does not read is the organiser's problem, not every player's.
            let b = read_bracket(conn, event_id).await.ok();
            brackets.insert(event_id, b);
        }
        let Some(Some(b)) = brackets.get(&event_id) else { continue };
        let Ok(set) = u32::try_from(set) else { continue };
        let Some(bs) = b.sets.get(set as usize) else { continue };
        let Ok(ruleset) = serde_json::from_str::<Ruleset>(&json) else { continue };
        let (side, slots) = (bs.side, bs.slots);
        let mut accounts = [None, None];
        let mut codes = [None, None];
        for (i, slot) in slots.iter().enumerate() {
            let Slot::Entrant(seed) = *slot else { continue };
            let row: Option<(Option<i64>, Option<String>)> = sqlx::query_as(
                "SELECT p.account_id, l.code FROM entrants n JOIN players p ON p.key = n.player_key
                 LEFT JOIN ladder_links l ON l.account_id = p.account_id
                 WHERE n.event_id = ? AND n.seed = ?",
            )
            .bind(event_id)
            .bind(seed)
            .fetch_optional(&mut *conn)
            .await?;
            if let Some((acc, code)) = row {
                accounts[i] = acc;
                codes[i] = code;
            }
        }
        let best_of = if side == Side::GrandFinal { ruleset.best_of_finals } else { ruleset.best_of };
        out.push(Pending { event_id, set, state, accounts, codes, best_of });
    }
    Ok(out)
}

/// The bracket set in play `account` is in, if any: `(event, set)`.
pub async fn pending_for(conn: &mut SqliteConnection, account: i64) -> Result<Option<(i64, u32)>, sqlx::Error> {
    Ok(pending(conn)
        .await?
        .into_iter()
        .find(|p| p.accounts.contains(&Some(account)))
        .map(|p| (p.event_id, p.set)))
}

/// Brings the ladder set rows of bracket sets in line with the brackets (once a second, from the
/// queue's tick): a row for each bracket set in play between two accounts with linked codes (its
/// players leave the ladder queue), `disputed` while the set is in review and `active` again when
/// it is back in play; `void` once the set is decided otherwise or its event is no longer running.
/// Every player with a bracket set in play is dropped from the ladder queue.
pub async fn sync(conn: &mut SqliteConnection, now: i64) -> Result<(), sqlx::Error> {
    for p in pending(conn).await? {
        for acc in p.accounts.iter().flatten() {
            sqlx::query("DELETE FROM ladder_queue WHERE account_id = ?")
                .bind(acc)
                .execute(&mut *conn)
                .await?;
        }
        let ([Some(a), Some(b)], [Some(code_a), Some(code_b)]) = (p.accounts, &p.codes) else {
            continue;
        };
        if a == b {
            continue;
        }
        let row: Option<(i64, String)> =
            sqlx::query_as("SELECT id, state FROM ladder_sets WHERE event_id = ? AND bracket_set = ?")
                .bind(p.event_id)
                .bind(p.set)
                .fetch_optional(&mut *conn)
                .await?;
        match row {
            None => {
                let st = if p.state == "ready" { "active" } else { "disputed" };
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, created_at,
                         last_activity_at, event_id, bracket_set)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
                )
                .bind(SEASON)
                .bind(a)
                .bind(b)
                .bind(code_a)
                .bind(code_b)
                .bind(i64::from(p.best_of))
                .bind(st)
                .bind(now)
                .bind(now)
                .bind(p.event_id)
                .bind(p.set)
                .fetch_one(&mut *conn)
                .await?;
                tracing::info!(set = id, event = p.event_id, bracket_set = p.set, "bracket set open to the game");
            }
            Some((id, st)) if p.state == "ready" && st == "disputed" => {
                sqlx::query(
                    "UPDATE ladder_sets SET state = 'active', reason = NULL, last_activity_at = ? WHERE id = ?",
                )
                .bind(now)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            }
            Some((id, st)) if p.state == "review" && st == "active" => {
                sqlx::query("UPDATE ladder_sets SET state = 'disputed', reason = 'in review' WHERE id = ?")
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
            Some(_) => {}
        }
    }
    sqlx::query(
        "UPDATE ladder_sets SET state = 'void', reason = 'decided in the bracket', ended_at = ?
         WHERE event_id IS NOT NULL AND state IN ('active', 'disputed') AND NOT EXISTS (
             SELECT 1 FROM sets s JOIN events e ON e.id = s.event_id
             WHERE s.event_id = ladder_sets.event_id AND s.set_id = ladder_sets.bracket_set
               AND s.state IN ('ready', 'review') AND e.state = 'running')",
    )
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_plays_only_four_stocks_eight_minutes() {
        assert!(direct_ok(&Ruleset::default()));
        assert!(!direct_ok(&Ruleset { stocks: 3, ..Ruleset::default() }));
        assert!(!direct_ok(&Ruleset { timer_secs: 420, ..Ruleset::default() }));
    }
}
