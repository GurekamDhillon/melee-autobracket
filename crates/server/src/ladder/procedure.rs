//! Bracket set procedures (stage strikes, bans, picks, character order), held by the site.
//!
//! The state of a set's procedure is never stored: it is `bracket::procedure::replay(the event's
//! procedure, the set's facts, this game's moves)`. The move log is `procedure_moves`; the set's
//! row carries the revision (`proc_rev`) every client change bumps, the procedure game
//! (`proc_game`) and the pause bookkeeping. Randomness (the coin, random stages, timeout moves)
//! is HMAC-SHA256 of `[ladder] procedure_secret` ([`SetRolls`]), recorded in the move.
//!
//! Times: the engine counts in "procedure clock" seconds, the wall clock less the time the set
//! was paused (an organiser's pause or a rejoin wait), so a deadline stops while a set waits.

use std::collections::HashMap;
use std::sync::Mutex;

use bracket::procedure::{self as engine, By, Mv, MvKind, ProcError, Procedure, SetFacts, State};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::SqliteConnection;
use tokio::sync::watch;

use super::bracket::Link;

/// A set's row, as the procedure needs it.
#[derive(Clone, Debug)]
pub struct SetRow {
    pub id: i64,
    pub a: i64,
    pub b: i64,
    pub state: String,
    pub best_of: u8,
    pub wins: [i64; 2],
    pub rev: i64,
    pub game: u8,
    pub since: i64,
    pub paused_at: Option<i64>,
    pub paused_total: i64,
    pub org_pause: bool,
    pub caps: [Vec<String>; 2],
    /// The rejoin wait: until when, and the side it waits for.
    pub rejoin: Option<(i64, u8, bool)>,
}

impl SetRow {
    /// The procedure clock at wall time `now`: frozen while paused.
    pub fn clock(&self, now: i64) -> i64 {
        self.paused_at.unwrap_or(now) - self.paused_total
    }

    /// Wall time of clock time `t` (as of `now`: a paused set's deadlines move along with it).
    pub fn wall(&self, t: i64, now: i64) -> i64 {
        t + self.paused_total + self.paused_at.map_or(0, |p| now - p)
    }

    /// The slot of `account` in the set.
    pub fn slot_of(&self, account: i64) -> Option<u8> {
        if self.a == account {
            Some(0)
        } else if self.b == account {
            Some(1)
        } else {
            None
        }
    }
}

/// Everything about a bracket set's procedure: its link, definition, the current game's facts and
/// moves.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// The bracket set's link; None for a ladder set (its procedure is the ladder's stage rule,
    /// [`LADDER_PRESET`]).
    pub link: Option<Link>,
    pub def: Procedure,
    pub row: SetRow,
    pub facts: SetFacts,
    pub moves: Vec<Mv>,
}

impl Loaded {
    pub fn state(&self) -> Result<State, ProcError> {
        engine::replay(&self.def, &self.facts, &self.moves)
    }
}

type Row = (
    i64,
    i64,
    String,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    Option<i64>,
    i64,
    i64,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
);

pub async fn set_row(conn: &mut SqliteConnection, id: i64) -> Result<Option<SetRow>, sqlx::Error> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT a, b, state, best_of, wins_a, wins_b, proc_rev, proc_game, proc_since, proc_paused_at,
                proc_paused_total, proc_org_pause, proc_caps, rejoin_by, rejoin_side, rejoin_game
         FROM ladder_sets WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((a, b, state, best_of, wa, wb, rev, game, since, paused_at, total, org, caps, rb, rs, rg)) = row
    else {
        return Ok(None);
    };
    let caps: [Vec<String>; 2] = caps
        .and_then(|c| serde_json::from_str(&c).ok())
        .unwrap_or_default();
    Ok(Some(SetRow {
        id,
        a,
        b,
        state,
        best_of: u8::try_from(best_of).unwrap_or(3),
        wins: [wa, wb],
        rev,
        game: u8::try_from(game).unwrap_or(0),
        since,
        paused_at,
        paused_total: total,
        org_pause: org != 0,
        caps,
        rejoin: match (rb, rs) {
            (Some(by), Some(side)) => Some((by, u8::from(side == 1), rg.is_some())),
            _ => None,
        },
    }))
}

