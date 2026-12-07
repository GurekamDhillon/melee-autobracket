//! A set procedure's definition: the data an event's ruleset carries (`proto::Ruleset::procedure`).
//!
//! It lives here, beside the engine that runs it, because `proto` depends on this crate;
//! `proto::procedure` re-exports it and adds the presets built from a ruleset.

use serde::{Deserialize, Serialize};

/// The online six (FoD, PS, YS, DL, BF, FD): the only stages Slippi Direct plays.
pub const ONLINE_STAGES: [u16; 6] = [2, 3, 8, 28, 31, 32];

/// The TO steps of a set: game 1's and every later game's, the stage pools, the timers.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Procedure {
    pub preset: String,
    pub version: u16,
    pub pools: Pools,
    pub first_mover: FirstMover,
    pub game1: Vec<Step>,
    pub later: Vec<Step>,
    #[serde(default)]
    pub agreements: Agreements,
    #[serde(default)]
    pub timers: Timers,
    #[serde(default)]
    pub on_timeout: OnTimeout,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pools {
    pub starters: Vec<u16>,
    #[serde(default)]
    pub counterpicks: Vec<u16>,
}

/// Who strikes first in game 1: a coin toss by the site, or slot 0 (side a).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FirstMover {
    Coin,
    Slot0,
}

/// One step of a game's procedure. Encoded with its kind in `step`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// A character declaration: `who: both` lets both declare in either order; `blind` hides
    /// each declaration from the other player until both have declared.
    Character {
        who: Who,
        #[serde(default)]
        blind: bool,
    },
    /// Strikes over `pool`: turn `k` belongs to `first` when `k` is even, else to the other
    /// player, and strikes `pattern[k]` stages; the last stage left is chosen.
    Strike {
        pool: PoolRef,
        pattern: Vec<u8>,
        first: Who,
    },
    /// `who` bans `count` stages of `pool` (by best-of).
    Ban {
        who: Who,
        pool: PoolRef,
        count: PerBestOf,
    },
    /// `who` picks a stage of `pool`, not one the stage clause rules out.
    Pick {
        who: Who,
        pool: PoolRef,
        #[serde(default)]
        clause: Clause,
    },
    /// The site picks a stage of `pool` at random; with `avoid_repeat`, not one already played
    /// in the set (unless that leaves none).
    RandomStage {
        pool: PoolRef,
        #[serde(default)]
        avoid_repeat: bool,
    },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    Both,
    FirstMover,
    OtherMover,
    PrevWinner,
    PrevLoser,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoolRef {
    Starters,
    Counterpicks,
    /// Starters, then counterpicks.
    All,
}

/// The stage clause of a pick: none, no stage the picker has won on in this set (`any_won`),
/// or not the stage of the picker's last win (`last_won`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Clause {
    #[default]
    None,
    AnyWon,
    LastWon,
}

/// A count by the set's length: `bo3` for a best of 3 or less, `bo5` for longer sets.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PerBestOf {
    pub bo3: u8,
    pub bo5: u8,
}

impl PerBestOf {
    pub fn get(&self, best_of: u8) -> u8 {
        if best_of >= 5 {
            self.bo5
        } else {
            self.bo3
        }
    }
}

/// What both players may agree to (gentleman's): any legal stage, or to waive the clause.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Agreements {
    pub stage: bool,
    pub waive_clause: bool,
}

/// Seconds per strike, ban or pick (`move`), per character declaration (`character`), and the
/// return window after two missed turns (`rejoin`).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Timers {
    #[serde(rename = "move")]
    pub move_s: u16,
    #[serde(rename = "character")]
    pub character_s: u16,
    #[serde(rename = "rejoin")]
    pub rejoin_s: u16,
}

impl Default for Timers {
    fn default() -> Self {
        Timers {
            move_s: 20,
            character_s: 60,
            rejoin_s: 120,
        }
    }
}

/// What the site does when a turn's timer runs out: a random legal move for that player.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnTimeout {
    #[default]
    Random,
}

/// The strike pattern that leaves one of `n` stages: 1, then 2s, ending so the strikes sum to
/// `n - 1` (5 → 1-2-1, 7 → 1-2-2-1, 3 → 1-1).
pub fn strike_pattern(n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut remaining = n;
    while remaining > 1 {
        let k = if out.is_empty() {
            1
        } else {
            (remaining - 1).min(2)
        };
        out.push(k as u8);
        remaining -= k;
    }
    out
}

/// `list` with repeats dropped, in first-seen order.
pub fn dedup(list: &[u16]) -> Vec<u16> {
    let mut out: Vec<u16> = Vec::with_capacity(list.len());
    for s in list {
        if !out.contains(s) {
            out.push(*s);
        }
    }
    out
}

