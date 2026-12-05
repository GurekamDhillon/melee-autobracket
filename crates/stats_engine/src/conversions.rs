//! Conversion (punish) detection, ported from slippi-js 9.1.3 (`ConversionComputer` and the
//! action-state helpers in `common`).
//!
//! The logic follows slippi-js closely so results match it frame for frame, quirks included.
//! Derived from slippi-js 9.1.3 (Project Slippi, LGPL-3.0-or-later). The `*.slippi.json`
//! test fixtures are slippi-js output and carry the same attribution.
//!
//! Naming: slippi-js calls the victim `playerIndex` and the attacker `lastHitBy`. Sides 0/1
//! here follow [`replay::FrameState::p`] (the lower port is side 0).

use replay::{FrameState, PlayerFrame};
use serde::Serialize;

/// Frames the victim may stay actionable before the conversion ends.
const PUNISH_RESET_FRAMES: u32 = 45;

const BARREL_WAIT: u16 = 0x125;

pub(crate) fn is_damaged(s: u16) -> bool {
    (0x4B..=0x5B).contains(&s) || s == 0x26 || s == 0xB9 || s == 0xC1
}

fn is_grabbed(s: u16) -> bool {
    (0xDF..=0xE8).contains(&s)
}

fn is_command_grabbed(s: u16) -> bool {
    ((0x10A..=0x130).contains(&s) || (0x147..=0x152).contains(&s)) && s != BARREL_WAIT
}

fn is_in_control(s: u16) -> bool {
    let ground = (0x0E..=0x18).contains(&s);
    let squat = (0x27..=0x29).contains(&s);
    let ground_attack = s > 0x2C && s <= 0x40;
    let grab = s == 0xD4;
    ground || squat || ground_attack || grab
}

/// How a conversion started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OpeningType {
    NeutralWin,
    CounterAttack,
    Trade,
}

/// One punish: the attacker's string of hits, grabs and throws on the victim.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Conversion {
    /// Side that did the damage.
    pub attacker: usize,
    /// Side that took it.
    pub victim: usize,
    pub start_frame: i32,
    /// `None` while the conversion was still open when the game ended.
    pub end_frame: Option<i32>,
    /// The victim's percent on the frame before the first hit.
    pub start_percent: f32,
    /// The victim's percent when the conversion ended (the latest percent if it is open).
    pub end_percent: f32,
    pub did_kill: bool,
    /// Distinct moves that connected (multi-hit moves count once).
    pub moves: u16,
    pub opening: OpeningType,
}

impl Conversion {
    pub fn damage(&self) -> f32 {
        self.end_percent - self.start_percent
    }
}

/// Per attacker/victim pair state, as in slippi-js.
#[derive(Default)]
struct Pair {
    /// Index into the output of the open conversion.
    open: Option<usize>,
    reset_counter: u32,
    last_hit_animation: Option<u16>,
}

/// Open conversion bookkeeping that is not part of the output.
struct Internal {
    out: Conversion,
    current_percent: f32,
    ended: bool,
}

/// Detect conversions in a 1v1 game, in the order slippi-js emits them.
pub fn conversions(frames: &[FrameState]) -> Vec<Conversion> {
    let mut all: Vec<Internal> = Vec::new();
    let mut pairs = [Pair::default(), Pair::default()];
    for (i, frame) in frames.iter().enumerate() {
        let prev = i
            .checked_sub(1)
            .map(|j| &frames[j])
            .filter(|p| p.frame == frame.frame - 1);
        for (attacker, pair) in pairs.iter_mut().enumerate() {
            step(&mut all, pair, attacker, 1 - attacker, frame, prev);
        }
    }
    classify(&mut all);
    all.into_iter()
        .map(|mut c| {
            if !c.ended {
                c.out.end_percent = c.current_percent;
            }
            c.out
        })
        .collect()
}