/// The facts of game `game_no` of set `id` from its counted games: the previous winner, the
/// stages each side won on, the last game's characters, and game 1's first mover.
pub async fn facts(
    conn: &mut SqliteConnection,
    def: &Procedure,
    row: &SetRow,
) -> Result<SetFacts, sqlx::Error> {
    let games: Vec<(i64, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT stage, char_a, char_b, winner_side FROM ladder_games
         WHERE set_id = ? AND state = 'counted' ORDER BY game_no, first_seen_at, id",
    )
    .bind(row.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut f = SetFacts {
        best_of: row.best_of,
        game_no: row.game.max(1),
        since: row.since,
        ..SetFacts::default()
    };
    for (stage, ca, cb, w) in &games {
        let Some(w) = w.and_then(|w| u8::try_from(w).ok()).filter(|w| *w <= 1) else {
            continue;
        };
        f.score[usize::from(w)] += 1;
        f.won_on[usize::from(w)].push(u16::try_from(*stage).unwrap_or(0));
        f.prev_winner = Some(w);
        f.last_chars = [u8::try_from(*ca).ok(), u8::try_from(*cb).ok()];
    }
    if f.game_no > 1 {
        // Game 1's coin (or an organiser's set_first) decides the first mover for the set.
        let g1 = moves(conn, row.id, 1).await?;
        let f1 = SetFacts {
            best_of: row.best_of,
            game_no: 1,
            ..SetFacts::default()
        };
        f.first_mover = engine::replay(def, &f1, &g1).ok().and_then(|s| s.first_mover);
    }
    Ok(f)
}

/// Game `game_no`'s moves, in order.
pub async fn moves(conn: &mut SqliteConnection, set: i64, game_no: u8) -> Result<Vec<Mv>, sqlx::Error> {
    let rows: Vec<(i64, i64, String, i64, String, i64)> = sqlx::query_as(
        "SELECT seq, slot, kind, value, by, clock FROM procedure_moves
         WHERE ladder_set = ? AND game_no = ? ORDER BY seq",
    )
    .bind(set)
    .bind(i64::from(game_no))
    .fetch_all(&mut *conn)
    .await?;
    rows.into_iter()
        .map(|(seq, slot, kind, value, by, clock)| {
            Ok(Mv {
                seq: u32::try_from(seq).unwrap_or(u32::MAX),
                slot: u8::try_from(slot).unwrap_or(u8::MAX),
                kind: MvKind::parse(&kind).ok_or_else(|| sqlx::Error::Protocol(format!("move kind {kind}")))?,
                value: i32::try_from(value).unwrap_or(i32::MIN),
                by: By::parse(&by).ok_or_else(|| sqlx::Error::Protocol(format!("move by {by}")))?,
                at: clock,
            })
        })
        .collect()
}

/// The procedure of set `id`, if its procedure has started (`proc_game`): a bracket set's (the
/// event's), or a ladder set's stage rule (`proc_def`, fixed when it started).
pub async fn load(conn: &mut SqliteConnection, id: i64) -> Result<Option<Loaded>, sqlx::Error> {
    let link = super::bracket::link_of(conn, id).await?;
    let Some(row) = set_row(conn, id).await? else {
        return Ok(None);
    };
    if row.game == 0 {
        return Ok(None);
    }
    let def = match &link {
        Some(link) => link.ruleset.procedure(),
        None => {
            let json: Option<String> = sqlx::query_scalar("SELECT proc_def FROM ladder_sets WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
            match json.and_then(|j| serde_json::from_str::<Procedure>(&j).ok()) {
                Some(def) => def,
                None => return Ok(None),
            }
        }
    };
    let facts = facts(conn, &def, &row).await?;
    let moves = moves(conn, id, row.game).await?;
    Ok(Some(Loaded { link, def, row, facts, moves }))
}

/// Bumps set `id`'s revision: a change every client must see.
pub async fn bump(conn: &mut SqliteConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE ladder_sets SET proc_rev = proc_rev + 1 WHERE id = ?")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Appends `mv` (its `seq` and `at` are set here) to set `id`'s current game when `rev` is the
/// set's revision and the engine accepts it; the inner `Err` is the refusal (nothing written).
/// Runs on the caller's write transaction (`BEGIN IMMEDIATE`), so the check and the insert are
/// one step. `note` is kept with the move (P04: a timeout move). Answers the new state.
pub async fn append(
    conn: &mut SqliteConnection,
    id: i64,
    rev: i64,
    game_no: u8,
    mut mv: Mv,
    now: i64,
    note: Option<&str>,
) -> Result<Result<(Loaded, State), ProcError>, sqlx::Error> {
    let Some(mut l) = load(conn, id).await? else {
        return Ok(Err(ProcError::Done));
    };
    if l.row.state != "active" {
        return Ok(Err(ProcError::Done));
    }
    if rev != l.row.rev || game_no != l.row.game {
        return Ok(Err(ProcError::Stale));
    }
    mv.seq = l.moves.len() as u32;
    mv.at = l.row.clock(now);
    let before = l.state().ok();
    let st = match engine::apply(&l.def, &l.facts, &l.moves, mv) {
        Ok(st) => st,
        Err(e) => return Ok(Err(e)),
    };
    sqlx::query(
        "INSERT INTO procedure_moves (ladder_set, game_no, seq, slot, kind, value, by, at, clock, note)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(i64::from(l.row.game))
    .bind(i64::from(mv.seq))
    .bind(i64::from(mv.slot))
    .bind(mv.kind.as_str())
    .bind(i64::from(mv.value))
    .bind(mv.by.as_str())
    .bind(now)
    .bind(mv.at)
    .bind(note)
    .execute(&mut *conn)
    .await?;
    bump(conn, id).await?;
    l.moves.push(mv);
    l.row.rev += 1;
    // Two missed turns in a row: the player is treated as gone, and the set waits for them as
    // for a dropped game (armed once per run of misses).
    if mv.by == By::Auto && mv.slot <= 1 {
        let s = usize::from(mv.slot);
        let was = before.map_or(0, |b| b.missed[s]);
        if st.missed[s] == 2 && was < 2 {
            arm_rejoin(conn, &mut l, mv.slot, now).await?;
        }
    }
    tracing::info!(set = id, game = l.row.game, seq = mv.seq, kind = mv.kind.as_str(), by = mv.by.as_str(), slot = mv.slot, value = mv.value, note, "procedure move");
    Ok(Ok((l, st)))
}

/// Arms the set's rejoin wait (ingest.rs `settle`: past `rejoin_by` the set is forfeited by
/// `rejoin_side`) for `slot` and pauses the procedure's timers. `rejoin_game` is set to the set's
/// latest game, so `settle` neither re-arms a dropped game's wait over it nor clears it.
async fn arm_rejoin(conn: &mut SqliteConnection, l: &mut Loaded, slot: u8, now: i64) -> Result<(), sqlx::Error> {
    let by = now + i64::from(l.def.timers.rejoin_s);
    sqlx::query(
        "UPDATE ladder_sets SET rejoin_by = ?, rejoin_side = ?, rejoin_game = (
             SELECT id FROM ladder_games WHERE set_id = ?3 AND state IN ('counted', 'pending')
             ORDER BY first_seen_at DESC, id DESC LIMIT 1)
         WHERE id = ?3",
    )
    .bind(by)
    .bind(i64::from(slot))
    .bind(l.row.id)
    .execute(&mut *conn)
    .await?;
    l.row.rejoin = Some((by, slot, true));
    sync_pause(conn, l.row.id, now).await?;
    tracing::info!(set = l.row.id, slot, "procedure: two missed turns; the set waits for the player");
    Ok(())
}

/// An organiser's override of a set's procedure (S8): each but pause and resume is an organiser
/// move appended to the log (the log is never edited; `undo` voids the last player or auto move).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrgAction {
    Undo,
    SetStage(u16),
    /// The side (0 = a, 1 = b) that moves first in this game.
    SetFirst(u8),
    RestartGame,
    Pause,
    Resume,
    /// Seconds added to the current turn.
    Extend(u32),
}

/// Applies `action` to set `id`'s procedure. `Ok(Err(Done))` for a set with no procedure or one
/// that is over; another `ProcError` when the engine refuses the move.
pub async fn organiser(
    conn: &mut SqliteConnection,
    id: i64,
    action: OrgAction,
    now: i64,
) -> Result<Result<(), ProcError>, sqlx::Error> {
    let Some(l) = load(conn, id).await? else {
        return Ok(Err(ProcError::Done));
    };
    if l.row.state != "active" {
        return Ok(Err(ProcError::Done));
    }
    let (kind, value) = match action {
        OrgAction::Pause | OrgAction::Resume => {
            sqlx::query("UPDATE ladder_sets SET proc_org_pause = ? WHERE id = ?")
                .bind(action == OrgAction::Pause)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            sync_pause(conn, id, now).await?;
            return Ok(Ok(()));
        }
        OrgAction::Undo => (MvKind::Undo, 0),
        OrgAction::SetStage(s) => (MvKind::SetStage, i32::from(s)),
        OrgAction::SetFirst(side) => (MvKind::SetFirst, i32::from(side)),
        OrgAction::RestartGame => (MvKind::Restart, 0),
        OrgAction::Extend(secs) => (MvKind::Extend, i32::try_from(secs).unwrap_or(i32::MAX)),
    };
    let mv = Mv { seq: 0, slot: 0, kind, value, by: By::Organiser, at: 0 };
    Ok(append(conn, id, l.row.rev, l.row.game, mv, now, Some("organiser")).await?.map(|_| ()))
}

/// Starts or ends set `id`'s pause to match its organiser pause and rejoin wait; bumps the
/// revision on a change. Answers whether it is paused.
pub async fn sync_pause(conn: &mut SqliteConnection, id: i64, now: i64) -> Result<bool, sqlx::Error> {
    let Some(row) = set_row(conn, id).await? else {
        return Ok(false);
    };
    let want = row.org_pause || row.rejoin.is_some();
    match (want, row.paused_at) {
        (true, None) => {
            sqlx::query("UPDATE ladder_sets SET proc_paused_at = ? WHERE id = ?")
                .bind(now)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            bump(conn, id).await?;
        }
        (false, Some(at)) => {
            sqlx::query(
                "UPDATE ladder_sets SET proc_paused_total = proc_paused_total + ?, proc_paused_at = NULL
                 WHERE id = ?",
            )
            .bind((now - at).max(0))
            .bind(id)
            .execute(&mut *conn)
            .await?;
            bump(conn, id).await?;
        }
        _ => {}
    }
    Ok(want)
}

/// The draws of one game of one set: HMAC-SHA256(secret, `set|game|seq|purpose`), the first
/// eight bytes big-endian.
pub struct SetRolls<'a> {
    pub secret: &'a [u8],
    pub set: i64,
    pub game: u8,
}

impl SetRolls<'_> {
    pub fn roll(&self, purpose: &str, seq: u32) -> u64 {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.secret).expect("HMAC takes any key");
        mac.update(format!("{}|{}|{}|{}", self.set, self.game, seq, purpose).as_bytes());
        let out = mac.finalize().into_bytes();
        u64::from_be_bytes(out[..8].try_into().expect("32 bytes"))
    }
}

