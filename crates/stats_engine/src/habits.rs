//! Habit counts (tech, out-of-shield, ledge and getup choices) from a 1v1 game, and the
//! population table plus shrinkage that turn small counts into stable splits.
//!
//! A situation counts on the frame the player's action changes into the named state.

use replay::{FrameState, PlayerFrame};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::Add;

use crate::conversions::is_damaged;

/// Prior weight, in situations, of the population split in [`shrink`].
pub const SHRINK_K: f32 = 10.0;

/// Per-player counts of each choice. Index order of every array is the order of the
/// names in its field comment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HabitCounts {
    /// In place, toward, away, missed.
    pub tech: [u32; 4],
    /// Jump, grab, up-B, up smash, roll, spot dodge, wavedash.
    pub oos: [u32; 7],
    /// Getup, roll, jump, attack, drop.
    pub ledge: [u32; 5],
    /// Stand, roll toward, roll away, attack.
    pub getup: [u32; 4],
}

fn add_arr<const N: usize>(a: [u32; N], b: [u32; N]) -> [u32; N] {
    std::array::from_fn(|i| a[i] + b[i])
}

impl Add for HabitCounts {
    type Output = HabitCounts;
    fn add(self, o: HabitCounts) -> HabitCounts {
        HabitCounts {
            tech: add_arr(self.tech, o.tech),
            oos: add_arr(self.oos, o.oos),
            ledge: add_arr(self.ledge, o.ledge),
            getup: add_arr(self.getup, o.getup),
        }
    }
}

/// Up-B (special-hi) action ids by internal character id. Ids are the Melee motion-state
/// numbers: the common states end at 0x155 (`ftCo_MS_Count` in the decomp's
/// `ftCommon/forward.h`), and each character's own enum in `ft/kinds/ft*/forward.h` counts
/// on from there; the `SpecialHi*` members are listed here, without the landing, fall
/// and bound states that follow the move. Doctor Mario, Falco and Ganondorf share Mario's,
/// Fox's and Captain Falcon's states. Nana is not a player character, and characters not
/// listed never count up-B. Checked against the decomp enums: Sheik 0x163-0x168 and Pikachu
/// 0x161-0x166 hold only their own SpecialHi states. Ice Climbers' Up-B is Belay (Squall
/// Hammer is side-B); their `SpecialHi_0..5` states at 0x169-0x16E were never seen entered
/// in real games and are left out.
const UP_B: &[(u8, &[(u16, u16)])] = &[
    (0, &[(0x15B, 0x15C)]),                    // Mario
    (1, &[(0x161, 0x164)]),                    // Fox
    (2, &[(0x161, 0x164)]),                    // Captain Falcon: Falcon Dive, catch, throw
    (7, &[(0x163, 0x168)]),                    // Sheik
    (9, &[(0x169, 0x169), (0x16B, 0x16B)]),    // Peach: parasol start, ground and air
    (10, &[(0x15B, 0x164)]),                   // Ice Climbers: Belay (decomp SpecialHi start/throw)
    (12, &[(0x161, 0x166)]),                   // Pikachu: Quick Attack
    (13, &[(0x161, 0x162)]),                   // Samus: Screw Attack
    (14, &[(0x16C, 0x16D)]),                   // Yoshi: Egg Toss
    (15, &[(0x16D, 0x170)]),                   // Jigglypuff: Sing
    (17, &[(0x163, 0x164)]),                   // Luigi: Super Jump Punch
    (18, &[(0x16F, 0x170)]),                   // Marth: Dolphin Slash
    (21, &[(0x15B, 0x15C)]),                   // Dr. Mario
    (22, &[(0x161, 0x164)]),                   // Falco
    (25, &[(0x161, 0x164)]),                   // Ganondorf
];

fn is_up_b(char_id: u8, action: u16) -> bool {
    UP_B.iter()
        .find(|(c, _)| *c == char_id)
        .is_some_and(|(_, ranges)| ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&action)))
}

/// Frames after leaving shield stun in which the first action still counts.
const OOS_WINDOW: usize = 10;
/// Frames after a jump squat in which a follow-up decides what the jump was for.
const KNEE_LOOKAHEAD: usize = 8;

const SHIELD_STUN: u16 = 0xB5;
const KNEE_BEND: u16 = 0x18;
const AIR_DODGE: u16 = 0xEC;
const UP_SMASH: u16 = 0x3F;

fn is_dead(s: u16) -> bool {
    s <= 0x0A
}

/// Whether movement `dx` heads toward the opponent at signed offset `to_opp`.
fn toward(dx: f32, to_opp: f32) -> bool {
    dx * to_opp > 0.0
}

fn oos_class(frames: &[FrameState], idx: usize, k: usize) -> Option<usize> {
    let me = &frames[idx].p[k];
    let ch = me.char_id;
    let a = me.action;
    if is_up_b(ch, a) {
        return Some(2);
    }
    match a {
        0xD4 => Some(1),
        0xE9 | 0xEA => Some(4),
        0xEB => Some(5),
        KNEE_BEND => {
            let end = (idx + 1 + KNEE_LOOKAHEAD).min(frames.len());
            for f in &frames[idx + 1..end] {
                let n = f.p[k].action;
                if n == AIR_DODGE {
                    return Some(6);
                }
                if n == UP_SMASH {
                    return Some(3);
                }
                if is_up_b(ch, n) {
                    return Some(2);
                }
            }
            Some(0)
        }
        _ => None,
    }
}

