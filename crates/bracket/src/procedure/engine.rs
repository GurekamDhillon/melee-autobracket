//! The procedure engine: pure and deterministic. The state of one game's procedure is
//! `replay(definition, set facts, moves)`; nothing else is stored. Randomness (the coin, random
//! stages, timeout moves) is not drawn here: the server draws it and records it in the move,
//! so a stored log replays the same everywhere. [`timeout_move`] takes the draws as [`Rolls`].
//!
//! Times are "procedure clock" seconds: the server's wall clock less the time the set was
//! paused, so a deadline (`since + timer`) stops while a set is paused.

use serde::{Deserialize, Serialize};

use super::def::{dedup, Clause, FirstMover, PoolRef, Procedure, Step, Who};

/// Facts about the set from its counted games, for the game being played (`game_no`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct SetFacts {
    pub best_of: u8,
    /// 1-based.
    pub game_no: u8,
    pub score: [u8; 2],
    /// The winner of the last counted game (None in game 1).
    pub prev_winner: Option<u8>,
    /// The stages each slot has won on in this set, in order of the games.
    pub won_on: [Vec<u16>; 2],
    /// The characters each slot played in the last counted game.
    pub last_chars: [Option<u8>; 2],
    /// Who moved first in game 1 (its coin), once known; None before game 1's coin.
    pub first_mover: Option<u8>,
    /// When this game's procedure began (clock seconds): the first step's timer counts from it.
    pub since: i64,
}

/// One logged move. `seq` is its index in this game's log.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mv {
    pub seq: u32,
    pub slot: u8,
    pub kind: MvKind,
    pub value: i32,
    pub by: By,
    pub at: i64,
}

/// The kinds of move. `value` is a stage id (strike, ban, pick, random_stage, offer,
/// set_stage), a character id (character; -1 for a timed-out declaration), a slot (coin,
/// set_first), an offer's `seq` (accept, decline), or seconds (extend).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MvKind {
    Coin,
    Character,
    Strike,
    Ban,
    Pick,
    RandomStage,
    /// Gentleman's: offer the stage `value`.
    Offer,
    /// Gentleman's: offer to waive the stage clause for this game's pick.
    Waive,
    Accept,
    Decline,
    /// Organiser: void the last player or auto move (not the coin).
    Undo,
    /// Organiser: the stage is `value`; this game's stage steps are over.
    SetStage,
    /// Organiser: `value` moves first; this game's steps start again.
    SetFirst,
    /// Organiser: this game's steps start again (the coin stays).
    Restart,
    /// Organiser: the current step gets `value` more seconds.
    Extend,
}

impl MvKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MvKind::Coin => "coin",
            MvKind::Character => "character",
            MvKind::Strike => "strike",
            MvKind::Ban => "ban",
            MvKind::Pick => "pick",
            MvKind::RandomStage => "random_stage",
            MvKind::Offer => "offer",
            MvKind::Waive => "waive",
            MvKind::Accept => "accept",
            MvKind::Decline => "decline",
            MvKind::Undo => "undo",
            MvKind::SetStage => "set_stage",
            MvKind::SetFirst => "set_first",
            MvKind::Restart => "restart",
            MvKind::Extend => "extend",
        }
    }

    pub fn parse(s: &str) -> Option<MvKind> {
        Some(match s {
            "coin" => MvKind::Coin,
            "character" => MvKind::Character,
            "strike" => MvKind::Strike,
            "ban" => MvKind::Ban,
            "pick" => MvKind::Pick,
            "random_stage" => MvKind::RandomStage,
            "offer" => MvKind::Offer,
            "waive" => MvKind::Waive,
            "accept" => MvKind::Accept,
            "decline" => MvKind::Decline,
            "undo" => MvKind::Undo,
            "set_stage" => MvKind::SetStage,
            "set_first" => MvKind::SetFirst,
            "restart" => MvKind::Restart,
            "extend" => MvKind::Extend,
            _ => return None,
        })
    }

    fn organiser(self) -> bool {
        matches!(
            self,
            MvKind::Undo | MvKind::SetStage | MvKind::SetFirst | MvKind::Restart | MvKind::Extend
        )
    }

    /// A turn of a player: what a timeout replaces and the missed-turn count is about.
    fn turn(self) -> bool {
        matches!(
            self,
            MvKind::Character | MvKind::Strike | MvKind::Ban | MvKind::Pick
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Player,
    Auto,
    Organiser,
}

impl By {
    pub fn as_str(self) -> &'static str {
        match self {
            By::Player => "player",
            By::Auto => "auto",
            By::Organiser => "organiser",
        }
    }

    pub fn parse(s: &str) -> Option<By> {
        Some(match s {
            "player" => By::Player,
            "auto" => By::Auto,
            "organiser" => By::Organiser,
            _ => return None,
        })
    }
}