/// The plan's `rolls(secret, set_id, game_no)`.
pub fn rolls(secret: &[u8], set_id: i64, game_no: u8) -> SetRolls<'_> {
    SetRolls { secret, set: set_id, game: game_no }
}

/// Per set, a watch of its revision: a move or a tick wakes the long-polls waiting on it.
#[derive(Default)]
pub struct Hub(Mutex<HashMap<i64, watch::Sender<i64>>>);

impl Hub {
    /// A receiver for set `id`'s revision.
    pub fn subscribe(&self, id: i64) -> watch::Receiver<i64> {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(id).or_insert_with(|| watch::channel(-1).0).subscribe()
    }

    /// Set `id` is at revision `rev`: wakes its waiters when that is newer than the last one
    /// published (revisions only grow; a reader that read an older one does not move it back).
    pub fn publish(&self, id: i64, rev: i64) {
        let map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = map.get(&id) {
            tx.send_if_modified(|r| {
                let new = rev > *r;
                if new {
                    *r = rev;
                }
                new
            });
        }
    }

    /// Drops the watches of sets no longer in `keep` with no one waiting.
    pub fn prune(&self, keep: &[i64]) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|id, tx| keep.contains(id) || tx.receiver_count() > 0);
    }
}

/// The ladder's stage rule: game 1 on a random legal stage; every later game the previous game's
/// loser picks from the legal stages, not the stage of their own last win in the set (Dave's
/// stupid rule in Slippi ranked's last-win form). No strikes, bans or characters.
pub const LADDER_PRESET: &str = "random_then_loser_picks";

