//! Cross-checks the Rust encoding and MLP runtime against the Python exporter's golden files.
//! The synthetic fixtures are committed; the private check runs on the owner's weights only.

use replay::{FrameState, PlayerFrame};
use serde_json::Value;
use stats_engine::mlp::{embed, Mlp};
use stats_engine::{encode_frame, move_category, Weights};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn player(o: &Value) -> PlayerFrame {
    let f = |k: &str| o[k].as_f64().unwrap() as f32;
    let u = |k: &str| o[k].as_u64().unwrap();
    PlayerFrame {
        port: u("port") as u8,
        char_id: u("char_id") as u8,
        action: u("action") as u16,
        x: f("x"),
        y: f("y"),
        facing: f("facing"),
        percent: f("percent"),
        shield: f("shield"),
        hitstun: f("hitstun"),
        hitlag: f("hitlag"),
        stocks: u("stocks") as u8,
        airborne: o["airborne"].as_bool().unwrap(),
        jumps: u("jumps") as u8,
        self_vx: f("self_vx"),
        self_vy: f("self_vy"),
        attack_vx: f("attack_vx"),
        attack_vy: f("attack_vy"),
        ground_vx: f("ground_vx"),
        state_frame: f("state_frame"),
        combo: u("combo") as u8,
    }
}

fn frame_state(o: &Value) -> FrameState {
    FrameState {
        frame: o["frame"].as_i64().unwrap() as i32,
        stage: o["stage"].as_u64().unwrap() as u16,
        p: [player(&o["p"][0]), player(&o["p"][1])],
    }
}

fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

fn linear(w: &Weights, name: &str, x: &[f32]) -> f32 {
    let (ws, wd) = w.tensor(&format!("{name}.weight")).unwrap();
    let (_, bd) = w.tensor(&format!("{name}.bias")).unwrap();
    assert_eq!(ws, [1, x.len()]);
    wd.iter().zip(x).fold(bd[0], |a, (&w, &v)| a + w * v)
}

/// Run every golden case through the Rust encoding and model; returns the case count.
fn check(weights: &Path, golden: &Path) -> usize {
    let w = Weights::from_bytes(&std::fs::read(weights).unwrap()).expect("load weights");
    let g: Value = serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    assert_eq!(g["encoding"].as_u64().unwrap(), u64::from(stats_engine::ENCODING_VERSION));
    assert_eq!(g["model"].as_str().unwrap(), w.model);
    let punish = w.model == "punish";
    let net = Mlp::from_weights(&w, if punish { "trunk" } else { "net" }).unwrap();
    let cases = g["cases"].as_array().unwrap();
    for (n, c) in cases.iter().enumerate() {
        let frames: Vec<FrameState> = c["frames"].as_array().unwrap().iter().map(frame_state).collect();
        let first = c["first"].as_u64().unwrap() as usize;
        let last = frames.last().unwrap();
        let f = encode_frame(last, first);
        for (k, v) in c["feat"]["num"].as_array().unwrap().iter().enumerate() {
            let want = v.as_f64().unwrap() as f32;
            assert!((f.num[k] - want).abs() < 1e-6, "case {n} num[{k}] = {} want {want}", f.num[k]);
        }
        let cat: Vec<u16> = c["feat"]["cat"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u16).collect();
        assert_eq!(f.cat.to_vec(), cat, "case {n} cat");
        let extra = c["extra_cat"].as_u64().map(|v| v as u16);
        if let Some(e) = extra {
            // The exporter derives the move family from the first player's action.
            assert_eq!(u16::from(move_category(last.p[first].action)), e, "case {n} move_category");
        }
        let x = embed(&w, &f, extra.map(|e| ("e.mv", e)));
        let mut h = net.forward(&x);
        let out = c["out"].as_object().unwrap();
        let near = |key: &str, got: f32| {
            let want = out[key].as_f64().unwrap() as f32;
            let tol = 1e-4 * want.abs().max(1.0);
            assert!((got - want).abs() < tol, "case {n} {key} = {got} want {want}");
        };
        if punish {
            // `Mlp` has no final activation, so the trunk's last layer gets its ReLU here.
            h.iter_mut().for_each(|v| *v = v.max(0.0));
            near("dmg", linear(&w, "dmg", &h) * w.dmg_scale);
            near("p_kill", sigmoid(linear(&w, "kill", &h)));
        } else {
            near("p", sigmoid(h[0]));
        }
    }
    cases.len()
}

#[test]
fn synthetic_golden_matches_exporter() {
    for m in ["danger", "punish"] {
        let n = check(&fixture(&format!("synthetic_{m}.bin")), &fixture(&format!("synthetic_{m}_golden.json")));
        assert_eq!(n, 50, "{m} case count");
    }
}

/// Needs the owner's weights and golden file, which are never committed.
#[test]
fn golden_matches_exporter_private() {
    let (Some(m), Some(g)) = (std::env::var_os("SITE_MODEL"), std::env::var_os("SITE_GOLDEN")) else {
        eprintln!("golden test skipped (SITE_MODEL / SITE_GOLDEN not set)");
        return;
    };
    assert!(check(Path::new(&m), Path::new(&g)) > 0);
}