/// The server's draws: `purpose` is the step kind (`coin`, `strike`, ...) and `seq` the move's
/// index, so every draw of a set is distinct and can be recomputed for an audit.
#[derive(Clone, Copy)]
pub struct Rolls<'a>(pub &'a dyn Fn(&str, u32) -> u64);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Coin,
    Character,
    Strike,
    Ban,
    Pick,
    RandomStage,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            StepKind::Coin => "coin",
            StepKind::Character => "character",
            StepKind::Strike => "strike",
            StepKind::Ban => "ban",
            StepKind::Pick => "pick",
            StepKind::RandomStage => "random_stage",
        }
    }

    fn move_kind(self) -> MvKind {
        match self {
            StepKind::Coin => MvKind::Coin,
            StepKind::Character => MvKind::Character,
            StepKind::Strike => MvKind::Strike,
            StepKind::Ban => MvKind::Ban,
            StepKind::Pick => MvKind::Pick,
            StepKind::RandomStage => MvKind::RandomStage,
        }
    }

    /// The site moves at once (no player's turn).
    pub fn immediate(self) -> bool {
        matches!(self, StepKind::Coin | StepKind::RandomStage)
    }
}

/// The current step: whose (`slot`; None = both, or the site), how many moves are left in this
/// turn, and its timer (`deadline()`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepState {
    pub kind: StepKind,
    pub slot: Option<u8>,
    pub left: u8,
    pub since: i64,
    pub timer_s: u16,
    /// Seconds an organiser added to this turn.
    pub extra: u32,
}

impl StepState {
    pub fn deadline(&self) -> i64 {
        self.since + i64::from(self.timer_s) + i64::from(self.extra)
    }