/// [`LADDER_PRESET`] over the ladder's legal stages, with `pick_secs` to pick.
pub fn ladder_def(cfg: &super::LadderConfig) -> Procedure {
    use bracket::procedure::{Clause, FirstMover, PoolRef, Pools, Step, Timers, Who};
    Procedure {
        preset: LADDER_PRESET.to_string(),
        version: 1,
        pools: Pools {
            starters: bracket::procedure::dedup(&cfg.legal_stages),
            counterpicks: vec![],
        },
        // No coin: nobody strikes, so nobody moves first.
        first_mover: FirstMover::Slot0,
        game1: vec![Step::RandomStage { pool: PoolRef::All, avoid_repeat: false }],
        later: vec![Step::Pick { who: Who::PrevLoser, pool: PoolRef::All, clause: Clause::LastWon }],
        agreements: Default::default(),
        timers: Timers { move_s: cfg.pick_secs.max(1), ..Timers::default() },
        on_timeout: Default::default(),
    }
}

/// Gives ladder set `id` the stage rule ([`ladder_def`] into `proc_def`) as it becomes active
/// (queue.rs, the ready check), when `[ladder] procedure_secret` is set. This is the rule's
/// cut-off: a set already active when the rule came in (the site updated, or the secret first
/// configured) keeps `proc_def` NULL and plays as before, so a game 1 under way is never judged
/// against a stage drawn after it started.
pub async fn assign_ladder_def(conn: &mut SqliteConnection, cfg: &super::LadderConfig, id: i64) -> Result<(), sqlx::Error> {
    if cfg.procedure_secret.is_none() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE ladder_sets SET proc_def = ? WHERE id = ? AND event_id IS NULL AND proc_def IS NULL
             AND proc_game = 0",
    )
    .bind(serde_json::to_string(&ladder_def(cfg)).expect("a procedure serializes"))
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// [`start_new_except`] with no set held back.
pub async fn start_new(conn: &mut SqliteConnection, cfg: &super::LadderConfig, now: i64) -> Result<Vec<i64>, sqlx::Error> {
    start_new_except(conn, cfg, now, &[]).await
}

/// Starts the procedure of every active set that has none yet (`proc_game` 0) and no game
/// recorded: a bracket set's (the event's), or a ladder set's stage rule (its `proc_def`, given
/// when it became active: [`assign_ladder_def`]). Game 1 begins now, and its first immediate move
/// (the coin, or the ladder's random stage) is made at once, so both players' first read already
/// shows it. A ladder set in `live` (its game is on the relay: a game 1 already being played) is
/// left for now. Nothing without `[ladder] procedure_secret`.
pub async fn start_new_except(
    conn: &mut SqliteConnection,
    cfg: &super::LadderConfig,
    now: i64,
    live: &[i64],
) -> Result<Vec<i64>, sqlx::Error> {
    let Some(secret) = cfg.procedure_secret.as_ref() else {
        return Ok(vec![]);
    };
    // Only a set with no game in yet: one already under way when the secret was configured (or
    // the site updated) would start at game 1's coin and strikes over its real score, and its
    // next game would be excluded as played on another stage. It finishes as before.
    let ids: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT id, event_id IS NULL FROM ladder_sets s WHERE state = 'active' AND proc_game = 0
             AND (event_id IS NOT NULL OR proc_def IS NOT NULL)
             AND NOT EXISTS (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id)",
    )
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = ids
        .into_iter()
        .filter(|(id, is_ladder)| !(*is_ladder && live.contains(id)))
        .map(|(id, _)| id)
        .collect();
    for id in &ids {
        // Clock time: nothing has paused this set yet.
        sqlx::query("UPDATE ladder_sets SET proc_game = 1, proc_since = ? - proc_paused_total WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        bump(conn, *id).await?;
        run_due(conn, secret.0.as_bytes(), *id, now).await?;
        tracing::info!(set = id, "procedure started");
    }
    Ok(ids)
}

