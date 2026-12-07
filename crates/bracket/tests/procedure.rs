//! The procedure engine (`bracket::procedure`): the old `stages.rs` cases re-expressed, the TO
//! rules (coin, 1-2-1, bans per best-of, stage clause, character order, blind picks), timeouts
//! and missed turns, organiser moves and gentleman's offers. `vectors()` is shared with the
//! test-vector file check (`procedure_vectors.rs`).

mod common;

use bracket::procedure::*;
use common::*;

/// Strikes the first open stage of the pool until done; returns `(slot, left)` before each.
fn run_strikes(starters: &[u16]) -> (Vec<(u8, u8)>, State) {
    let def = strikes_only(starters);
    let facts = game1();
    let mut moves = Vec::new();
    let mut seen = Vec::new();
    let mut st = replay(&def, &facts, &moves).unwrap();
    while let Some(step) = st.step {
        assert_eq!(step.kind, StepKind::Strike);
        let slot = step.slot.unwrap();
        seen.push((slot, step.left));
        let id = open(&st)[0];
        let m = pmv(moves.len(), slot, MvKind::Strike, id);
        st = apply(&def, &facts, &moves, m).unwrap();
        moves.push(m);
    }
    (seen, st)
}

#[test]
fn five_starters_strike_1_2_1() {
    let (seen, st) = run_strikes(&[31, 32, 28, 3, 8]);
    assert_eq!(seen, vec![(0, 1), (1, 2), (1, 1), (0, 1)]);
    assert_eq!(st.chosen_stage, Some(8));
    assert!(st.done);
    let struck: Vec<u16> = st
        .stages
        .iter()
        .filter(|s| matches!(s.cell, StageCell::Struck { .. }))
        .map(|s| s.id)
        .collect();
    assert_eq!(struck, vec![31, 32, 28, 3]);
}

