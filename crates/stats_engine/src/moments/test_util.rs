//! Hand-built frames for the detector tests: ports 1 and 2 on Final Destination, standing
//! (`0x0E`) at the centre on 4 stocks, from frame 0. Synthetic only.

use replay::{FrameState, PlayerFrame};

pub(crate) struct G(pub Vec<FrameState>);

impl G {
    pub fn new(n: i32) -> G {
        let base = |port: u8, char_id: u8| PlayerFrame {
            port,
            char_id,
            action: 0x0E,
            stocks: 4,
            jumps: 2,
            facing: 1.0,
            ..PlayerFrame::default()
        };
        G((0..n).map(|f| FrameState { frame: f, stage: 32, p: [base(1, 2), base(2, 9)] }).collect())
    }

    /// Applies `f` to side `side` on frames `from ..= to`.
    pub fn set(mut self, side: usize, from: i32, to: i32, f: impl Fn(&mut PlayerFrame, i32)) -> G {
        for s in self.0.iter_mut().filter(|s| s.frame >= from && s.frame <= to) {
            f(&mut s.p[side], s.frame);
        }
        self
    }

    /// Side `victim` is hit `hits` times by `attacker`'s action `atk` from `start`, every 12
    /// frames, `dmg` each, in hitstun (`0x4B`) until 15 frames after the last hit.
    pub fn hits(self, victim: usize, start: i32, hits: i32, dmg: f32, atk: u16) -> G {
        let last = start + 12 * (hits - 1);
        let attacker = 1 - victim;
        let g = self.set(victim, start, last + 15, |p, _| {
            p.action = 0x4B;
            p.hitstun = 10.0;
        });
        let g = g.set(attacker, start, last + 15, move |p, _| p.action = atk);
        // The percent steps on each hit and stays after.
        let base = g.0.iter().find(|s| s.frame == start - 1).map_or(0.0, |s| s.p[victim].percent);
        g.set(victim, start, i32::MAX, move |p, f| {
            let n = ((f.min(last) - start) / 12 + 1) as f32;
            p.percent = base + n * dmg;
        })
    }

    /// Side `side` loses a stock at frame `at` (percent back to 0).
    pub fn kill(self, side: usize, at: i32) -> G {
        self.set(side, at, i32::MAX, |p, f| {
            p.stocks -= 1;
            if f >= at {
                p.percent = 0.0;
            }
        })
        // Only the first frame's drop matters to the percent; later frames keep 0 until a hit.
    }

    pub fn frames(&self) -> &[FrameState] {
        &self.0
    }
}