    /// Whether `slot` moves in this step.
    pub fn is_for(&self, slot: u8) -> bool {
        self.slot.is_none_or(|s| s == slot) && !self.kind.immediate()
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StageCell {
    Open,
    /// Not in the pool of this game's stage step.
    OutOfPool,
    Struck { by: u8 },
    Banned { by: u8 },
    /// Ruled out by the stage clause for `slot`'s pick.
    WonHere { slot: u8 },
    Chosen,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageSlot {
    pub id: u16,
    pub cell: StageCell,
    /// The cell was last changed by an organiser.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_organiser: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(tag = "state", content = "character", rename_all = "snake_case")]
pub enum CharCell {
    Waiting,
    /// Declared blind: shown only to its own player until both have declared ([`view`]).
    Declared(u8),
    Open(u8),
    /// The timer ran out in game 1: no declaration, the fighter played is not checked.
    TimedOut,
    /// [`view`] only: the opponent's blind declaration.
    Hidden,
}

impl CharCell {
    /// The declared fighter, if any (hidden or not).
    pub fn fighter(self) -> Option<u8> {
        match self {
            CharCell::Declared(c) | CharCell::Open(c) => Some(c),
            _ => None,
        }
    }
}

/// An open gentleman's offer: the stage `stage` (None: waive the stage clause) by `by`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub seq: u32,
    pub by: u8,
    pub stage: Option<u16>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastAuto {
    pub kind: StepKind,
    pub slot: u8,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub game_no: u8,
    /// None once the game's steps are done.
    pub step: Option<StepState>,
    pub first_mover: Option<u8>,
    /// The procedure's stages (starters, then counterpicks).
    pub stages: Vec<StageSlot>,
    pub chars: [CharCell; 2],
    pub chosen_stage: Option<u16>,
    /// Turns each slot missed in a row (timeout moves), this game.
    pub missed: [u8; 2],
    pub done: bool,
    /// The stage clause was dropped for this game's pick because it would leave no stage.
    pub clause_dropped: bool,
    /// Both agreed to waive the stage clause for this game.
    pub clause_waived: bool,
    pub offers: Vec<Offer>,
    /// The last move, when it was a timeout move for a player.
    pub last_auto: Option<LastAuto>,
    /// The last move was an organiser's.
    pub by_organiser: bool,
    /// The order the characters were declared in (slots), for the check after the game.
    pub char_order: Vec<u8>,
}

#[derive(thiserror::Error, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProcError {
    #[error("not your turn")]
    NotYourTurn,
    #[error("the stage is not in the pool")]
    NotInPool,
    #[error("the stage clause rules this stage out")]
    StageClause,
    #[error("the state has moved on")]
    Stale,
    #[error("the procedure is done")]
    Done,
    #[error("wrong kind of move for this step")]
    WrongKind,
    /// Only from `apply`: the stored log is itself invalid.
    #[error("stored move log is invalid")]
    BadHistory,
    /// The definition cannot run with these facts (e.g. no first mover in game 2).
    #[error("the procedure cannot run with these set facts")]
    BadDefinition,
}

impl ProcError {
    /// The code a 409 answer carries.
    pub fn code(self) -> &'static str {
        match self {
            ProcError::NotYourTurn => "not_your_turn",
            ProcError::NotInPool => "not_in_pool",
            ProcError::StageClause => "stage_clause",
            ProcError::Stale => "stale",
            ProcError::Done => "done",
            ProcError::WrongKind => "wrong_kind",
            ProcError::BadHistory => "bad_history",
            ProcError::BadDefinition => "bad_definition",
        }
    }
}

/// The highest external character id a player can declare (Ganondorf, 25).
pub const MAX_CHARACTER: i32 = 25;

/// The machine for one game: the steps, where it is in them, and the cells.
struct Machine<'a> {
    def: &'a Procedure,
    facts: &'a SetFacts,
    steps: &'a [Step],
    /// Index of the current step in `steps`; `steps.len()` when done. The coin is before it.
    idx: usize,
    coin_due: bool,
    /// Strike steps: the pattern turn.
    turn: usize,
    st: State,
}

impl<'a> Machine<'a> {
    fn new(def: &'a Procedure, facts: &'a SetFacts) -> Result<Machine<'a>, ProcError> {
        let game1 = facts.game_no <= 1;
        let steps: &[Step] = if game1 { &def.game1 } else { &def.later };
        let first_mover = facts.first_mover.or(match def.first_mover {
            FirstMover::Slot0 => Some(0),
            FirstMover::Coin => None,
        });
        if facts.prev_winner.is_some_and(|w| w > 1) || first_mover.is_some_and(|f| f > 1) {
            return Err(ProcError::BadDefinition);
        }
        let stages = def
            .pool(PoolRef::All)
            .into_iter()
            .map(|id| StageSlot {
                id,
                cell: StageCell::Open,
                by_organiser: false,
            })
            .collect();
        let mut m = Machine {
            def,
            facts,
            steps,
            idx: 0,
            coin_due: game1 && first_mover.is_none(),
            turn: 0,
            st: State {
                game_no: facts.game_no.max(1),
                step: None,
                first_mover,
                stages,
                chars: [CharCell::Waiting; 2],
                chosen_stage: None,
                missed: [0; 2],
                done: false,
                clause_dropped: false,
                clause_waived: false,
                offers: Vec::new(),
                last_auto: None,
                by_organiser: false,
                char_order: Vec::new(),
            },
        };
        m.enter(facts.since)?;
        Ok(m)
    }

    fn resolve(&self, who: Who) -> Result<u8, ProcError> {
        let r = match who {
            Who::Both => None,
            Who::FirstMover => self.st.first_mover,
            Who::OtherMover => self.st.first_mover.map(|f| 1 - f),
            Who::PrevWinner => self.facts.prev_winner,
            Who::PrevLoser => self.facts.prev_winner.map(|w| 1 - w),
        };
        r.ok_or(ProcError::BadDefinition)
    }