#[test]
fn three_and_seven_starters() {
    let (seen, st) = run_strikes(&[31, 32, 28]);
    assert_eq!(seen, vec![(0, 1), (1, 1)]);
    assert_eq!(st.chosen_stage, Some(28));
    let (seen, st) = run_strikes(&[1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(seen, vec![(0, 1), (1, 2), (1, 1), (0, 2), (0, 1), (1, 1)]);
    assert_eq!(st.chosen_stage, Some(7));
}

#[test]
fn two_and_four_starters() {
    let (seen, st) = run_strikes(&[9, 10]);
    assert_eq!(seen, vec![(0, 1)]);
    assert_eq!(st.chosen_stage, Some(10));
    let (seen, st) = run_strikes(&[1, 2, 3, 4]);
    assert_eq!(seen, vec![(0, 1), (1, 2), (1, 1)]);
    assert_eq!(st.chosen_stage, Some(4));
}

#[test]
fn one_starter_is_chosen_at_once() {
    let def = strikes_only(&[31]);
    let st = replay(&def, &game1(), &[]).unwrap();
    assert_eq!((st.chosen_stage, st.step, st.done), (Some(31), None, true));
    assert_eq!(
        apply(&def, &game1(), &[], pmv(0, 0, MvKind::Strike, 31)),
        Err(ProcError::Done)
    );
}

#[test]
fn duplicate_starters_count_once() {
    let (seen, st) = run_strikes(&[31, 31, 32, 32, 28]);
    assert_eq!(seen, vec![(0, 1), (1, 1)]);
    assert_eq!(st.chosen_stage, Some(28));
}

#[test]
fn strikes_in_any_order() {
    let def = strikes_only(&[10, 20, 30, 40, 50]);
    let h = [
        pmv(0, 0, MvKind::Strike, 30),
        pmv(1, 1, MvKind::Strike, 50),
        pmv(2, 1, MvKind::Strike, 10),
        pmv(3, 0, MvKind::Strike, 40),
    ];
    let st = replay(&def, &game1(), &h).unwrap();
    assert_eq!(st.chosen_stage, Some(20));
    let st = replay(&def, &game1(), &h[..2]).unwrap();
    assert_eq!(open(&st), vec![10, 20, 40]);
}

#[test]
fn strike_errors() {
    let def = strikes_only(&[31, 32, 28, 3, 8]);
    let f = game1();
    let e = |h: &[Mv], m: Mv| apply(&def, &f, h, m).unwrap_err();
    assert_eq!(e(&[], pmv(0, 1, MvKind::Strike, 31)), ProcError::NotYourTurn);
    assert_eq!(e(&[], pmv(0, 0, MvKind::Pick, 31)), ProcError::WrongKind);
    assert_eq!(e(&[], pmv(0, 0, MvKind::Ban, 31)), ProcError::WrongKind);
    assert_eq!(e(&[], pmv(0, 0, MvKind::Strike, 99)), ProcError::NotInPool);
    assert_eq!(e(&[], pmv(0, 2, MvKind::Strike, 31)), ProcError::NotYourTurn);
    let h = [pmv(0, 0, MvKind::Strike, 31)];
    // A struck stage again; the same slot twice in a one-strike turn.
    assert_eq!(e(&h, pmv(1, 1, MvKind::Strike, 31)), ProcError::NotInPool);
    assert_eq!(e(&h, pmv(1, 0, MvKind::Strike, 32)), ProcError::NotYourTurn);
    // A third strike by slot 1.
    let h = [
        pmv(0, 0, MvKind::Strike, 31),
        pmv(1, 1, MvKind::Strike, 32),
        pmv(2, 1, MvKind::Strike, 28),
    ];
    assert_eq!(e(&h, pmv(3, 1, MvKind::Strike, 3)), ProcError::NotYourTurn);
    // The opponent mid two-strike turn.
    assert_eq!(e(&h[..2], pmv(2, 0, MvKind::Strike, 3)), ProcError::NotYourTurn);
    // After the stage is chosen.
    let mut done = h.to_vec();
    done.push(pmv(3, 0, MvKind::Strike, 3));
    assert_eq!(e(&done, pmv(4, 0, MvKind::Strike, 8)), ProcError::Done);
    // A stale seq; a bad stored log.
    assert_eq!(e(&h, pmv(1, 0, MvKind::Strike, 3)), ProcError::Stale);
    let bad = [pmv(0, 1, MvKind::Strike, 31)];
    assert_eq!(replay(&def, &f, &bad), Err(ProcError::NotYourTurn));
    assert_eq!(e(&bad, pmv(1, 0, MvKind::Strike, 32)), ProcError::BadHistory);
}

#[test]
fn coin_decides_the_first_mover() {
    let def = standard();
    let f = game1();
    let st = replay(&def, &f, &[]).unwrap();
    assert_eq!(st.step.unwrap().kind, StepKind::Coin);
    assert_eq!(st.first_mover, None);
    // A player cannot toss the coin.
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Coin, 1)),
        Err(ProcError::NotYourTurn)
    );
    for side in 0..2u8 {
        let rolls = |_: &str, _: u32| u64::from(side);
        let coin = timeout_move(&def, &f, &[], Rolls(&rolls), 0).unwrap();
        assert_eq!((coin.kind, coin.by, coin.value), (MvKind::Coin, By::Auto, i32::from(side)));
        let moves = vec![coin];
        let st = replay(&def, &f, &moves).unwrap();
        assert_eq!(st.first_mover, Some(side));
        // Blind characters first, then the first mover strikes.
        let moves = declare_both(&def, &f, moves, 2, 20);
        let st = replay(&def, &f, &moves).unwrap();
        let step = st.step.unwrap();
        assert_eq!((step.kind, step.slot, step.left), (StepKind::Strike, Some(side), 1));
    }
}

