//! The single source of truth for model inputs: per-frame features and history windows.
//! Round 2 extends this module; it must not be forked.
//!
//! The per-player block is the training side's per-player formula list, the
//! categories follow its categorical encoder. The win% model ([`crate::winprob`]) and every
//! site model read their inputs from here.

use replay::{FrameState, PlayerFrame};

/// Bumped whenever any feature below changes meaning. Weights carry the version they were
/// trained on and are refused on a mismatch.
pub const ENCODING_VERSION: u32 = 1;
/// Numeric features per player.
pub const PB: usize = 17;
/// Numeric features per frame: two player blocks and the game clock.
pub const NNUM: usize = 2 * PB + 1;
/// Categorical features per frame.
pub const NCAT: usize = 5;
/// Rows in a history window, oldest first.
pub const HISTORY_STEPS: usize = 7;
/// Frames between history rows.
pub const HISTORY_STRIDE: usize = 10;

/// Vocabulary sizes of the categorical features (the trained embedding tables).
pub const ACT_VOCAB: usize = 1024;
pub const CH_VOCAB: usize = 39;
pub const ST_VOCAB: usize = 8;

/// One encoded frame from one player's point of view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Feat {
    pub num: [f32; NNUM],
    /// `[action_first, action_other, char_first, char_other, stage_bucket]`.
    pub cat: [u16; NCAT],
}