/// Applies the site's due moves on set `id`: immediate ones (the coin, a random stage) and, past a
/// deadline, a timeout move for the player whose turn it is (`P04`). Nothing while the set is
/// paused or not active. Answers how many moves were made.
pub async fn run_due(conn: &mut SqliteConnection, secret: &[u8], id: i64, now: i64) -> Result<usize, sqlx::Error> {
    let mut made = 0;
    // A few in a row at most: a coin, then (much later) two characters timing out together.
    for _ in 0..8 {
        let Some(l) = load(conn, id).await? else {
            return Ok(made);
        };
        if l.row.state != "active" || l.row.paused_at.is_some() {
            return Ok(made);
        }
        let r = rolls(secret, id, l.row.game);
        let roll = |p: &str, seq: u32| r.roll(p, seq);
        let Some(mv) = engine::timeout_move(&l.def, &l.facts, &l.moves, engine::Rolls(&roll), l.row.clock(now)) else {
            return Ok(made);
        };
        let note = if matches!(mv.kind, MvKind::Coin | MvKind::RandomStage) { None } else { Some("P04") };
        match append(conn, id, l.row.rev, l.row.game, mv, now, note).await? {
            Ok(_) => made += 1,
            Err(e) => {
                tracing::warn!(set = id, error = %e, "procedure: a due move was refused");
                return Ok(made);
            }
        }
    }
    Ok(made)
}

/// The step kinds a client can show, from its `X-Procedure-Steps` header (`character,strike,...`).
pub fn parse_caps(header: &str) -> Vec<String> {
    let mut out: Vec<String> = header
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
        .take(16)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Records `slot`'s capabilities (`caps`, when the request carried the header) and its presence:
/// a player the set waits for (two missed turns, or a dropped game) is back. Bumps the revision
/// on a change.
pub async fn presence(
    conn: &mut SqliteConnection,
    id: i64,
    slot: u8,
    caps: Option<Vec<String>>,
    now: i64,
) -> Result<(), sqlx::Error> {
    let Some(row) = set_row(conn, id).await? else {
        return Ok(());
    };
    if let Some(caps) = caps {
        if row.caps[usize::from(slot)] != caps {
            let mut all = row.caps.clone();
            all[usize::from(slot)] = caps;
            sqlx::query("UPDATE ladder_sets SET proc_caps = ? WHERE id = ?")
                .bind(serde_json::to_string(&all).unwrap_or_default())
                .bind(id)
                .execute(&mut *conn)
                .await?;
            bump(conn, id).await?;
        }
    }
    if row.state == "active" && row.rejoin.is_some_and(|(_, side, _)| side == slot) {
        sqlx::query("UPDATE ladder_sets SET rejoin_by = NULL WHERE id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        sync_pause(conn, id, now).await?;
        tracing::info!(set = id, slot, "procedure: the player is back");
    }
    Ok(())
}

fn who(slot: u8, me: u8) -> &'static str {
    if slot == me {
        "me"
    } else {
        "opponent"
    }
}

/// Whether both sides' clients can show `kind` (immediate steps need nothing).
fn covered(caps: &[Vec<String>; 2], kind: Option<engine::StepKind>) -> bool {
    match kind {
        Some(k) if k.immediate() => caps.iter().all(|c| !c.is_empty()),
        Some(k) => caps.iter().all(|c| c.iter().any(|s| s == k.as_str())),
        None => caps.iter().all(|c| !c.is_empty()),
    }
}

/// A game excluded for its stage that the players may still keep (S6): `(game id, proc game,
/// keep_a, keep_b)`.
pub type KeepOffer = (i64, u8, bool, bool);

/// `ProcedureState` (docs/set-procedure.md) as player `me` (0 = side a) sees it at `now`.
/// `playing`: a live game of the set is being followed.
pub fn view_json(
    l: &Loaded,
    st: &State,
    me: u8,
    now: i64,
    playing: bool,
    keep: Option<KeepOffer>,
    site: &str,
) -> serde_json::Value {
    use engine::{CharCell, StageCell};
    use serde_json::json;
    let v = engine::view(st, me);
    let row = &l.row;
    let phase = match row.state.as_str() {
        "done" | "void" => "done",
        "disputed" => "review",
        _ if row.rejoin.is_some() => "rejoin_wait",
        _ if v.done && playing => "playing",
        _ if v.done => "ready",
        _ => "procedure",
    };
    let step = v.step.map(|s| {
        json!({
            "kind": s.kind.as_str(),
            "who": match s.slot {
                _ if s.kind.immediate() => "site",
                Some(slot) => who(slot, me),
                // Both declare: once one has, the step is the other's.
                None => match (v.chars[0], v.chars[1]) {
                    (CharCell::Waiting, CharCell::Waiting) => "both",
                    (CharCell::Waiting, _) => who(0, me),
                    _ => who(1, me),
                },
            },
            "left": s.left,
            "deadline": row.wall(s.deadline(), now),
            "timer_s": s.timer_s,
        })
    });
    let stages: Vec<serde_json::Value> = v
        .stages
        .iter()
        .map(|s| {
            let (state, by) = match s.cell {
                StageCell::Open => ("open", None),
                StageCell::OutOfPool => ("out_of_pool", None),
                StageCell::Struck { by } => ("struck", Some(who(by, me))),
                StageCell::Banned { by } => ("banned", Some(who(by, me))),
                StageCell::WonHere { slot } => ("won_here", Some(who(slot, me))),
                StageCell::Chosen => ("chosen", None),
            };
            let by = if s.by_organiser { Some("organiser") } else { by };
            let mut o = json!({"id": s.id, "state": state});
            if let Some(by) = by {
                o["by"] = json!(by);
            }
            o
        })
        .collect();
    let ch = |c: CharCell| match c {
        CharCell::Waiting => json!(null),
        CharCell::Declared(f) | CharCell::Open(f) => json!(f),
        CharCell::TimedOut => json!("timed_out"),
        CharCell::Hidden => json!("hidden"),
    };
    let (m, o) = (usize::from(me), usize::from(1 - me));
    let paused = if row.org_pause {
        json!({"by": "organiser", "since": row.paused_at})
    } else if row.rejoin.is_some() {
        json!({"by": "rejoin", "since": row.paused_at})
    } else {
        json!(null)
    };
    let rejoin = row
        .rejoin
        .map(|(until, side, _)| json!({"until": until, "side": who(side, me)}));
    let offers: Vec<serde_json::Value> = v
        .offers
        .iter()
        .map(|x| json!({"n": x.seq, "by": who(x.by, me), "stage": x.stage, "waive": x.stage.is_none()}))
        .collect();
    let keep = keep.map(|(_, game, ka, kb)| {
        let k = [ka, kb];
        json!({"game": game, "me": k[m], "opponent": k[o]})
    });
    json!({
        "set_id": row.id,
        "rev": row.rev,
        "game_no": l.facts.game_no,
        "best_of": row.best_of,
        "score": [row.wins[m], row.wins[o]],
        "phase": phase,
        "front": if covered(&row.caps, v.step.map(|s| s.kind)) { "game" } else { "web" },
        "step": step,
        "first_mover": v.first_mover.map(|f| who(f, me)),
        "missed": {"me": v.missed[m], "opponent": v.missed[o]},
        "stages": stages,
        "characters": {"me": ch(v.chars[m]), "opponent": ch(v.chars[o])},
        "chosen_stage": v.chosen_stage,
        "last_auto": v.last_auto.map(|a| json!({"kind": a.kind.as_str(), "who": who(a.slot, me)})),
        "by_organiser": v.by_organiser,
        "clause_dropped": v.clause_dropped,
        "offers": offers,
        "keep": keep,
        "paused": paused,
        "rejoin": rejoin,
        "procedure": {"preset": l.def.preset, "version": l.def.version},
        "agreements": {"stage": l.def.agreements.stage, "waive_clause": l.def.agreements.waive_clause},
        "web_url": format!("{}/ladder/sets/{}", site.trim_end_matches('/'), row.id),
        "stage_rule": l.link.is_none().then_some(l.def.preset.as_str()),
        "excluded_stages": excluded(&v),
    })
}

/// The stages the stage clause rules out of the current pick (`won_here`): for a ladder set, the
/// picker's last win (Dave's stupid rule).
fn excluded(st: &State) -> Vec<u16> {
    st.stages
        .iter()
        .filter(|s| matches!(s.cell, engine::StageCell::WonHere { .. }))
        .map(|s| s.id)
        .collect()
}

/// A ladder set's stage rule as the queue status' `matched` carries it (flattened into it), from
/// player `me`'s side (docs/ladder.md "The ladder's stage rule").
#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LadderStage {
    /// [`LADDER_PRESET`].
    pub stage_rule: String,
    /// The procedure revision (the set's `/procedure?rev=` long-poll).
    pub stage_rev: i64,
    /// The game the stage is for (1-based).
    pub stage_game: u8,
    /// The stage this game is played on; None while the loser is still picking.
    pub chosen_stage: Option<u16>,
    /// Who picks now: `me`, `opponent`, or None (game 1's random stage, or chosen already).
    pub picker: Option<&'static str>,
    /// When the pick times out and the site picks at random (unix seconds); None without a pick.
    pub pick_deadline: Option<i64>,
    /// Stages the picker may not pick (their last win in the set); empty without a pick. Sent to
    /// both players alike: it is the picker's exclusion, whoever reads it.
    pub excluded_stages: Vec<u16>,
    /// The procedure's `last_auto`, same shape: `{"kind": "pick", "who": "me" | "opponent"}` when
    /// `chosen_stage` is the site's random pick for a pick that timed out (`who` the player whose
    /// pick it was), None when the picker picked it, for game 1's random stage, and while picking.
    pub last_auto: Option<LastAutoRef>,
}