#[test]
fn standard_game1_strikes_1_2_1_over_five_and_ps_is_out() {
    let def = standard();
    let f = game1();
    let moves = declare_both(&def, &f, vec![coin(1)], 2, 20);
    let st = replay(&def, &f, &moves).unwrap();
    let ps = st.stages.iter().find(|s| s.id == 3).unwrap();
    assert_eq!(ps.cell, StageCell::OutOfPool);
    let mut moves = moves;
    let mut seen = vec![];
    let mut st = st;
    while let Some(step) = st.step {
        seen.push((step.slot.unwrap(), step.left));
        let m = pmv(moves.len(), step.slot.unwrap(), MvKind::Strike, open(&st)[0]);
        st = apply(&def, &f, &moves, m).unwrap();
        moves.push(m);
    }
    assert_eq!(seen, vec![(1, 1), (0, 2), (0, 1), (1, 1)]);
    assert_eq!(st.chosen_stage, Some(2));
    assert!(st.done);
}

#[test]
fn bo3_game2_winner_bans_one_then_loser_picks() {
    let def = standard();
    let f = later(3, 2, 1, [vec![], vec![31]]);
    let st = replay(&def, &f, &[]).unwrap();
    let step = st.step.unwrap();
    assert_eq!((step.kind, step.slot, step.left), (StepKind::Ban, Some(1), 1));
    // The loser cannot pick before the ban.
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Pick, 32)),
        Err(ProcError::WrongKind)
    );
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Ban, 32)),
        Err(ProcError::NotYourTurn)
    );
    let st = apply(&def, &f, &[], pmv(0, 1, MvKind::Ban, 32)).unwrap();
    let step = st.step.unwrap();
    assert_eq!((step.kind, step.slot), (StepKind::Pick, Some(0)));
    // Counterpicks are in the pool for a later pick.
    let st = apply(&def, &f, &[pmv(0, 1, MvKind::Ban, 32)], pmv(1, 0, MvKind::Pick, 3)).unwrap();
    assert_eq!(st.chosen_stage, Some(3));
    let step = st.step.unwrap();
    assert_eq!((step.kind, step.slot), (StepKind::Character, Some(1)));
}

#[test]
fn bo5_game2_loser_picks_at_once() {
    let def = standard();
    let f = later(5, 2, 0, [vec![31], vec![]]);
    let st = replay(&def, &f, &[]).unwrap();
    let step = st.step.unwrap();
    assert_eq!((step.kind, step.slot), (StepKind::Pick, Some(1)));
}

#[test]
fn stage_clause_any_won_and_last_won() {
    let def = standard();
    // Slot 0 lost game 3 and won games 1 (BF) and 2 (FD): both are ruled out for its pick.
    let f = later(5, 4, 1, [vec![31, 32], vec![8]]);
    let st = replay(&def, &f, &[]).unwrap();
    assert_eq!(st.step.unwrap().slot, Some(0));
    let won: Vec<u16> = st
        .stages
        .iter()
        .filter(|s| s.cell == StageCell::WonHere { slot: 0 })
        .map(|s| s.id)
        .collect();
    assert_eq!(won, vec![31, 32]);
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Pick, 31)),
        Err(ProcError::StageClause)
    );
    // The winner's own win is not ruled out for the loser.
    assert!(apply(&def, &f, &[], pmv(0, 0, MvKind::Pick, 8)).is_ok());
    // last_won: only FD (the last win).
    let mut lw = def.clone();
    lw.later[1] = Step::Pick {
        who: Who::PrevLoser,
        pool: PoolRef::All,
        clause: Clause::LastWon,
    };
    assert!(apply(&lw, &f, &[], pmv(0, 0, MvKind::Pick, 31)).is_ok());
    assert_eq!(
        apply(&lw, &f, &[], pmv(0, 0, MvKind::Pick, 32)),
        Err(ProcError::StageClause)
    );
}

#[test]
fn stage_clause_dropped_when_it_empties_the_pool() {
    let def = strikes_then_pick(&[31, 32], &[]);
    let f = later(5, 3, 1, [vec![31, 32], vec![]]);
    let st = replay(&def, &f, &[]).unwrap();
    assert!(st.clause_dropped);
    assert!(st.stages.iter().all(|s| s.cell == StageCell::Open));
    assert!(apply(&def, &f, &[], pmv(0, 0, MvKind::Pick, 31)).is_ok());
}