fn step(
    all: &mut Vec<Internal>,
    pair: &mut Pair,
    attacker: usize,
    victim: usize,
    frame: &FrameState,
    prev: Option<&FrameState>,
) {
    let me: &PlayerFrame = &frame.p[attacker];
    let opp: &PlayerFrame = &frame.p[victim];
    let prev_me = prev.map(|p| &p.p[attacker]);
    let prev_opp = prev.map(|p| &p.p[victim]);

    let opp_state = opp.action;
    let stunned = is_damaged(opp_state) || is_grabbed(opp_state) || is_command_grabbed(opp_state);
    let damage_taken = prev_opp.map_or(0.0, |p| opp.percent - p.percent);

    // A move is new once the attacker's animation changed, or its frame counter restarted,
    // since the last hit; this keeps multi-hit moves as one move.
    let action_changed = Some(me.action) != pair.last_hit_animation;
    let prev_counter = prev_me.map_or(0.0, |p| p.state_frame);
    if action_changed || me.state_frame < prev_counter {
        pair.last_hit_animation = None;
    }

    if stunned {
        let idx = *pair.open.get_or_insert_with(|| {
            all.push(Internal {
                out: Conversion {
                    attacker,
                    victim,
                    start_frame: frame.frame,
                    end_frame: None,
                    start_percent: prev_opp.map_or(0.0, |p| p.percent),
                    end_percent: 0.0,
                    did_kill: false,
                    moves: 0,
                    opening: OpeningType::NeutralWin,
                },
                current_percent: opp.percent,
                ended: false,
            });
            all.len() - 1
        });
        if damage_taken != 0.0 {
            if pair.last_hit_animation.is_none() {
                all[idx].out.moves += 1;
            }
            pair.last_hit_animation = prev_me.map(|p| p.action);
        }
    }

    let Some(idx) = pair.open else {
        return;
    };

    let lost_stock = prev_opp.is_some_and(|p| p.stocks > opp.stocks);
    if !lost_stock {
        all[idx].current_percent = opp.percent;
    }
    if stunned {
        pair.reset_counter = 0;
    }
    if (pair.reset_counter == 0 && is_in_control(opp_state)) || pair.reset_counter > 0 {
        pair.reset_counter += 1;
    }

    let mut terminate = false;
    if lost_stock {
        all[idx].out.did_kill = true;
        terminate = true;
    }
    if pair.reset_counter > PUNISH_RESET_FRAMES {
        terminate = true;
    }
    if terminate {
        let c = &mut all[idx];
        c.out.end_frame = Some(frame.frame);
        c.out.end_percent = prev_opp.map_or(0.0, |p| p.percent);
        c.ended = true;
        pair.open = None;
    }
}

/// slippi-js `_populateConversionTypes`: group by start frame; two or more is a trade;
/// otherwise a counter-attack if the attacker's own last conversion as a victim ended after
/// this one began.
fn classify(all: &mut [Internal]) {
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|&i| all[i].out.start_frame); // stable: ties keep emission order
    // Last end frame of a conversion on each side as victim (`None` = open or none yet).
    let mut last_end: [Option<i32>; 2] = [None, None];
    let mut g = 0;
    while g < order.len() {
        let start = all[order[g]].out.start_frame;
        let mut h = g;
        while h < order.len() && all[order[h]].out.start_frame == start {
            h += 1;
        }
        let trade = h - g >= 2;
        for &i in &order[g..h] {
            let c = &mut all[i].out;
            last_end[c.victim] = c.end_frame;
            if trade {
                c.opening = OpeningType::Trade;
                continue;
            }
            // slippi-js looks up the last move's attacker, or the victim if no move landed.
            let side = if c.moves > 0 { c.attacker } else { c.victim };
            let counter = last_end[side].is_some_and(|e| e != 0 && e > c.start_frame);
            c.opening = if counter {
                OpeningType::CounterAttack
            } else {
                OpeningType::NeutralWin
            };
        }
        g = h;
    }
}