/// [`LadderStage::last_auto`]: the kind of the turn the site played (`pick`) and whose it was.
#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LastAutoRef {
    pub kind: &'static str,
    pub who: &'static str,
}

/// The stage rule of ladder set `id` as player `me` (0 = side a) sees it at `now`; None for a
/// bracket set or a ladder set without the rule (no `procedure_secret`, or active before the rule
/// came in: [`assign_ladder_def`]). A set under the rule whose procedure has not started yet
/// ([`pending_stage`]) has the rule with nothing chosen.
pub async fn ladder_stage(
    conn: &mut SqliteConnection,
    cfg: &super::LadderConfig,
    id: i64,
    me: u8,
    now: i64,
) -> Result<Option<LadderStage>, sqlx::Error> {
    let Some(l) = load(conn, id).await? else {
        // Without the secret nothing starts (`start_new_except`): no pending rule to wait for.
        if cfg.procedure_secret.is_none() {
            return Ok(None);
        }
        return pending_stage(conn, id).await;
    };
    if l.link.is_some() {
        return Ok(None);
    }
    let Ok(st) = l.state() else {
        return Ok(None);
    };
    let pick = st.step.filter(|s| s.kind == engine::StepKind::Pick);
    Ok(Some(LadderStage {
        stage_rule: l.def.preset.clone(),
        stage_rev: l.row.rev,
        stage_game: l.facts.game_no,
        chosen_stage: st.chosen_stage,
        picker: pick.and_then(|s| s.slot).map(|s| who(s, me)),
        pick_deadline: pick.map(|s| l.row.wall(s.deadline(), now)),
        excluded_stages: if pick.is_some() { excluded(&st) } else { vec![] },
        // As `view_json`'s: the rule's only turn is the pick, so its kind is `pick`.
        last_auto: st.last_auto.map(|a| LastAutoRef { kind: a.kind.as_str(), who: who(a.slot, me) }),
    }))
}

