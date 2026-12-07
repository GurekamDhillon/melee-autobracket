//! Shared helpers for the procedure tests, and the test vectors (`vectors()`) that
//! `tests/vectors/procedure.json` is generated from.
#![allow(dead_code)]

use bracket::procedure::*;
use serde::Serialize;

/// The `melee-standard` preset over the default ruleset, as `proto::procedure::preset` builds
/// it (written out here: this crate cannot use proto's presets).
pub const STANDARD: &str = r#"{
  "preset": "melee-standard", "version": 1,
  "pools": {"starters": [31, 8, 28, 32, 2], "counterpicks": [3]},
  "first_mover": "coin",
  "game1": [
    {"step": "character", "who": "both", "blind": true},
    {"step": "strike", "pool": "starters", "pattern": [1, 2, 1], "first": "first_mover"}
  ],
  "later": [
    {"step": "ban", "who": "prev_winner", "pool": "all", "count": {"bo3": 1, "bo5": 0}},
    {"step": "pick", "who": "prev_loser", "pool": "all", "clause": "any_won"},
    {"step": "character", "who": "prev_winner"},
    {"step": "character", "who": "prev_loser"}
  ],
  "agreements": {"stage": true, "waive_clause": true},
  "timers": {"move": 20, "character": 60, "rejoin": 120},
  "on_timeout": "random"
}"#;

pub fn standard() -> Procedure {
    serde_json::from_str(STANDARD).unwrap()
}

pub fn ladder_random() -> Procedure {
    let random = Step::RandomStage {
        pool: PoolRef::All,
        avoid_repeat: false,
    };
    Procedure {
        preset: "ladder-random".into(),
        version: 1,
        pools: Pools {
            starters: vec![2, 3, 8, 28, 31, 32],
            counterpicks: vec![],
        },
        first_mover: FirstMover::Slot0,
        game1: vec![random.clone()],
        later: vec![random],
        agreements: Agreements::default(),
        timers: Timers::default(),
        on_timeout: OnTimeout::Random,
    }
}

/// Game 1 is strikes over `starters` only, slot 0 first; later games the loser picks freely.
pub fn strikes_only(starters: &[u16]) -> Procedure {
    Procedure {
        preset: "custom".into(),
        version: 1,
        pools: Pools {
            starters: starters.to_vec(),
            counterpicks: vec![],
        },
        first_mover: FirstMover::Slot0,
        game1: vec![Step::Strike {
            pool: PoolRef::Starters,
            pattern: strike_pattern(dedup(starters).len()),
            first: Who::FirstMover,
        }],
        later: vec![Step::Pick {
            who: Who::PrevLoser,
            pool: PoolRef::All,
            clause: Clause::None,
        }],
        agreements: Agreements::default(),
        timers: Timers::default(),
        on_timeout: OnTimeout::Random,
    }
}

/// Later games: the loser picks from `starters + counterpicks` under `any_won`.
pub fn strikes_then_pick(starters: &[u16], counterpicks: &[u16]) -> Procedure {
    let mut p = strikes_only(starters);
    p.pools.counterpicks = counterpicks.to_vec();
    p.later = vec![Step::Pick {
        who: Who::PrevLoser,
        pool: PoolRef::All,
        clause: Clause::AnyWon,
    }];
    p
}

pub fn game1() -> SetFacts {
    SetFacts {
        best_of: 3,
        game_no: 1,
        ..SetFacts::default()
    }
}

/// Game `game_no` of a best of `best_of`; `prev_winner` won the last game; `won_on` per slot.
pub fn later(best_of: u8, game_no: u8, prev_winner: u8, won_on: [Vec<u16>; 2]) -> SetFacts {
    SetFacts {
        best_of,
        game_no,
        score: [won_on[0].len() as u8, won_on[1].len() as u8],
        prev_winner: Some(prev_winner),
        won_on,
        last_chars: [None, None],
        first_mover: Some(0),
        since: 0,
    }
}

/// A player's move.
pub fn pmv(seq: usize, slot: u8, kind: MvKind, value: impl Into<i32>) -> Mv {
    Mv {
        seq: seq as u32,
        slot,
        kind,
        value: value.into(),
        by: By::Player,
        at: 0,
    }
}

/// An organiser's move.
pub fn omv(seq: usize, kind: MvKind, value: i32) -> Mv {
    Mv {
        seq: seq as u32,
        slot: 0,
        kind,
        value,
        by: By::Organiser,
        at: 0,
    }
}

/// Game 1's coin: `first` moves first.
pub fn coin(first: u8) -> Mv {
    Mv {
        seq: 0,
        slot: 0,
        kind: MvKind::Coin,
        value: i32::from(first),
        by: By::Auto,
        at: 0,
    }
}

/// The open stages, in list order.
pub fn open(st: &State) -> Vec<u16> {
    st.stages
        .iter()
        .filter(|s| s.cell == StageCell::Open)
        .map(|s| s.id)
        .collect()
}

/// `moves` plus both players' blind declarations (slot 0: `c0`, slot 1: `c1`).
pub fn declare_both(def: &Procedure, f: &SetFacts, mut moves: Vec<Mv>, c0: u8, c1: u8) -> Vec<Mv> {
    for (slot, c) in [(0u8, c0), (1, c1)] {
        let m = pmv(moves.len(), slot, MvKind::Character, c);
        apply(def, f, &moves, m).unwrap();
        moves.push(m);
    }
    moves
}