#[inline]
fn clean(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

#[inline]
fn sign(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// The legal-stage bucket: the six tournament stages, then everything else.
#[inline]
pub fn stage_bucket(stage: u16) -> u16 {
    match stage {
        2 => 0,  // Fountain of Dreams
        3 => 1,  // Pokemon Stadium
        8 => 2,  // Yoshi's Story
        28 => 3, // Dream Land
        31 => 4, // Battlefield
        32 => 5, // Final Destination
        _ => 6,
    }
}

fn player_block(p: &PlayerFrame, out: &mut [f32]) {
    out[0] = (p.x / 100.0).clamp(-3.0, 3.0);
    out[1] = (p.y / 100.0).clamp(-3.0, 3.0);
    out[2] = sign(p.facing);
    out[3] = (p.percent / 100.0).clamp(0.0, 9.99);
    out[4] = (p.shield / 60.0).clamp(0.0, 1.2);
    out[5] = if p.hitstun.is_finite() && p.hitstun > 0.5 && p.hitstun < 300.0 {
        p.hitstun / 50.0
    } else {
        0.0
    };
    out[6] = if p.hitlag.is_finite() && p.hitlag > 0.0 && p.hitlag < 100.0 {
        p.hitlag / 10.0
    } else {
        0.0
    };
    out[7] = f32::from(p.stocks.min(4)) / 4.0;
    out[8] = if p.airborne { 1.0 } else { 0.0 };
    out[9] = f32::from(p.jumps.min(6)) / 6.0;
    out[10] = (clean(p.self_vx) / 4.0).clamp(-3.0, 3.0);
    out[11] = (clean(p.self_vy) / 4.0).clamp(-3.0, 3.0);
    out[12] = (clean(p.attack_vx) / 4.0).clamp(-3.0, 3.0);
    out[13] = (clean(p.attack_vy) / 4.0).clamp(-3.0, 3.0);
    out[14] = (clean(p.ground_vx) / 4.0).clamp(-3.0, 3.0);
    out[15] = clean(p.state_frame).clamp(0.0, 120.0) / 60.0;
    out[16] = f32::from(p.combo.min(10)) / 10.0;
}

/// Encode one frame with player `first` (0 = lower port, 1 = higher port) as the first block.
pub fn encode_frame(f: &FrameState, first: usize) -> Feat {
    let (a, b) = if first == 0 {
        (&f.p[0], &f.p[1])
    } else {
        (&f.p[1], &f.p[0])
    };
    let mut num = [0.0f32; NNUM];
    player_block(a, &mut num[..PB]);
    player_block(b, &mut num[PB..2 * PB]);
    num[2 * PB] = (f.frame.max(0) as f32) / 28800.0;
    let act = |p: &PlayerFrame| p.action.min(ACT_VOCAB as u16 - 1);
    let ch = |p: &PlayerFrame| u16::from(p.char_id).min(CH_VOCAB as u16 - 1);
    Feat {
        num,
        cat: [act(a), act(b), ch(a), ch(b), stage_bucket(f.stage)],
    }
}

/// The history window ending at `frames[i]`: rows at `i - 60, i - 50, ..., i`, oldest first.
/// Rows before the first frame with `frame >= 0` repeat that frame (or `frames[i]` when `i`
/// itself is earlier).
pub fn history(frames: &[FrameState], i: usize, first: usize) -> [Feat; HISTORY_STEPS] {
    history_rows(frames, i).map(|r| encode_frame(&frames[r], first))
}

/// The indices into `frames` of [`history`]'s rows, oldest first.
pub fn history_rows(frames: &[FrameState], i: usize) -> [usize; HISTORY_STEPS] {
    let floor = frames.iter().position(|f| f.frame >= 0).unwrap_or(i).min(i);
    std::array::from_fn(|k| {
        let back = (HISTORY_STEPS - 1 - k) * HISTORY_STRIDE;
        i.saturating_sub(back).max(floor)
    })
}

/// Coarse move family of an action state, for the punish model's `move` input.
pub fn move_category(action: u16) -> u8 {
    match action {
        0x2C..=0x31 => 0, // jab
        0x32 => 1,        // dash attack
        0x33..=0x39 => 2, // tilts
        0x3A..=0x40 => 3, // smashes
        0x41..=0x4A => 4, // aerials
        0xD4..=0xDE => 5, // grab and throws
        0x155.. => 6,     // specials
        _ => 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::SlpBuilder;
    use replay::{PlayerFrame, PlayerKind};

    fn pf(seed: f32) -> PlayerFrame {
        PlayerFrame {
            port: 1,
            char_id: 20,
            action: 0x41,
            x: -250.0 + seed,
            y: 37.5 - seed,
            facing: -1.0,
            percent: 1234.0 + seed,
            shield: 42.0,
            hitstun: 12.0,
            hitlag: 4.0,
            stocks: 3,
            airborne: true,
            jumps: 1,
            self_vx: 1.25 + seed,
            self_vy: -20.0,
            attack_vx: 3.5,
            attack_vy: -0.75,
            ground_vx: 0.5,
            state_frame: 200.0,
            combo: 4,
        }
    }

    /// One frame read back through the replay crate, so the fields are the parser's.
    fn frame() -> replay::FrameState {
        let mut b = SlpBuilder::new()
            .stage(31)
            .player(1, 20, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human)
            .frame(-123, 1, 4, 0.0)
            .frame(-123, 2, 4, 0.0);
        let mut q = pf(7.0);
        q.char_id = 9;
        q.action = 0x160;
        q.facing = 1.0;
        q.airborne = false;
        q.stocks = 2;
        q.percent = 55.0;
        b = b.frame_state(300, 1, pf(0.0)).frame_state(300, 2, q).end(2, None);
        let frames = replay::frames(&b.build()).unwrap();
        *frames.iter().find(|f| f.frame == 300).unwrap()
    }

    #[test]
    fn encode_matches_winprob_block() {
        let f = frame();
        let p = &f.p[0];
        let e = encode_frame(&f, 0);
        let want = [
            (p.x / 100.0).clamp(-3.0, 3.0),
            (p.y / 100.0).clamp(-3.0, 3.0),
            -1.0,
            (p.percent / 100.0).clamp(0.0, 9.99),
            (p.shield / 60.0).clamp(0.0, 1.2),
            p.hitstun / 50.0,
            p.hitlag / 10.0,
            3.0 / 4.0,
            1.0,
            1.0 / 6.0,
            (p.self_vx / 4.0).clamp(-3.0, 3.0),
            (p.self_vy / 4.0).clamp(-3.0, 3.0),
            (p.attack_vx / 4.0).clamp(-3.0, 3.0),
            (p.attack_vy / 4.0).clamp(-3.0, 3.0),
            (p.ground_vx / 4.0).clamp(-3.0, 3.0),
            p.state_frame.clamp(0.0, 120.0) / 60.0,
            4.0 / 10.0,
        ];
        assert!(
            p.hitstun > 0.5 && p.hitlag > 0.0,
            "fixture must exercise hitstun and hitlag"
        );
        for (k, w) in want.iter().enumerate() {
            assert!((e.num[k] - w).abs() < 1e-7, "num[{k}] = {} want {w}", e.num[k]);
        }
        assert!((e.num[34] - 300.0 / 28800.0).abs() < 1e-7);
        assert_eq!(e.cat, [0x41, 0x160, 20, 9, 4]);
    }

    #[test]
    fn encode_first_swaps_blocks() {
        let f = frame();
        let (a, b) = (encode_frame(&f, 0), encode_frame(&f, 1));
        assert_eq!(b.num[0..PB], a.num[PB..2 * PB]);
        assert_eq!(b.num[PB..2 * PB], a.num[0..PB]);
        assert_eq!(b.num[34], a.num[34]);
        assert_eq!(b.cat, [a.cat[1], a.cat[0], a.cat[3], a.cat[2], a.cat[4]]);
    }

    #[test]
    fn encode_clips_categories_and_frame() {
        let mut f = frame();
        f.frame = -50;
        f.p[0].action = 5000;
        f.p[1].char_id = 200;
        f.stage = 999;
        let e = encode_frame(&f, 0);
        assert_eq!(e.num[34], 0.0);
        assert_eq!(e.cat, [1023, 0x160, 20, 38, 6]);
    }

    fn timeline() -> Vec<replay::FrameState> {
        let base = frame();
        (-123..=200)
            .map(|n| {
                let mut f = base;
                f.frame = n;
                f.p[0].percent = (n + 123) as f32;
                f
            })
            .collect()
    }

    fn idx(frames: &[replay::FrameState], n: i32) -> usize {
        frames.iter().position(|f| f.frame == n).unwrap()
    }

    #[test]
    fn history_clamps_at_frame_zero() {
        let fs = timeline();
        let h = history(&fs, idx(&fs, 5), 0);
        // Steps -55..=-5 clamp to frame 0; the newest step is frame 5 itself.
        let zero = encode_frame(&fs[idx(&fs, 0)], 0);
        for s in &h[..HISTORY_STEPS - 1] {
            assert_eq!(*s, zero);
        }
        assert_eq!(h[HISTORY_STEPS - 1], encode_frame(&fs[idx(&fs, 5)], 0));

        let h = history(&fs, idx(&fs, 100), 1);
        for (k, s) in h.iter().enumerate() {
            let n = 40 + (k as i32) * HISTORY_STRIDE as i32;
            assert_eq!(*s, encode_frame(&fs[idx(&fs, n)], 1), "step {k}");
        }
    }

    #[test]
    fn history_before_game_start_repeats_current() {
        let fs = timeline();
        let i = idx(&fs, -10);
        let h = history(&fs, i, 0);
        assert!(h.iter().all(|s| *s == encode_frame(&fs[i], 0)));
    }

    #[test]
    fn move_category_buckets() {
        for (a, c) in [
            (0x2C, 0),
            (0x31, 0),
            (0x32, 1),
            (0x33, 2),
            (0x39, 2),
            (0x3A, 3),
            (0x3F, 3),
            (0x40, 3),
            (0x41, 4),
            (0x46, 4),
            (0x4A, 4),
            (0xD4, 5),
            (0xDE, 5),
            (0x155, 6),
            (0x160, 6),
            (0x0E, 7),
            (0x4B, 7),
            (0x154, 7),
        ] {
            assert_eq!(move_category(a), c, "action {a:#x}");
        }
    }
}