/// The pending window of ladder set `id`: active, given the rule ([`assign_ladder_def`]), not
/// started, no game in, i.e. a set [`start_new_except`] starts on a coming tick (held back while
/// its game is live on the relay). The status still carries the rule, at game 1 with nothing
/// chosen and no picker, so a client never reads such a set as one without the rule. None
/// otherwise; a set with a game in before it started never starts and plays as before.
async fn pending_stage(conn: &mut SqliteConnection, id: i64) -> Result<Option<LadderStage>, sqlx::Error> {
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT proc_def, proc_rev FROM ladder_sets s
         WHERE id = ? AND state = 'active' AND event_id IS NULL AND proc_game = 0 AND proc_def IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id)",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((def, rev)) = row else {
        return Ok(None);
    };
    let Ok(def) = serde_json::from_str::<Procedure>(&def) else {
        return Ok(None);
    };
    Ok(Some(LadderStage {
        stage_rule: def.preset,
        stage_rev: rev,
        stage_game: 1,
        chosen_stage: None,
        picker: None,
        pick_deadline: None,
        excluded_stages: vec![],
        last_auto: None,
    }))
}

/// The wrong-stage game of set `id` its players may still keep: the latest game excluded as
/// `wrong_stage` for the procedure game now running, with no later game in.
pub async fn keep_offer(conn: &mut SqliteConnection, id: i64, game: u8) -> Result<Option<KeepOffer>, sqlx::Error> {
    let row: Option<(i64, i64, i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, keep_a, keep_b, state, reason FROM ladder_games
         WHERE set_id = ? AND proc_game = ? ORDER BY first_seen_at DESC, id DESC LIMIT 1",
    )
    .bind(id)
    .bind(i64::from(game))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|(gid, ka, kb, st, reason)| {
        (st == "excluded" && reason.as_deref().is_some_and(|r| r.starts_with(WRONG_STAGE)))
            .then_some((gid, game, ka != 0, kb != 0))
    }))
}

/// The reason an excluded game's row starts with when it was played on another stage than the
/// procedure chose (P05).
pub const WRONG_STAGE: &str = "wrong_stage";

/// One tick of bracket set `id`'s procedure (from the queue's tick, in its transaction): the
/// pause follows the organiser pause and the rejoin wait, then the due moves are made. Answers
/// the set's revision for the long-polls (None without a procedure).
pub async fn tick_set(
    conn: &mut SqliteConnection,
    cfg: &super::LadderConfig,
    id: i64,
    now: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let Some(secret) = cfg.procedure_secret.as_ref() else {
        return Ok(None);
    };
    let Some(row) = set_row(conn, id).await? else {
        return Ok(None);
    };
    if row.game == 0 {
        return Ok(None);
    }
    sync_pause(conn, id, now).await?;
    run_due(conn, secret.0.as_bytes(), id, now).await?;
    Ok(set_row(conn, id).await?.map(|r| r.rev))
}

/// A game of a set with a procedure, checked against it ([`check_game`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameCheck {
    /// The procedure game it was played for; None: the set has no procedure (judged as before).
    pub proc_game: Option<u8>,
    /// Played on another stage than the procedure chose (P05): the excluded game's reason.
    pub wrong_stage: Option<String>,
    /// A fighter other than the declared one (P06): the review's detail. The game counts.
    pub character: Option<String>,
}

/// The review queue reason of a fighter other than the declared one.
pub const CHARACTER: &str = "Character";

/// Checks a game of set `id` on `stage`, with side a's and side b's fighters (external ids),
/// against the procedure of the game now running: the stage must be the chosen one (none chosen
/// yet is a wrong stage too), each declared fighter the one played (a game-1 declaration that
/// timed out is not checked). Nothing for a set without a procedure.
pub async fn check_game(
    conn: &mut SqliteConnection,
    id: i64,
    stage: u16,
    chars: [i64; 2],
) -> Result<GameCheck, sqlx::Error> {
    let Some(l) = load(conn, id).await? else {
        return Ok(GameCheck::default());
    };
    let Ok(st) = l.state() else {
        return Ok(GameCheck::default());
    };
    let mut out = GameCheck {
        proc_game: Some(l.row.game),
        ..GameCheck::default()
    };
    if st.chosen_stage != Some(stage) {
        out.wrong_stage = Some(format!(
            "{WRONG_STAGE}: played {stage}, chosen {}",
            st.chosen_stage.map_or_else(|| "none".to_string(), |s| s.to_string())
        ));
    }
    let off: Vec<String> = (0..2usize)
        .filter_map(|s| {
            let declared = st.chars[s].fighter()?;
            (i64::from(declared) != chars[s]).then(|| {
                format!("side {} declared {declared}, played {}", if s == 0 { "a" } else { "b" }, chars[s])
            })
        })
        .collect();
    if !off.is_empty() {
        out.character = Some(format!("character (P06): {}", off.join("; ")));
    }
    Ok(out)
}