#[test]
fn characters_winner_then_loser() {
    let def = standard();
    let f = later(3, 2, 1, [vec![], vec![31]]);
    let h = vec![pmv(0, 1, MvKind::Ban, 32), pmv(1, 0, MvKind::Pick, 28)];
    // The loser's pick before the winner's.
    assert_eq!(
        apply(&def, &f, &h, pmv(2, 0, MvKind::Character, 20)),
        Err(ProcError::NotYourTurn)
    );
    let st = apply(&def, &f, &h, pmv(2, 1, MvKind::Character, 2)).unwrap();
    // Open at once: later games are not blind.
    assert_eq!(view(&st, 0).chars[1], CharCell::Open(2));
    let mut h = h;
    h.push(pmv(2, 1, MvKind::Character, 2));
    let st = apply(&def, &f, &h, pmv(3, 0, MvKind::Character, 20)).unwrap();
    assert!(st.done);
    assert_eq!(st.chars, [CharCell::Open(20), CharCell::Open(2)]);
    assert_eq!(st.char_order, vec![1, 0]);
    // Not a character id.
    assert_eq!(
        apply(&def, &f, &h, pmv(3, 0, MvKind::Character, 26)),
        Err(ProcError::WrongKind)
    );
}

#[test]
fn blind_view_hides_the_opponent_until_both_declared() {
    let def = standard();
    let f = game1();
    let h = vec![coin(0)];
    let st = apply(&def, &f, &h, pmv(1, 1, MvKind::Character, 9)).unwrap();
    assert_eq!(st.chars, [CharCell::Waiting, CharCell::Declared(9)]);
    assert_eq!(view(&st, 0).chars, [CharCell::Waiting, CharCell::Hidden]);
    assert_eq!(view(&st, 1).chars, [CharCell::Waiting, CharCell::Declared(9)]);
    // Either order; a second declaration by the same slot is refused.
    let mut h = h;
    h.push(pmv(1, 1, MvKind::Character, 9));
    assert_eq!(
        apply(&def, &f, &h, pmv(2, 1, MvKind::Character, 2)),
        Err(ProcError::NotYourTurn)
    );
    let st = apply(&def, &f, &h, pmv(2, 0, MvKind::Character, 2)).unwrap();
    assert_eq!(st.chars, [CharCell::Open(2), CharCell::Open(9)]);
    assert_eq!(view(&st, 0).chars, st.chars);
}

#[test]
fn timeout_move_is_legal_and_deterministic() {
    let def = standard();
    let f = game1();
    let moves = declare_both(&def, &f, vec![coin(0)], 2, 20);
    let st = replay(&def, &f, &moves).unwrap();
    let deadline = st.step.unwrap().deadline();
    let rolls = |p: &str, seq: u32| if p == "strike" { u64::from(seq) * 7 + 3 } else { 0 };
    assert_eq!(timeout_move(&def, &f, &moves, Rolls(&rolls), deadline), None);
    let a = timeout_move(&def, &f, &moves, Rolls(&rolls), deadline + 1).unwrap();
    let b = timeout_move(&def, &f, &moves, Rolls(&rolls), deadline + 1).unwrap();
    assert_eq!(a, b);
    assert_eq!((a.kind, a.slot, a.by), (MvKind::Strike, 0, By::Auto));
    assert!(apply(&def, &f, &moves, a).is_ok());
    // Every roll gives a legal move, all the way to the end.
    for r in 0..16u64 {
        let rolls = move |_: &str, seq: u32| r * 31 + u64::from(seq);
        let mut moves = moves.clone();
        let mut now = deadline + 1;
        while let Some(m) = timeout_move(&def, &f, &moves, Rolls(&rolls), now) {
            replay(&def, &f, &moves).unwrap();
            apply(&def, &f, &moves, m).unwrap();
            moves.push(m);
            now += 100;
        }
        assert!(replay(&def, &f, &moves).unwrap().done);
    }
}