    fn cell(&self, id: u16) -> Option<StageCell> {
        self.st.stages.iter().find(|s| s.id == id).map(|s| s.cell)
    }

    fn set_cell(&mut self, id: u16, cell: StageCell) {
        if let Some(s) = self.st.stages.iter_mut().find(|s| s.id == id) {
            s.cell = cell;
            s.by_organiser = false;
        }
    }

    /// Open stages of `pool`, in list order.
    fn open_in(&self, pool: PoolRef) -> Vec<u16> {
        let ids = self.def.pool(pool);
        self.st
            .stages
            .iter()
            .filter(|s| ids.contains(&s.id) && s.cell == StageCell::Open)
            .map(|s| s.id)
            .collect()
    }

    fn choose(&mut self, id: u16) {
        self.set_cell(id, StageCell::Chosen);
        self.st.chosen_stage = Some(id);
        // Clause marks are only for the pick.
        for s in &mut self.st.stages {
            if matches!(s.cell, StageCell::WonHere { .. }) {
                s.cell = StageCell::Open;
            }
        }
    }

    /// Stages of the set the clause rules out for `picker`.
    fn clause_stages(&self, clause: Clause, picker: u8) -> Vec<u16> {
        let won = &self.facts.won_on[usize::from(picker)];
        match clause {
            Clause::None => vec![],
            Clause::AnyWon => dedup(won),
            Clause::LastWon => won.last().copied().into_iter().collect(),
        }
    }

    fn set_step(&mut self, kind: StepKind, slot: Option<u8>, left: u8, at: i64) {
        let timer_s = match kind {
            StepKind::Coin | StepKind::RandomStage => 0,
            StepKind::Character => self.def.timers.character_s,
            _ => self.def.timers.move_s,
        };
        self.st.step = Some(StepState {
            kind,
            slot,
            left,
            since: at,
            timer_s,
            extra: 0,
        });
    }

    /// Sets up the step at `idx`, skipping the ones with nothing to do.
    fn enter(&mut self, at: i64) -> Result<(), ProcError> {
        if self.coin_due {
            self.set_step(StepKind::Coin, None, 1, at);
            return Ok(());
        }
        loop {
            let Some(step) = self.steps.get(self.idx) else {
                self.st.step = None;
                self.st.done = true;
                return Ok(());
            };
            let stage_step = !matches!(step, Step::Character { .. });
            if stage_step && self.st.chosen_stage.is_some() {
                self.idx += 1;
                continue;
            }
            if let Some(pool) = match step {
                Step::Strike { pool, .. }
                | Step::Ban { pool, .. }
                | Step::Pick { pool, .. }
                | Step::RandomStage { pool, .. } => Some(*pool),
                Step::Character { .. } => None,
            } {
                let ids = self.def.pool(pool);
                for s in &mut self.st.stages {
                    if !ids.contains(&s.id) && s.cell == StageCell::Open {
                        s.cell = StageCell::OutOfPool;
                    }
                }
            }
            match step {
                Step::Character { who, .. } => {
                    if *who == Who::Both {
                        let left = self
                            .st
                            .chars
                            .iter()
                            .filter(|c| **c == CharCell::Waiting)
                            .count() as u8;
                        if left == 0 {
                            self.idx += 1;
                            continue;
                        }
                        self.set_step(StepKind::Character, None, left, at);
                    } else {
                        let slot = self.resolve(*who)?;
                        if self.st.chars[usize::from(slot)] != CharCell::Waiting {
                            self.idx += 1;
                            continue;
                        }
                        self.set_step(StepKind::Character, Some(slot), 1, at);
                    }
                }
                Step::Strike {
                    pool,
                    pattern,
                    first,
                } => {
                    let open = self.open_in(*pool);
                    if open.len() <= 1 {
                        if let Some(id) = open.first() {
                            self.choose(*id);
                        }
                        self.idx += 1;
                        continue;
                    }
                    let first = self.resolve(*first)?;
                    let slot = if self.turn % 2 == 0 { first } else { 1 - first };
                    let k = pattern.get(self.turn).copied().unwrap_or(1).max(1);
                    let left = usize::from(k).min(open.len() - 1) as u8;
                    self.set_step(StepKind::Strike, Some(slot), left, at);
                }
                Step::Ban { who, pool, count } => {
                    let open = self.open_in(*pool);
                    let n = usize::from(count.get(self.facts.best_of))
                        .min(open.len().saturating_sub(1));
                    if n == 0 {
                        self.idx += 1;
                        continue;
                    }
                    let slot = self.resolve(*who)?;
                    self.set_step(StepKind::Ban, Some(slot), n as u8, at);
                }
                Step::Pick { who, pool, clause } => {
                    let picker = self.resolve(*who)?;
                    let open = self.open_in(*pool);
                    if open.is_empty() {
                        self.idx += 1;
                        continue;
                    }
                    let ruled = if self.st.clause_waived {
                        vec![]
                    } else {
                        self.clause_stages(*clause, picker)
                    };
                    if open.iter().all(|s| ruled.contains(s)) {
                        self.st.clause_dropped = !ruled.is_empty();
                    } else {
                        for id in ruled {
                            if self.cell(id) == Some(StageCell::Open) && open.contains(&id) {
                                self.set_cell(id, StageCell::WonHere { slot: picker });
                            }
                        }
                    }
                    self.set_step(StepKind::Pick, Some(picker), 1, at);
                }
                Step::RandomStage { .. } => {
                    self.set_step(StepKind::RandomStage, None, 1, at);
                }
            }
            return Ok(());
        }
    }