/// A test vector: a definition, the set facts, moves (each accepted, or refused with a 409
/// code and left out of the log), and the state after the accepted ones.
#[derive(Serialize)]
pub struct Vector {
    pub name: &'static str,
    pub def: Procedure,
    pub facts: SetFacts,
    #[serde(serialize_with = "ser_moves")]
    pub moves: Vec<(Mv, Result<(), &'static str>)>,
    pub end: State,
}

fn ser_moves<S: serde::Serializer>(
    moves: &[(Mv, Result<(), &'static str>)],
    s: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Line<'a> {
        #[serde(rename = "move")]
        mv: &'a Mv,
        #[serde(skip_serializing_if = "Option::is_none")]
        refused: Option<&'a str>,
    }
    s.collect_seq(moves.iter().map(|(mv, r)| Line {
        mv,
        refused: r.err(),
    }))
}

fn ok(m: Mv) -> (Mv, Result<(), &'static str>) {
    (m, Ok(()))
}

fn no(m: Mv, code: &'static str) -> (Mv, Result<(), &'static str>) {
    (m, Err(code))
}

/// Builds a vector's end state by replaying the accepted moves.
fn vector(
    name: &'static str,
    def: Procedure,
    facts: SetFacts,
    moves: Vec<(Mv, Result<(), &'static str>)>,
) -> Vector {
    let log: Vec<Mv> = moves
        .iter()
        .filter(|(_, r)| r.is_ok())
        .map(|(m, _)| *m)
        .collect();
    let end = replay(&def, &facts, &log).unwrap();
    Vector {
        name,
        def,
        facts,
        moves,
        end,
    }
}

/// The engine's test vectors. Re-expressed from the game's netplay lobby tests (lobby.rs:
/// game 1 blind picks and strikes, game 2 ban, pick and characters in order), plus the stage
/// clause and a timed-out game 1. Each move's `seq` is the log length when it is sent.
pub fn vectors() -> Vec<Vector> {
    let s = standard();
    let mut out = Vec::new();

    // Game 1: the coin gives slot 1 the first strike; blind picks either order.
    out.push(vector(
        "game1_blind_picks_and_strikes_1_2_1",
        s.clone(),
        game1(),
        vec![
            ok(coin(1)),
            ok(pmv(1, 0, MvKind::Character, 2)),
            no(pmv(2, 0, MvKind::Character, 3), "not_your_turn"),
            no(pmv(2, 0, MvKind::Strike, 31), "wrong_kind"),
            ok(pmv(2, 1, MvKind::Character, 9)),
            no(pmv(3, 0, MvKind::Strike, 31), "not_your_turn"),
            ok(pmv(3, 1, MvKind::Strike, 31)),
            no(pmv(4, 0, MvKind::Strike, 3), "not_in_pool"),
            ok(pmv(4, 0, MvKind::Strike, 8)),
            no(pmv(4, 0, MvKind::Strike, 28), "stale"),
            ok(pmv(5, 0, MvKind::Strike, 28)),
            ok(pmv(6, 1, MvKind::Strike, 32)),
            no(pmv(7, 1, MvKind::Strike, 2), "done"),
        ],
    ));

    // Game 2 of a best of 3: slot 1 won game 1 on FoD; it bans 1, slot 0 counterpicks PS,
    // then slot 1 declares, then slot 0.
    out.push(vector(
        "game2_ban_pick_characters_in_order",
        s.clone(),
        later(3, 2, 1, [vec![], vec![2]]),
        vec![
            no(pmv(0, 0, MvKind::Ban, 31), "not_your_turn"),
            ok(pmv(0, 1, MvKind::Ban, 31)),
            no(pmv(1, 0, MvKind::Pick, 31), "not_in_pool"),
            ok(pmv(1, 0, MvKind::Pick, 3)),
            no(pmv(2, 0, MvKind::Character, 0), "not_your_turn"),
            ok(pmv(2, 1, MvKind::Character, 20)),
            ok(pmv(3, 0, MvKind::Character, 0)),
        ],
    ));

    // Game 3: slot 0 lost game 2 and won game 1 on BF; it may not pick BF.
    out.push(vector(
        "game3_stage_clause_any_won",
        s.clone(),
        later(3, 3, 1, [vec![31], vec![3]]),
        vec![
            ok(pmv(0, 1, MvKind::Ban, 32)),
            no(pmv(1, 0, MvKind::Pick, 31), "stage_clause"),
            ok(pmv(1, 0, MvKind::Pick, 8)),
        ],
    ));

    // A best of 5: no ban, the loser picks at once.
    out.push(vector(
        "bo5_game2_no_ban",
        s.clone(),
        later(5, 2, 0, [vec![28], vec![]]),
        vec![
            no(pmv(0, 0, MvKind::Ban, 31), "wrong_kind"),
            ok(pmv(0, 1, MvKind::Pick, 32)),
        ],
    ));

    // Game 1 with both characters timed out, then a random strike for slot 0.
    let t = |seq: usize, slot: u8, kind: MvKind, value: i32| Mv {
        seq: seq as u32,
        slot,
        kind,
        value,
        by: By::Auto,
        at: 61,
    };
    out.push(vector(
        "game1_timeouts",
        s,
        game1(),
        vec![
            ok(coin(0)),
            ok(t(1, 0, MvKind::Character, -1)),
            ok(t(2, 1, MvKind::Character, -1)),
            ok(t(3, 0, MvKind::Strike, 28)),
        ],
    ));
    out
}