#[test]
fn character_timeouts() {
    let def = standard();
    // Game 1: timed out, not a random fighter.
    let f = game1();
    let st = replay(&def, &f, &[coin(0)]).unwrap();
    let late = st.step.unwrap().deadline() + 1;
    let zero = |_: &str, _: u32| 0;
    let m = timeout_move(&def, &f, &[coin(0)], Rolls(&zero), late).unwrap();
    assert_eq!((m.kind, m.slot, m.value), (MvKind::Character, 0, -1));
    let h = vec![coin(0), m];
    let m2 = timeout_move(&def, &f, &h, Rolls(&zero), late).unwrap();
    assert_eq!((m2.slot, m2.value), (1, -1));
    let mut h = h;
    h.push(m2);
    let st = replay(&def, &f, &h).unwrap();
    assert_eq!(st.chars, [CharCell::TimedOut, CharCell::TimedOut]);
    assert_eq!(st.missed, [1, 1]);
    // A player cannot send a timed-out declaration.
    assert_eq!(
        apply(&def, &f, &[coin(0)], pmv(1, 0, MvKind::Character, -1)),
        Err(ProcError::WrongKind)
    );
    // Game 2+: the last game's fighter.
    let mut f2 = later(3, 2, 1, [vec![], vec![31]]);
    f2.last_chars = [Some(20), Some(2)];
    let h = vec![pmv(0, 1, MvKind::Ban, 32), pmv(1, 0, MvKind::Pick, 28)];
    let st = replay(&def, &f2, &h).unwrap();
    let m = timeout_move(&def, &f2, &h, Rolls(&zero), st.step.unwrap().deadline() + 1).unwrap();
    assert_eq!((m.slot, m.value), (1, 2));
}

#[test]
fn missed_turns_count_in_a_row() {
    let def = standard();
    let f = game1();
    let base = declare_both(&def, &f, vec![coin(0)], 2, 20);
    let zero = |_: &str, _: u32| 0;
    let auto = |h: &Vec<Mv>| {
        let st = replay(&def, &f, h).unwrap();
        timeout_move(&def, &f, h, Rolls(&zero), st.step.unwrap().deadline() + 1).unwrap()
    };
    // Slot 0 strikes 1 (auto); slot 1 strikes 2: one by hand, one auto; slot 0 auto.
    let mut h = base.clone();
    h.push(auto(&h));
    assert_eq!(replay(&def, &f, &h).unwrap().missed, [1, 0]);
    let st = replay(&def, &f, &h).unwrap();
    h.push(pmv(h.len(), 1, MvKind::Strike, open(&st)[0]));
    h.push(auto(&h));
    let st = replay(&def, &f, &h).unwrap();
    assert_eq!(st.missed, [1, 1]);
    assert_eq!(st.last_auto, Some(LastAuto { kind: StepKind::Strike, slot: 1 }));
    h.push(auto(&h));
    let st = replay(&def, &f, &h).unwrap();
    // auto, auto for slot 0 (its turns were both missed) -> 2.
    assert_eq!(st.missed, [2, 1]);
    // auto, player, auto -> 1.
    let mut h = base;
    h.push(auto(&h));
    let st = replay(&def, &f, &h).unwrap();
    h.push(pmv(h.len(), 1, MvKind::Strike, open(&st)[0]));
    let st = replay(&def, &f, &h).unwrap();
    h.push(pmv(h.len(), 1, MvKind::Strike, open(&st)[0]));
    h.push(auto(&h));
    assert_eq!(replay(&def, &f, &h).unwrap().missed, [2, 0]);
    // A player move resets it.
    let mut h2 = h.clone();
    h2.truncate(h.len() - 1);
    let st = replay(&def, &f, &h2).unwrap();
    h2.push(pmv(h2.len(), 0, MvKind::Strike, open(&st)[0]));
    assert_eq!(replay(&def, &f, &h2).unwrap().missed, [0, 0]);
}