    /// Stages the current step accepts, in list order.
    fn legal_stages(&self) -> Vec<u16> {
        let Some(step) = self.steps.get(self.idx) else {
            return vec![];
        };
        match step {
            Step::Strike { pool, .. } | Step::Ban { pool, .. } | Step::Pick { pool, .. } => {
                self.open_in(*pool)
            }
            Step::RandomStage { pool, avoid_repeat } => {
                let open = self.open_in(*pool);
                if !avoid_repeat {
                    return open;
                }
                let played: Vec<u16> = self.facts.won_on.iter().flatten().copied().collect();
                let fresh: Vec<u16> = open.iter().copied().filter(|s| !played.contains(s)).collect();
                if fresh.is_empty() {
                    open
                } else {
                    fresh
                }
            }
            Step::Character { .. } => vec![],
        }
    }

    /// A move of the current step (coin, character, strike, ban, pick, random stage).
    fn step_move(&mut self, mv: &Mv) -> Result<(), ProcError> {
        let Some(step) = self.st.step else {
            return Err(ProcError::Done);
        };
        if mv.kind != step.kind.move_kind() {
            return Err(ProcError::WrongKind);
        }
        if mv.slot > 1 {
            return Err(ProcError::NotYourTurn);
        }
        if step.kind.immediate() {
            if mv.by == By::Player {
                return Err(ProcError::NotYourTurn);
            }
        } else if step.slot.is_some_and(|s| s != mv.slot) {
            return Err(ProcError::NotYourTurn);
        }
        let stage = u16::try_from(mv.value).ok();
        match step.kind {
            StepKind::Coin => {
                if !(0..=1).contains(&mv.value) {
                    return Err(ProcError::WrongKind);
                }
                self.st.first_mover = Some(mv.value as u8);
                self.coin_due = false;
                self.enter(mv.at)
            }
            StepKind::Character => {
                let slot = usize::from(mv.slot);
                if self.st.chars[slot] != CharCell::Waiting {
                    return Err(ProcError::NotYourTurn);
                }
                let timed_out = mv.value == -1 && mv.by != By::Player;
                if !timed_out && !(0..=MAX_CHARACTER).contains(&mv.value) {
                    return Err(ProcError::WrongKind);
                }
                let blind = matches!(self.steps.get(self.idx), Some(Step::Character { blind: true, .. }));
                self.st.chars[slot] = if timed_out {
                    CharCell::TimedOut
                } else if blind {
                    CharCell::Declared(mv.value as u8)
                } else {
                    CharCell::Open(mv.value as u8)
                };
                if !timed_out {
                    self.st.char_order.push(mv.slot);
                }
                if step.left > 1 {
                    // Both declare: the other's timer keeps running.
                    if let Some(s) = &mut self.st.step {
                        s.left -= 1;
                    }
                    return Ok(());
                }
                for c in &mut self.st.chars {
                    if let CharCell::Declared(f) = *c {
                        *c = CharCell::Open(f);
                    }
                }
                self.idx += 1;
                self.enter(mv.at)
            }
            StepKind::Strike | StepKind::Ban | StepKind::Pick | StepKind::RandomStage => {
                let Some(id) = stage else {
                    return Err(ProcError::NotInPool);
                };
                if step.kind == StepKind::Pick
                    && matches!(self.cell(id), Some(StageCell::WonHere { .. }))
                {
                    return Err(ProcError::StageClause);
                }
                if !self.legal_stages().contains(&id) {
                    return Err(ProcError::NotInPool);
                }
                match step.kind {
                    StepKind::Pick | StepKind::RandomStage => {
                        self.choose(id);
                        self.idx += 1;
                        self.enter(mv.at)
                    }
                    StepKind::Strike => {
                        self.set_cell(id, StageCell::Struck { by: mv.slot });
                        let Some(Step::Strike { pool, .. }) = self.steps.get(self.idx) else {
                            return Err(ProcError::BadDefinition);
                        };
                        let open = self.open_in(*pool);
                        if open.len() == 1 {
                            self.choose(open[0]);
                            self.idx += 1;
                            self.turn = 0;
                        } else if step.left <= 1 {
                            self.turn += 1;
                        } else if let Some(s) = &mut self.st.step {
                            s.left -= 1;
                            s.since = mv.at;
                            return Ok(());
                        }
                        self.enter(mv.at)
                    }
                    _ => {
                        self.set_cell(id, StageCell::Banned { by: mv.slot });
                        if step.left <= 1 {
                            self.idx += 1;
                            return self.enter(mv.at);
                        }
                        if let Some(s) = &mut self.st.step {
                            s.left -= 1;
                            s.since = mv.at;
                        }
                        Ok(())
                    }
                }
            }
        }
    }