impl Procedure {
    /// The stages of `pool`, without repeats, in list order.
    pub fn pool(&self, pool: PoolRef) -> Vec<u16> {
        match pool {
            PoolRef::Starters => dedup(&self.pools.starters),
            PoolRef::Counterpicks => dedup(&self.pools.counterpicks),
            PoolRef::All => {
                let mut all = self.pools.starters.clone();
                all.extend_from_slice(&self.pools.counterpicks);
                dedup(&all)
            }
        }
    }

    /// Checks the definition against the event's legal stages, and the online six when the set
    /// is played over Slippi Direct (`direct`). The error names the field first
    /// (`procedure.pools.starters: ...`).
    pub fn validate(&self, legal: &[u16], direct: bool) -> Result<(), String> {
        if self.version == 0 {
            return Err("procedure.version must be at least 1".into());
        }
        if self.pools.starters.is_empty() {
            return Err("procedure.pools.starters must list at least one stage".into());
        }
        for (field, list) in [
            ("starters", &self.pools.starters),
            ("counterpicks", &self.pools.counterpicks),
        ] {
            if let Some(bad) = list.iter().find(|s| !legal.contains(s)) {
                return Err(format!(
                    "procedure.pools.{field}: stage {bad} is not in legal_stages"
                ));
            }
            if direct {
                if let Some(bad) = list.iter().find(|s| !ONLINE_STAGES.contains(s)) {
                    return Err(format!(
                        "procedure.pools.{field}: stage {bad} is not playable on Slippi Direct"
                    ));
                }
            }
        }
        if self.timers.move_s == 0 || self.timers.character_s == 0 || self.timers.rejoin_s == 0 {
            return Err("procedure.timers must all be at least 1 second".into());
        }
        for (field, steps, first) in [("game1", &self.game1, true), ("later", &self.later, false)] {
            self.validate_steps(field, steps, first)?;
        }
        Ok(())
    }

    fn validate_steps(&self, field: &str, steps: &[Step], game1: bool) -> Result<(), String> {
        let who_ok = |who: Who, both_ok: bool| -> Result<(), String> {
            match who {
                Who::Both if !both_ok => Err(format!("procedure.{field}: `both` cannot move here")),
                Who::PrevWinner | Who::PrevLoser if game1 => Err(format!(
                    "procedure.{field}: game 1 has no previous winner or loser"
                )),
                _ => Ok(()),
            }
        };
        let mut chosen = false;
        let mut declared: Vec<Who> = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let at = format!("procedure.{field}[{i}]");
            match step {
                Step::Character { who, .. } => {
                    who_ok(*who, true)?;
                    // Each player declares once per game.
                    if declared.contains(who)
                        || (*who == Who::Both && !declared.is_empty())
                        || declared.contains(&Who::Both)
                    {
                        return Err(format!("{at}: a player declares a character twice"));
                    }
                    declared.push(*who);
                }
                Step::Strike {
                    pool,
                    pattern,
                    first,
                } => {
                    who_ok(*first, false)?;
                    if chosen {
                        return Err(format!("{at}: the stage is already chosen"));
                    }
                    let n = self.pool(*pool).len();
                    if n == 0 {
                        return Err(format!("{at}: the pool is empty"));
                    }
                    let sum: usize = pattern.iter().map(|k| usize::from(*k)).sum();
                    if sum != n - 1 || pattern.contains(&0) {
                        return Err(format!(
                            "{at}: the strike pattern must sum to {} (the pool less one), not {sum}",
                            n - 1
                        ));
                    }
                    chosen = true;
                }
                Step::Ban { who, pool, count } => {
                    who_ok(*who, false)?;
                    if chosen {
                        return Err(format!("{at}: a ban after the stage is chosen"));
                    }
                    let n = self.pool(*pool).len();
                    if usize::from(count.bo3.max(count.bo5)) >= n.max(1) {
                        return Err(format!(
                            "{at}: bans must be fewer than the {n} stages of the pool"
                        ));
                    }
                }
                Step::Pick { who, pool, .. } => {
                    who_ok(*who, false)?;
                    if chosen {
                        return Err(format!("{at}: the stage is already chosen"));
                    }
                    if self.pool(*pool).is_empty() {
                        return Err(format!("{at}: the pool is empty"));
                    }
                    chosen = true;
                }
                Step::RandomStage { pool, .. } => {
                    if chosen {
                        return Err(format!("{at}: the stage is already chosen"));
                    }
                    if self.pool(*pool).is_empty() {
                        return Err(format!("{at}: the pool is empty"));
                    }
                    chosen = true;
                }
            }
        }
        if !chosen {
            return Err(format!(
                "procedure.{field}: no step chooses the stage (strike, pick or random_stage)"
            ));
        }
        Ok(())
    }
}