#[test]
fn deadlines_follow_the_timers() {
    let def = standard();
    let f = SetFacts {
        since: 1000,
        ..game1()
    };
    let st = replay(&def, &f, &[]).unwrap();
    assert_eq!(st.step.unwrap().deadline(), 1000);
    let mut c = coin(0);
    c.at = 1001;
    let st = replay(&def, &f, &[c]).unwrap();
    assert_eq!(st.step.unwrap().deadline(), 1001 + 60);
    // One blind declaration does not restart the other's timer.
    let mut d = pmv(1, 0, MvKind::Character, 2);
    d.at = 1030;
    let st = replay(&def, &f, &[c, d]).unwrap();
    assert_eq!(st.step.unwrap().deadline(), 1061);
    let mut e = pmv(2, 1, MvKind::Character, 2);
    e.at = 1040;
    let st = replay(&def, &f, &[c, d, e]).unwrap();
    assert_eq!(st.step.unwrap().deadline(), 1060);
}

#[test]
fn organiser_undo_set_stage_set_first_restart_extend() {
    let def = standard();
    let f = game1();
    let base = declare_both(&def, &f, vec![coin(0)], 2, 20);
    let mut h = base.clone();
    h.push(pmv(h.len(), 0, MvKind::Strike, 31));
    // Undo reopens the tile and gives the turn back.
    let u = omv(h.len(), MvKind::Undo, 0);
    let st = apply(&def, &f, &h, u).unwrap();
    assert_eq!(st.stages[0].cell, StageCell::Open);
    assert_eq!(st.step.unwrap().slot, Some(0));
    assert!(st.by_organiser);
    // A player cannot undo.
    let mut pu = u;
    pu.by = By::Player;
    assert_eq!(apply(&def, &f, &h, pu), Err(ProcError::NotYourTurn));
    // Undo never removes the coin.
    let st = replay(&def, &f, &[coin(1), omv(1, MvKind::Undo, 0)]);
    assert_eq!(st, Err(ProcError::WrongKind));
    // set_stage ends the stage steps.
    let st = apply(&def, &f, &h, omv(h.len(), MvKind::SetStage, 28)).unwrap();
    assert_eq!(st.chosen_stage, Some(28));
    assert!(st.done);
    assert!(st.stages.iter().any(|s| s.id == 28 && s.by_organiser));
    assert_eq!(
        apply(&def, &f, &h, omv(h.len(), MvKind::SetStage, 99)),
        Err(ProcError::NotInPool)
    );
    // set_first: the other player strikes first, from the start.
    let st = apply(&def, &f, &h, omv(h.len(), MvKind::SetFirst, 1)).unwrap();
    assert_eq!(st.first_mover, Some(1));
    assert_eq!(st.chars, [CharCell::Waiting; 2]);
    // restart: the coin stays, everything else starts again.
    let st = apply(&def, &f, &h, omv(h.len(), MvKind::Restart, 0)).unwrap();
    assert_eq!(st.first_mover, Some(0));
    assert_eq!(st.step.unwrap().kind, StepKind::Character);
    // extend: more time on this turn.
    let before = replay(&def, &f, &h).unwrap().step.unwrap().deadline();
    let st = apply(&def, &f, &h, omv(h.len(), MvKind::Extend, 30)).unwrap();
    assert_eq!(st.step.unwrap().deadline(), before + 30);
}