    fn stage_open(&self) -> bool {
        self.st.chosen_stage.is_none() && !self.coin_due && self.st.step.is_some()
    }

    /// Any move, in log order (organiser voiding is done by [`run`]).
    fn apply(&mut self, mv: &Mv) -> Result<(), ProcError> {
        if mv.kind.organiser() && mv.by != By::Organiser {
            return Err(ProcError::NotYourTurn);
        }
        if mv.slot > 1 {
            return Err(ProcError::NotYourTurn);
        }
        match mv.kind {
            MvKind::Offer | MvKind::Waive => {
                if mv.by != By::Player {
                    return Err(ProcError::WrongKind);
                }
                if !self.stage_open() {
                    return Err(ProcError::Done);
                }
                let stage = if mv.kind == MvKind::Offer {
                    if !self.def.agreements.stage {
                        return Err(ProcError::WrongKind);
                    }
                    let id = u16::try_from(mv.value).map_err(|_| ProcError::NotInPool)?;
                    // Only a stage still open: not struck, banned, out of the pool, won
                    // here, or already chosen.
                    if self.cell(id) != Some(StageCell::Open) {
                        return Err(ProcError::NotInPool);
                    }
                    Some(id)
                } else {
                    if !self.def.agreements.waive_clause || self.st.clause_waived {
                        return Err(ProcError::WrongKind);
                    }
                    None
                };
                // One open offer per player: a new one replaces theirs.
                self.st.offers.retain(|o| o.by != mv.slot);
                self.st.offers.push(Offer {
                    seq: mv.seq,
                    by: mv.slot,
                    stage,
                });
                Ok(())
            }
            MvKind::Accept | MvKind::Decline => {
                if mv.by != By::Player {
                    return Err(ProcError::WrongKind);
                }
                let Some(pos) = self.st.offers.iter().position(|o| i64::from(o.seq) == i64::from(mv.value)) else {
                    return Err(ProcError::Stale);
                };
                let offer = self.st.offers[pos];
                if offer.by == mv.slot {
                    return Err(ProcError::NotYourTurn);
                }
                self.st.offers.remove(pos);
                if mv.kind == MvKind::Decline {
                    return Ok(());
                }
                if !self.stage_open() {
                    return Err(ProcError::Done);
                }
                match offer.stage {
                    Some(id) => self.force_stage(id, mv.at),
                    None => {
                        self.st.clause_waived = true;
                        // A pick under way loses its clause marks.
                        for s in &mut self.st.stages {
                            if matches!(s.cell, StageCell::WonHere { .. }) {
                                s.cell = StageCell::Open;
                            }
                        }
                        self.st.clause_dropped = false;
                        Ok(())
                    }
                }
            }
            MvKind::SetStage => {
                let id = u16::try_from(mv.value).map_err(|_| ProcError::NotInPool)?;
                if self.cell(id).is_none() {
                    return Err(ProcError::NotInPool);
                }
                if self.st.chosen_stage.is_some() {
                    for s in &mut self.st.stages {
                        if s.cell == StageCell::Chosen {
                            s.cell = StageCell::Open;
                        }
                    }
                    self.st.chosen_stage = None;
                }
                self.force_stage(id, mv.at)?;
                if let Some(s) = self.st.stages.iter_mut().find(|s| s.id == id) {
                    s.by_organiser = true;
                }
                Ok(())
            }
            MvKind::SetFirst => {
                if !(0..=1).contains(&mv.value) {
                    return Err(ProcError::WrongKind);
                }
                self.st.first_mover = Some(mv.value as u8);
                self.coin_due = false;
                self.enter(mv.at)
            }
            MvKind::Restart => Ok(()),
            MvKind::Extend => {
                let Some(s) = &mut self.st.step else {
                    return Err(ProcError::Done);
                };
                s.extra += u32::try_from(mv.value).map_err(|_| ProcError::WrongKind)?;
                Ok(())
            }
            MvKind::Undo => Err(ProcError::WrongKind),
            _ => self.step_move(mv),
        }
    }