/// After a new game of set `id` (`game`, a new row) is recorded, before it is settled: stores
/// the procedure game it was for and flags a fighter other than the declared one (sent to review
/// by [`review_counted`] once the game counts), and sends the set to the organiser's review for a
/// second wrong stage in the set (`Disputed`).
pub async fn after_game(conn: &mut SqliteConnection, id: i64, game: i64, check: &GameCheck) -> Result<(), sqlx::Error> {
    let Some(proc_game) = check.proc_game else {
        return Ok(());
    };
    let (state, reason): (String, Option<String>) =
        sqlx::query_as("SELECT state, reason FROM ladder_games WHERE id = ?")
            .bind(game)
            .fetch_one(&mut *conn)
            .await?;
    let flag = check.character.as_ref().filter(|_| state != "excluded");
    sqlx::query("UPDATE ladder_games SET proc_game = COALESCE(proc_game, ?), proc_flag = ? WHERE id = ?")
        .bind(i64::from(proc_game))
        .bind(flag)
        .bind(game)
        .execute(&mut *conn)
        .await?;
    bump(conn, id).await?;
    let wrong_stage = check
        .wrong_stage
        .as_ref()
        .filter(|_| reason.as_deref().is_some_and(|r| r.starts_with(WRONG_STAGE)));
    if let Some(ws) = wrong_stage {
        tracing::info!(set = id, game, %ws, "procedure: a game on another stage (P05)");
        let earlier: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ladder_games WHERE set_id = ? AND id <> ? AND reason LIKE 'wrong_stage%'",
        )
        .bind(id)
        .bind(game)
        .fetch_one(&mut *conn)
        .await?;
        if earlier >= 1 {
            super::bracket::to_review(conn, id, super::bracket::DISPUTED, "a second game on another stage than the procedure chose").await?;
        }
    }
    Ok(())
}

/// Counted games of set `id` flagged with a fighter other than the declared one (P06): each goes
/// to the organiser's review (`Character`) once, its detail kept in the game's reason. Called by
/// ingest.rs `settle` after counting.
pub async fn review_counted(conn: &mut SqliteConnection, id: i64) -> Result<(), sqlx::Error> {
    let flagged: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, proc_flag FROM ladder_games WHERE set_id = ? AND state = 'counted' AND proc_flag IS NOT NULL",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    for (game, detail) in flagged {
        sqlx::query(
            "UPDATE ladder_games SET proc_flag = NULL,
                 reason = CASE WHEN reason IS NULL THEN ?1 ELSE reason || '; ' || ?1 END
             WHERE id = ?2",
        )
        .bind(&detail)
        .bind(game)
        .execute(&mut *conn)
        .await?;
        tracing::info!(set = id, game, %detail, "procedure: a fighter other than the declared one");
        super::bracket::to_review(conn, id, CHARACTER, &detail).await?;
    }
    Ok(())
}

/// After set `id`'s games are counted (ingest.rs `settle`): when a new game counted, the next
/// game's procedure begins now. An excluded game (a desync, a tie, a wrong stage) changes nothing:
/// it is replayed on the same stage and characters.
pub async fn advance(conn: &mut SqliteConnection, id: i64, counted: usize, now: i64) -> Result<(), sqlx::Error> {
    let Some(row) = set_row(conn, id).await? else {
        return Ok(());
    };
    let next = u8::try_from(counted + 1).unwrap_or(u8::MAX);
    if row.game == 0 || next <= row.game {
        return Ok(());
    }
    sqlx::query("UPDATE ladder_sets SET proc_game = ?, proc_since = ? WHERE id = ?")
        .bind(i64::from(next))
        .bind(row.clock(now))
        .bind(id)
        .execute(&mut *conn)
        .await?;
    bump(conn, id).await?;
    tracing::info!(set = id, game = next, "procedure: next game");
    Ok(())
}

/// Player `slot` keeps the wrong-stage game of procedure game `game` of set `id`; once both have,
/// it counts (`agree`). Answers false when there is no such game to keep.
pub async fn keep(
    conn: &mut SqliteConnection,
    cfg: &super::LadderConfig,
    id: i64,
    game: u8,
    slot: u8,
    now: i64,
) -> Result<bool, sqlx::Error> {
    let Some(row) = set_row(conn, id).await? else {
        return Ok(false);
    };
    if row.state != "active" || row.game != game {
        return Ok(false);
    }
    let Some((gid, _, ka, kb)) = keep_offer(conn, id, game).await? else {
        return Ok(false);
    };
    let col = if slot == 0 { "keep_a" } else { "keep_b" };
    sqlx::query(sqlx::AssertSqlSafe(format!("UPDATE ladder_games SET {col} = 1 WHERE id = ?")))
        .bind(gid)
        .execute(&mut *conn)
        .await?;
    bump(conn, id).await?;
    let both = if slot == 0 { kb } else { ka };
    if both {
        sqlx::query(
            "UPDATE ladder_games SET state = 'pending', reason = 'wrong_stage, kept by both players (agree)'
             WHERE id = ? AND state = 'excluded'",
        )
        .bind(gid)
        .execute(&mut *conn)
        .await?;
        tracing::info!(set = id, game = gid, "procedure: a wrong-stage game kept by both players (agree)");
        super::ingest::settle(conn, cfg, id, now).await?;
    }
    Ok(true)
}