#[test]
fn gentlemans_offers() {
    let def = standard();
    let f = later(3, 2, 1, [vec![], vec![31]]);
    // An illegal stage is refused.
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Offer, 24)),
        Err(ProcError::NotInPool)
    );
    let h = vec![pmv(0, 0, MvKind::Offer, 32)];
    let st = replay(&def, &f, &h).unwrap();
    assert_eq!(st.offers, vec![Offer { seq: 0, by: 0, stage: Some(32) }]);
    // The proposer cannot accept their own offer.
    assert_eq!(
        apply(&def, &f, &h, pmv(1, 0, MvKind::Accept, 0)),
        Err(ProcError::NotYourTurn)
    );
    // A decline leaves the step as it was.
    let st = apply(&def, &f, &h, pmv(1, 1, MvKind::Decline, 0)).unwrap();
    assert!(st.offers.is_empty());
    assert_eq!(st.step, replay(&def, &f, &[]).unwrap().step);
    // Accept: the stage is chosen, the characters come next.
    let st = apply(&def, &f, &h, pmv(1, 1, MvKind::Accept, 0)).unwrap();
    assert_eq!(st.chosen_stage, Some(32));
    assert_eq!(st.step.unwrap().kind, StepKind::Character);
    // An offer does not restart the timer.
    let mut o = pmv(0, 0, MvKind::Offer, 32);
    o.at = 15;
    assert_eq!(
        replay(&def, &f, &[o]).unwrap().step.unwrap().deadline(),
        replay(&def, &f, &[]).unwrap().step.unwrap().deadline()
    );
    // Waive the clause: slot 0 (the loser) may pick BF again.
    let f = later(5, 3, 1, [vec![31], vec![32]]);
    let h = vec![pmv(0, 0, MvKind::Waive, 0), pmv(1, 1, MvKind::Accept, 0)];
    assert_eq!(
        apply(&def, &f, &[], pmv(0, 0, MvKind::Pick, 31)),
        Err(ProcError::StageClause)
    );
    let st = apply(&def, &f, &h, pmv(2, 0, MvKind::Pick, 31)).unwrap();
    assert_eq!(st.chosen_stage, Some(31));
    // No offers once the stage is chosen.
    let mut h = h;
    h.push(pmv(2, 0, MvKind::Pick, 31));
    assert_eq!(
        apply(&def, &f, &h, pmv(3, 1, MvKind::Offer, 28)),
        Err(ProcError::Done)
    );
    // Off in the definition: refused.
    let mut off = def.clone();
    off.agreements = Agreements::default();
    assert_eq!(
        apply(&off, &f, &[], pmv(0, 0, MvKind::Offer, 28)),
        Err(ProcError::WrongKind)
    );
}

#[test]
fn ladder_random_picks_a_legal_stage_at_once() {
    let def = ladder_random();
    let f = game1();
    let st = replay(&def, &f, &[]).unwrap();
    assert_eq!(st.step.unwrap().kind, StepKind::RandomStage);
    let rolls = |_: &str, _: u32| 4;
    let m = timeout_move(&def, &f, &[], Rolls(&rolls), 0).unwrap();
    assert_eq!((m.kind, m.value), (MvKind::RandomStage, 31));
    let st = apply(&def, &f, &[], m).unwrap();
    assert_eq!(st.chosen_stage, Some(31));
    assert!(st.done);
    // A player cannot pick the random stage.
    let mut p = m;
    p.by = By::Player;
    assert_eq!(apply(&def, &f, &[], p), Err(ProcError::NotYourTurn));
}

/// lobby.rs's cases (the game's netplay lobby), re-expressed for the site: a blind pick both
/// ways, the winner's ban and the loser's pick, the winner's character then the loser's.
#[test]
fn lobby_vectors() {
    for v in vectors() {
        let mut moves: Vec<Mv> = Vec::new();
        for (i, (m, want)) in v.moves.iter().enumerate() {
            let got = apply(&v.def, &v.facts, &moves, *m);
            match want {
                Ok(()) => {
                    got.unwrap_or_else(|e| panic!("{} move {i}: {e}", v.name));
                    moves.push(*m);
                }
                Err(code) => assert_eq!(got.unwrap_err().code(), *code, "{} move {i}", v.name),
            }
        }
        let st = replay(&v.def, &v.facts, &moves).unwrap();
        assert_eq!(st, v.end, "{}", v.name);
    }
}

/// `tests/vectors/procedure.json`, the public test vectors (docs/set-procedure.md), is
/// [`vectors`] as JSON: this fails when they drift apart. `PROCEDURE_VECTORS=write` rewrites
/// the file.
#[test]
fn vectors_file_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/procedure.json");
    let want = serde_json::to_string_pretty(&vectors()).unwrap() + "
";
    if std::env::var("PROCEDURE_VECTORS").as_deref() == Ok("write") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let got = std::fs::read_to_string(&path).unwrap_or_default().replace("
", "
");
    assert!(got == want, "{} is stale: rerun with PROCEDURE_VECTORS=write", path.display());
}