    /// The stage is `id`; the stage steps of this game are over.
    fn force_stage(&mut self, id: u16, at: i64) -> Result<(), ProcError> {
        self.choose(id);
        self.st.offers.clear();
        // Skip to the next step that is not a stage step (the coin, if due, still comes first).
        if !self.coin_due {
            if let Some(Step::Character { .. }) = self.steps.get(self.idx) {
                // A character step under way stays.
                return Ok(());
            }
            self.idx += 1;
            self.turn = 0;
            self.enter(at)?;
        }
        Ok(())
    }
}

/// The live moves of a log: what an `undo` voids and a `restart` / `set_first` wipes is gone,
/// and `undo` itself is not a move of the machine.
fn live_moves(moves: &[Mv]) -> Result<Vec<Mv>, ProcError> {
    let mut live: Vec<Mv> = Vec::new();
    for mv in moves {
        match mv.kind {
            MvKind::Undo => {
                if mv.by != By::Organiser {
                    return Err(ProcError::NotYourTurn);
                }
                let Some(pos) = live
                    .iter()
                    .rposition(|m| m.by != By::Organiser && m.kind != MvKind::Coin)
                else {
                    return Err(ProcError::WrongKind);
                };
                live.remove(pos);
            }
            MvKind::Restart | MvKind::SetFirst => {
                live.retain(|m| m.kind == MvKind::Coin);
                live.push(*mv);
            }
            _ => live.push(*mv),
        }
    }
    Ok(live)
}