fn step(c: &mut HabitCounts, frames: &[FrameState], i: usize, k: usize) {
    let Some(prev) = i.checked_sub(1).map(|j| &frames[j].p[k]) else {
        return;
    };
    let me: &PlayerFrame = &frames[i].p[k];
    let opp = &frames[i].p[1 - k];
    let (was, now) = (prev.action, me.action);
    if was == now {
        return;
    }
    let to_opp = opp.x - me.x;

    match now {
        0xC7 => c.tech[0] += 1,
        0xC8 => c.tech[if toward(me.facing, to_opp) { 1 } else { 2 }] += 1,
        0xC9 => c.tech[if toward(-me.facing, to_opp) { 1 } else { 2 }] += 1,
        0xB7 | 0xBF => c.tech[3] += 1,
        _ => {}
    }

    if matches!(was, 0xB8 | 0xC0) {
        match now {
            0xBA | 0xC2 => c.getup[0] += 1,
            0xBB | 0xC3 => c.getup[3] += 1,
            0xBC | 0xC4 => c.getup[if toward(me.facing, to_opp) { 1 } else { 2 }] += 1,
            0xBD | 0xC5 => c.getup[if toward(-me.facing, to_opp) { 1 } else { 2 }] += 1,
            _ => {}
        }
    }

    if matches!(was, 0xFC | 0xFD) && !matches!(now, 0xFC | 0xFD) {
        match now {
            0xFE | 0xFF => c.ledge[0] += 1,
            0x100 | 0x101 => c.ledge[3] += 1,
            0x102 | 0x103 => c.ledge[1] += 1,
            0x104..=0x107 => c.ledge[2] += 1,
            s if is_damaged(s) || is_dead(s) => {}
            _ => c.ledge[4] += 1,
        }
    }

    if was == SHIELD_STUN {
        // The first action that is not plain shield, within the window.
        let mut j = i;
        while j < frames.len() && j - i <= OOS_WINDOW && matches!(frames[j].p[k].action, 0xB3 | 0xB4) {
            j += 1;
        }
        if j < frames.len() && j - i <= OOS_WINDOW {
            if let Some(slot) = oos_class(frames, j, k) {
                c.oos[slot] += 1;
            }
        }
    }
}

/// Count each player's habits over a game; `p[0]` is the lower port.
pub fn habits(frames: &[FrameState]) -> [HabitCounts; 2] {
    let mut out = [HabitCounts::default(), HabitCounts::default()];
    for (k, counts) in out.iter_mut().enumerate() {
        for i in 0..frames.len() {
            step(counts, frames, i, k);
        }
    }
    out
}

/// A raw split blended with a prior's split: `(c_i + k*p_i) / (n + k)`.
///
/// With no prior it is the raw split, `None` when there is nothing to split; with no
/// counts it is the prior's split. A prior with no counts is treated as absent; a prior
/// of the wrong length is a caller bug and gives `None`.
pub fn shrink(counts: &[u32], prior: Option<&[u32]>, k: f32) -> Option<Vec<f32>> {
    let n: f32 = counts.iter().map(|&c| c as f32).sum();
    if prior.is_some_and(|p| p.len() != counts.len()) {
        return None;
    }
    let prior = prior.filter(|p| p.iter().any(|&x| x > 0));
    match prior {
        None if n == 0.0 => None,
        None => Some(counts.iter().map(|&c| c as f32 / n).collect()),
        Some(p) => {
            let pn: f32 = p.iter().map(|&x| x as f32).sum();
            Some(
                counts
                    .iter()
                    .zip(p)
                    .map(|(&c, &pi)| (c as f32 + k * pi as f32 / pn) / (n + k))
                    .collect(),
            )
        }
    }
}

/// Population counts per `(own character, opponent character, rating band)` cell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PopTable {
    pub version: String,
    /// Rating cut points between the four bands.
    pub bands: [f32; 3],
    /// A group whose cell holds fewer situations than this is treated as missing.
    pub min_n: u32,
    /// Keyed `"{char_self}-{char_other}-{band}"` with internal character ids and band
    /// `0..=3` or `"all"`.
    pub cells: HashMap<String, HabitCounts>,
}

impl PopTable {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    }

    /// The population counts of one habit group (`"tech"`, `"oos"`, `"ledge"`, `"getup"`)
    /// for the pair: the band's cell, else the pair's `"all"` cell, else `None`.
    pub fn prior(&self, pair: (u8, u8), band: Option<u8>, group: &str) -> Option<Vec<u32>> {
        let key = |b: String| format!("{}-{}-{}", pair.0, pair.1, b);
        band.map(|b| key(b.to_string()))
            .into_iter()
            .chain([key("all".into())])
            .find_map(|k| {
                let c = self.cells.get(&k)?;
                let g: &[u32] = match group {
                    "tech" => &c.tech,
                    "oos" => &c.oos,
                    "ledge" => &c.ledge,
                    "getup" => &c.getup,
                    _ => return None,
                };
                (g.iter().map(|&n| u64::from(n)).sum::<u64>() >= u64::from(self.min_n)).then(|| g.to_vec())
            })
    }
}
