//! Writes the synthetic `.slp` fixtures for `tests/conversions.rs` into
//! `tests/fixtures/conv/`. Every scenario is a hand-built 1v1 game; nothing here comes
//! from a real replay. Run: `cargo run -p stats_engine --example conv_fixtures`.
//! The `*.slippi.json` expectations are produced separately by slippi-js.

use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use std::path::PathBuf;

const WAIT: u16 = 0x0E;
const DAMAGE: u16 = 0x4B;
const DAMAGE_FALL: u16 = 0x26;
const DYING: u16 = 0x00;
const JAB: u16 = 0x2C;
const GRAB: u16 = 0xD4;
const PUMMEL: u16 = 0xD9;
const CAPTURE: u16 = 0xDF;
const CAPTURE_WAIT: u16 = 0xE1;
const CMD_GRAB: u16 = 0x10A;
const BARREL_WAIT: u16 = 0x125;

/// Frame index `t` 0 is game frame -123.
struct Sim {
    n: usize,
    action: [Vec<u16>; 2],
    percent: [Vec<f32>; 2],
    stocks: [Vec<u8>; 2],
    counter: [Vec<f32>; 2],
}

impl Sim {
    fn new(n: usize) -> Self {
        Sim {
            n,
            action: [vec![WAIT; n], vec![WAIT; n]],
            percent: [vec![0.0; n], vec![0.0; n]],
            stocks: [vec![4; n], vec![4; n]],
            counter: [vec![0.0; n], vec![0.0; n]],
        }
    }
    /// Player `p` is in `action` for `t0..t1`, its state counter counting from 0.
    fn act(&mut self, p: usize, t0: usize, t1: usize, action: u16) {
        for t in t0..t1 {
            self.action[p][t] = action;
            self.counter[p][t] = (t - t0) as f32;
        }
    }
    /// From `t0` on, `p`'s percent is `pct`.
    fn pct_from(&mut self, p: usize, t0: usize, pct: f32) {
        for t in t0..self.n {
            self.percent[p][t] = pct;
        }
    }
    fn stocks_from(&mut self, p: usize, t0: usize, stocks: u8) {
        for t in t0..self.n {
            self.stocks[p][t] = stocks;
        }
    }
    fn build(&self) -> Vec<u8> {
        let mut b = SlpBuilder::new()
            .player(1, 2, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human);
        for t in 0..self.n {
            for p in 0..2 {
                let state = PlayerFrame {
                    port: p as u8 + 1,
                    char_id: if p == 0 { 2 } else { 9 },
                    action: self.action[p][t],
                    percent: self.percent[p][t],
                    stocks: self.stocks[p][t],
                    state_frame: self.counter[p][t],
                    facing: 1.0,
                    ..PlayerFrame::default()
                };
                b = b.pre_frame(t as i32 - 123, p as u8 + 1);
                b = b.frame_state(t as i32 - 123, p as u8 + 1, state);
            }
        }
        b.end(7, None).build()
    }
}

fn single_hit_reset() -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 196, 206, JAB);
    s.act(1, 200, 211, DAMAGE);
    s.pct_from(1, 200, 9.0);
    s
}

fn combo_kill() -> Sim {
    let mut s = Sim::new(700);
    for (i, t) in [200usize, 230, 260].into_iter().enumerate() {
        s.act(0, t - 4, t + 6, JAB);
        s.act(1, t, t + 28, DAMAGE);
        s.pct_from(1, t, 8.0 + 14.0 * (i as f32 + 1.0));
    }
    // The last hit launches; the victim dies at 300 and respawns with 0%.
    s.act(1, 288, 300, DAMAGE_FALL);
    s.act(1, 300, 350, DYING);
    s.stocks_from(1, 300, 3);
    s.pct_from(1, 300, 0.0);
    s
}

fn trade() -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 200, 212, DAMAGE);
    s.act(1, 200, 212, DAMAGE);
    s.pct_from(0, 200, 11.0);
    s.pct_from(1, 200, 12.0);
    s
}

fn counter_attack() -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 196, 206, JAB);
    s.act(1, 200, 211, DAMAGE);
    s.pct_from(1, 200, 9.0);
    // The victim hits back 25 frames later, before its own punish window has closed.
    s.act(1, 221, 231, JAB);
    s.act(0, 225, 236, DAMAGE);
    s.pct_from(0, 225, 13.0);
    s
}

fn grab_pummel_throw() -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 196, 200, GRAB);
    s.act(1, 200, 202, CAPTURE);
    s.act(1, 202, 235, CAPTURE_WAIT);
    s.act(0, 202, 235, WAIT);
    for (i, t) in [210usize, 220].into_iter().enumerate() {
        s.act(0, t, t + 4, PUMMEL);
        s.pct_from(1, t, 1.5 * (i as f32 + 1.0));
    }
    s.act(0, 235, 245, JAB);
    s.act(1, 235, 250, DAMAGE);
    s.pct_from(1, 235, 7.0);
    s
}

fn command_grab() -> Sim {
    let mut s = Sim::new(700);
    s.act(1, 200, 212, CMD_GRAB);
    s.act(1, 212, 222, DAMAGE);
    s.pct_from(1, 212, 10.0);
    s
}

fn barrel_wait_ignored() -> Sim {
    let mut s = Sim::new(700);
    s.act(1, 200, 300, BARREL_WAIT);
    s
}

fn open_at_game_end() -> Sim {
    let mut s = Sim::new(650);
    // The last hit lands 10 frames before the final frame (t 649).
    s.act(0, 635, 645, JAB);
    s.act(1, 639, 650, DAMAGE);
    s.pct_from(1, 639, 14.0);
    s
}

/// A hit, `wait` frames of actionable state, then a second hit.
fn reset_gap(wait: usize) -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 196, 206, JAB);
    s.act(1, 200, 201, DAMAGE);
    s.pct_from(1, 200, 5.0);
    let again = 201 + wait;
    s.act(1, again, again + 5, DAMAGE);
    s.pct_from(1, again, 11.0);
    s
}

/// Three hits four frames apart from one aerial; `restart` restarts its frame counter
/// before the later hits (a new move each time), otherwise it runs on (one multi-hit move).
fn multi_hit(restart: bool) -> Sim {
    let mut s = Sim::new(700);
    s.act(0, 196, 220, 0x41);
    if restart {
        s.act(0, 204, 208, 0x41);
        s.act(0, 208, 220, 0x41);
    }
    s.act(1, 200, 224, DAMAGE);
    for (i, t) in [200usize, 204, 208].into_iter().enumerate() {
        s.pct_from(1, t, 2.0 * (i as f32 + 1.0));
    }
    s
}

fn main() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conv");
    std::fs::create_dir_all(&dir).expect("fixture dir");
    let scenarios: [(&str, Sim); 12] = [
        ("single_hit_reset", single_hit_reset()),
        ("combo_kill", combo_kill()),
        ("trade", trade()),
        ("counter_attack", counter_attack()),
        ("grab_pummel_throw", grab_pummel_throw()),
        ("command_grab", command_grab()),
        ("barrel_wait_ignored", barrel_wait_ignored()),
        ("open_at_game_end", open_at_game_end()),
        ("reset_45", reset_gap(45)),
        ("reset_46", reset_gap(46)),
        ("multi_hit_one_move", multi_hit(false)),
        ("multi_hit_restart", multi_hit(true)),
    ];
    for (name, sim) in scenarios {
        std::fs::write(dir.join(format!("{name}.slp")), sim.build()).expect("write fixture");
        println!("wrote {name}.slp");
    }
}