fn run(def: &Procedure, facts: &SetFacts, moves: &[Mv]) -> Result<State, ProcError> {
    for (i, mv) in moves.iter().enumerate() {
        if mv.seq as usize != i {
            return Err(ProcError::Stale);
        }
    }
    let live = live_moves(moves)?;
    let mut m = Machine::new(def, facts)?;
    for mv in &live {
        m.apply(mv)?;
        if mv.kind.turn() {
            let s = usize::from(mv.slot);
            match mv.by {
                By::Player => m.st.missed[s] = 0,
                By::Auto => m.st.missed[s] = m.st.missed[s].saturating_add(1),
                By::Organiser => {}
            }
        }
    }
    if let Some(last) = moves.last() {
        // An organiser's move restarts the current turn's timer, and is shown as theirs.
        m.st.by_organiser = last.by == By::Organiser;
        if last.by == By::Organiser && last.kind != MvKind::Extend {
            if let Some(s) = &mut m.st.step {
                s.since = s.since.max(last.at);
            }
        }
        m.st.last_auto = match (last.by, last.kind) {
            (By::Auto, k) if k.turn() => Some(LastAuto {
                kind: match k {
                    MvKind::Character => StepKind::Character,
                    MvKind::Strike => StepKind::Strike,
                    MvKind::Ban => StepKind::Ban,
                    _ => StepKind::Pick,
                },
                slot: last.slot,
            }),
            _ => None,
        };
    }
    Ok(m.st)
}

/// The state after `moves` (this game's log, in `seq` order).
pub fn replay(def: &Procedure, facts: &SetFacts, moves: &[Mv]) -> Result<State, ProcError> {
    run(def, facts, moves)
}

/// The state after `moves` and `next`: an invalid stored log is `BadHistory`, an illegal
/// `next` keeps its own error, and `next.seq` other than the log's length is `Stale`.
pub fn apply(
    def: &Procedure,
    facts: &SetFacts,
    moves: &[Mv],
    next: Mv,
) -> Result<State, ProcError> {
    match run(def, facts, moves) {
        Ok(_) => {}
        Err(ProcError::BadDefinition) => return Err(ProcError::BadDefinition),
        Err(_) => return Err(ProcError::BadHistory),
    }
    if next.seq as usize != moves.len() {
        return Err(ProcError::Stale);
    }
    let mut all = moves.to_vec();
    all.push(next);
    run(def, facts, &all)
}

/// The site's move when the current step is due: the coin or a random stage at once, or a
/// random legal move for the player whose timer ran out (`now > deadline`). A timed-out
/// character keeps the last game's fighter, or is `-1` (timed out) in game 1. None when nothing
/// is due.
pub fn timeout_move(
    def: &Procedure,
    facts: &SetFacts,
    moves: &[Mv],
    rolls: Rolls,
    now: i64,
) -> Option<Mv> {
    let live = live_moves(moves).ok()?;
    let mut m = Machine::new(def, facts).ok()?;
    for mv in &live {
        m.apply(mv).ok()?;
    }
    // The deadline as `replay` reports it (an organiser's last move restarts the timer).
    let st = run(def, facts, moves).ok()?;
    let step = st.step?;
    if !step.kind.immediate() && now <= step.deadline() {
        return None;
    }
    let seq = moves.len() as u32;
    let roll = |purpose: &str| (rolls.0)(purpose, seq);
    let (slot, value) = match step.kind {
        StepKind::Coin => (0, (roll("coin") & 1) as i32),
        StepKind::Character => {
            let slot = step
                .slot
                .or_else(|| (0..2u8).find(|s| st.chars[usize::from(*s)] == CharCell::Waiting))?;
            let value = if st.game_no <= 1 {
                -1
            } else {
                facts.last_chars[usize::from(slot)].map_or(-1, i32::from)
            };
            (slot, value)
        }
        k => {
            let legal: Vec<u16> = m
                .legal_stages()
                .into_iter()
                .filter(|id| m.cell(*id) == Some(StageCell::Open))
                .collect();
            if legal.is_empty() {
                return None;
            }
            let pick = legal[(roll(k.as_str()) % legal.len() as u64) as usize];
            (step.slot.unwrap_or(0), i32::from(pick))
        }
    };
    Some(Mv {
        seq,
        slot,
        kind: step.kind.move_kind(),
        value,
        by: By::Auto,
        at: now,
    })
}

/// The state as `me` may see it: the opponent's blind declaration is `Hidden` until both have
/// declared.
pub fn view(state: &State, me: u8) -> State {
    let mut v = state.clone();
    let opp = usize::from(1 - me.min(1));
    if let CharCell::Declared(_) = v.chars[opp] {
        v.chars[opp] = CharCell::Hidden;
    }
    v
}
