//! Win-probability model for 1v1 Slippi games.
//!
//! A port of the live eval bar's MLP (`GMEVAL01` weights). It reads the per-frame state from
//! `replay::frames`, evaluates the symmetric output `p_sym` and finds the decisive moment of
//! a game. The weights are never part of this repository; callers load them from a file.

pub(crate) mod model;
mod moment;
mod swing;

use std::path::Path;

use model::{EvalModel, FrameRaw, PlayerRaw};
use replay::{FrameState, PlayerFrame};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use moment::{decisive_moment, Moment};
pub use swing::{swings, Swing, SwingKind};

/// Games shorter than this many frames (10 s) get no series.
pub const MIN_FRAMES: usize = 600;

/// P(lower port wins) over a game, sampled every few frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Series {
    pub lower_port: u8,
    /// `(frame, p)` pairs in frame order.
    pub points: Vec<(i32, f32)>,
}

pub struct WinProb {
    model: EvalModel,
    id: String,
}

fn player(p: &PlayerFrame) -> PlayerRaw {
    PlayerRaw {
        // The model takes the INTERNAL character id, which is what Slippi's Post-Frame
        // Update carries, so no mapping is needed.
        char_id: p.char_id as i32,
        action: p.action as i32,
        x: p.x,
        y: p.y,
        facing: p.facing,
        percent: p.percent,
        shield: p.shield,
        hitstun: p.hitstun,
        hitlag: p.hitlag,
        stocks: p.stocks as i32,
        airborne: p.airborne as i32,
        jumps: p.jumps as i32,
        svx: p.self_vx,
        svy: p.self_vy,
        atkx: p.attack_vx,
        atky: p.attack_vy,
        grx: p.ground_vx,
        sframe: p.state_frame,
        combo: p.combo as i32,
    }
}

fn raw(f: &FrameState) -> FrameRaw {
    FrameRaw {
        // The live bar counts from the first playable frame; Slippi starts at -123.
        frame: f.frame.max(0),
        stage: f.stage as i32,
        p1: player(&f.p[0]),
        p2: player(&f.p[1]),
    }
}

impl WinProb {
    pub fn load(path: &Path) -> Result<WinProb, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_bytes(&bytes)
    }

    pub fn from_bytes(b: &[u8]) -> Result<WinProb, String> {
        let model = EvalModel::from_bytes(b)?;
        let id = hex::encode(Sha256::digest(b))[..12].to_string();
        Ok(WinProb { model, id })
    }

    /// First 12 hex chars of the SHA-256 of the weights.
    pub fn model_id(&self) -> String {
        self.id.clone()
    }

    /// P(lower port wins) on one frame (the live relay's line); `None` when not finite.
    pub fn eval(&self, f: &FrameState) -> Option<f32> {
        let (_, p) = self.model.eval_frame(&raw(f));
        p.is_finite().then_some(p)
    }

    /// P(lower port wins) at every `every`-th frame plus the last one. `None` for games under
    /// [`MIN_FRAMES`] or when any sampled probability is not finite.
    pub fn series(&self, frames: &[FrameState], every: usize) -> Option<Series> {
        if frames.len() < MIN_FRAMES {
            return None;
        }
        let every = every.max(1);
        let last = frames.len() - 1;
        let mut points = Vec::with_capacity(last / every + 2);
        let mut i = 0;
        loop {
            let f = &frames[i];
            let (_, p) = self.model.eval_frame(&raw(f));
            if !p.is_finite() {
                return None;
            }
            points.push((f.frame, p));
            if i == last {
                break;
            }
            i = (i + every).min(last);
        }
        Some(Series { lower_port: frames[0].p[0].port, points })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::model::testutil::synthetic_model_bytes;

    pub(crate) fn pf(port: u8, stocks: u8, percent: f32) -> PlayerFrame {
        PlayerFrame {
            port,
            char_id: 2,
            action: 14,
            x: 10.0,
            y: 0.0,
            facing: 1.0,
            percent,
            shield: 60.0,
            stocks,
            jumps: 2,
            ..Default::default()
        }
    }

    pub(crate) fn game(n: usize, ports: (u8, u8)) -> Vec<FrameState> {
        (0..n)
            .map(|i| FrameState {
                frame: i as i32 - 123,
                stage: 31,
                p: [pf(ports.0, 4, (i % 100) as f32), pf(ports.1, 3, 40.0)],
            })
            .collect()
    }

    fn wp() -> WinProb {
        WinProb::from_bytes(&synthetic_model_bytes(0)).unwrap()
    }

    #[test]
    fn synthetic_model_parses_and_evaluates() {
        let w = wp();
        assert_eq!(w.model_id().len(), 12);
        let f = raw(&game(1000, (1, 2))[500]);
        let (a, b) = w.model.eval_frame(&f);
        assert!((0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b));
    }

    #[test]
    fn mirror_symmetry() {
        let w = wp();
        let mut f = raw(&game(1000, (1, 2))[500]);
        f.p1.char_id = 20;
        f.p2.percent = 130.0;
        let swapped = FrameRaw { p1: f.p2, p2: f.p1, ..f };
        let (_, p) = w.model.eval_frame(&f);
        let (_, q) = w.model.eval_frame(&swapped);
        assert!((p + q - 1.0).abs() < 1e-4, "{p} {q}");
    }

    #[test]
    fn series_samples_every_n_and_last() {
        let s = wp().series(&game(900, (1, 2)), 60).unwrap();
        assert_eq!(s.points.len(), 16);
        assert_eq!(s.points[0].0, -123);
        assert_eq!(s.points[1].0, -63);
        assert_eq!(s.points[15].0, 900 - 1 - 123);
    }

    #[test]
    fn series_of_short_game_is_none() {
        assert!(wp().series(&game(300, (1, 2)), 60).is_none());
    }

    #[test]
    fn series_follows_lower_port_any_ports() {
        let s = wp().series(&game(700, (2, 4)), 60).unwrap();
        assert_eq!(s.lower_port, 2);
    }

    #[test]
    fn series_roundtrips_json() {
        let s = wp().series(&game(700, (1, 2)), 100).unwrap();
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Series>(&j).unwrap(), s);
    }

    /// 20 frames from `game`, with every encoded field pushed through its clips. The same
    /// frames recorded `tests/fixtures/winprob_encode_before.json` before the move.
    fn varied_frames() -> Vec<FrameState> {
        let g = game(900, (1, 2));
        (0..20usize)
            .map(|k| {
                let mut f = g[k * 45];
                let kf = k as f32;
                f.stage = [2u16, 3, 8, 28, 31, 32, 0, 40][k % 8];
                for (s, p) in f.p.iter_mut().enumerate() {
                    let o = s as f32 * 3.0;
                    p.x = kf * 40.0 - 400.0 + o;
                    p.y = kf * 20.0 - 100.0 - o;
                    p.facing = if (k + s) % 2 == 0 { -1.0 } else { 1.0 };
                    p.percent = kf * 61.0 + o;
                    p.shield = kf * 5.0 - o;
                    p.hitstun = [0.0, 0.3, 12.0, 400.0][(k + s) % 4];
                    p.hitlag = [0.0, 3.0, 150.0][(k + s) % 3];
                    p.stocks = ((k + s) % 6) as u8;
                    p.airborne = (k + s) % 2 == 1;
                    p.jumps = ((k + s) % 8) as u8;
                    p.self_vx = kf * 1.7 - 15.0 + o;
                    p.self_vy = 7.0 - kf * 0.9;
                    p.attack_vx = if k == 7 { f32::NAN } else { kf * 0.3 };
                    p.attack_vy = if k == 9 { f32::INFINITY } else { -kf * 0.8 };
                    p.ground_vx = if k == 11 { f32::NEG_INFINITY } else { kf - 10.0 };
                    p.state_frame = kf * 9.0 - 10.0 + o;
                    p.combo = (k + 2 * s) as u8;
                    p.char_id = (k * 3 + s) as u8;
                    p.action = (k * 97 + s * 5) as u16;
                }
                f
            })
            .collect()
    }

    fn u32s(v: &serde_json::Value) -> Vec<u32> {
        v.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as u32).collect()
    }

    #[test]
    fn winprob_encoding_unchanged() {
        use crate::winprob::model::{encode_features, MAX_NEXTRA, MAX_NIN};
        let before: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/winprob_encode_before.json")).unwrap();
        let rows = before["rows"].as_array().unwrap();
        let frames = varied_frames();
        assert_eq!(rows.len(), frames.len());
        for (f, row) in frames.iter().zip(rows) {
            assert_eq!(row["frame"].as_i64().unwrap() as i32, f.frame);
            let mut num = [0.0f32; MAX_NIN];
            let mut cat = [0usize; 5];
            encode_features(&raw(f), 0, &[0.0; MAX_NEXTRA], &mut num, &mut cat);
            let got: Vec<u32> = num[..35].iter().map(|v| v.to_bits()).collect();
            assert_eq!(got, u32s(&row["num_bits"]), "num at frame {}", f.frame);
            let got_cat: Vec<u32> = cat.iter().map(|&c| c as u32).collect();
            assert_eq!(got_cat, u32s(&row["cat"]), "cat at frame {}", f.frame);
        }
    }

    #[test]
    fn winprob_series_unchanged() {
        let before: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/winprob_series_before.json")).unwrap();
        let s = wp().series(&game(900, (1, 2)), 60).unwrap();
        assert_eq!(s.lower_port as u64, before["lower_port"].as_u64().unwrap());
        let want: Vec<(i32, u32)> = before["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_i64().unwrap() as i32, p[1].as_u64().unwrap() as u32))
            .collect();
        let got: Vec<(i32, u32)> = s.points.iter().map(|&(f, p)| (f, p.to_bits())).collect();
        assert_eq!(got, want);
    }

    /// Needs the owner's weights and golden file (frames with the training pipeline's own
    /// outputs), which are never committed.
    #[test]
    fn golden_matches_training_outputs() {
        let (Some(m), Some(g)) = (std::env::var_os("WINPROB_MODEL"), std::env::var_os("WINPROB_GOLDEN"))
        else {
            eprintln!("golden test skipped (WINPROB_MODEL / WINPROB_GOLDEN not set)");
            return;
        };
        let model = EvalModel::from_bytes(&std::fs::read(m).unwrap()).expect("load model");
        let root: serde_json::Value = serde_json::from_slice(&std::fs::read(g).unwrap()).unwrap();
        let frames = root["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 200);
        let pl = |o: &serde_json::Value| {
            let n = |k: &str| o[k].as_f64().unwrap();
            PlayerRaw {
                char_id: n("char") as i32,
                action: n("action") as i32,
                x: n("x") as f32,
                y: n("y") as f32,
                facing: n("facing") as f32,
                percent: n("percent") as f32,
                shield: n("shield") as f32,
                hitstun: n("hitstun") as f32,
                hitlag: n("hitlag") as f32,
                stocks: n("stocks") as i32,
                airborne: n("airborne") as i32,
                jumps: n("jumps") as i32,
                svx: n("svx") as f32,
                svy: n("svy") as f32,
                atkx: n("atkx") as f32,
                atky: n("atky") as f32,
                grx: n("grx") as f32,
                sframe: n("sframe") as f32,
                combo: n("combo") as i32,
            }
        };
        for fr in frames {
            let r = FrameRaw {
                frame: fr["frame"].as_i64().unwrap() as i32,
                stage: fr["stage"].as_i64().unwrap() as i32,
                p1: pl(&fr["p1"]),
                p2: pl(&fr["p2"]),
            };
            let (raw_p, sym) = model.eval_frame(&r);
            let er = (raw_p - fr["p_raw"].as_f64().unwrap() as f32).abs();
            let es = (sym - fr["p_sym"].as_f64().unwrap() as f32).abs();
            assert!(er < 1e-4 && es < 1e-4, "frame {}: raw err {er}, sym err {es}", r.frame);
        }
    }
}
