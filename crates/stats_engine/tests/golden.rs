//! Cross-checks the Rust encoding and model runtime against the Python exporter's golden files.
//! Each case goes through the layer-by-layer `Mlp` path (mlp files) and through the runtime the
//! site calls (`DangerModel::at`, `PunishModel::predict`, any arch).
//! The synthetic fixtures are committed; the private check runs on the owner's weights only
//! (`SITE_MODEL` / `SITE_GOLDEN`), which are never committed.

use replay::{FrameState, PlayerFrame};
use serde_json::Value;
use stats_engine::analyse::{DangerModel, PunishModel, DMG_MAX};
use stats_engine::mlp::{embed, Mlp};
use stats_engine::{encode_frame, move_category, Weights};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn player(o: &Value) -> PlayerFrame {
    // The exporter writes non-finite numbers as null.
    let f = |k: &str| o[k].as_f64().map_or(f32::NAN, |v| v as f32);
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

/// Largest |Rust - golden| seen, per output: `p` / `p_kill` as probabilities, `dmg` as the raw
/// head (damage / dmg_scale), so all three sit on the exporter's 1e-4 scale.
#[derive(Debug, Default)]
struct Diffs {
    cases: usize,
    max: f32,
    by_key: std::collections::BTreeMap<&'static str, f32>,
}

impl Diffs {
    fn see(&mut self, n: usize, key: &'static str, got: f32, want: f32) {
        let d = (got - want).abs();
        assert!(d < 1e-4, "case {n} {key} = {got} want {want} (diff {d})");
        self.max = self.max.max(d);
        let e = self.by_key.entry(key).or_insert(0.0);
        *e = e.max(d);
    }
}

/// Run every golden case through the Rust encoding and model.
fn check(weights: &Path, golden: &Path) -> Diffs {
    let bytes = std::fs::read(weights).unwrap();
    let w = Weights::from_bytes(&bytes).expect("load weights");
    let g: Value = serde_json::from_slice(&std::fs::read(golden).unwrap()).unwrap();
    assert_eq!(g["encoding"].as_u64().unwrap(), u64::from(stats_engine::ENCODING_VERSION));
    assert_eq!(g["model"].as_str().unwrap(), w.model);
    let punish = w.model == "punish";
    let mlp = w.arch == "mlp";
    let net = mlp.then(|| Mlp::from_weights(&w, if punish { "trunk" } else { "net" }).unwrap());
    let danger_rt = (!punish).then(|| DangerModel::from_bytes(&bytes).expect("runtime loads danger"));
    let punish_rt = punish.then(|| PunishModel::from_bytes(&bytes).expect("runtime loads punish"));
    let mut d = Diffs::default();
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
        let out = c["out"].as_object().unwrap();
        let want = |key: &str| out[key].as_f64().unwrap() as f32;
        if let Some(net) = &net {
            let x = embed(&w, &f, extra.map(|e| ("e.mv", e)));
            // The punish trunk ends in a ReLU (`Mlp::forward_relu`), as the exporter's forward pass does.
            let h = if punish { net.forward_relu(&x) } else { net.forward(&x) };
            if punish {
                d.see(n, "dmg", linear(&w, "dmg", &h), want("dmg") / w.dmg_scale);
                d.see(n, "p_kill", sigmoid(linear(&w, "kill", &h)), want("p_kill"));
            } else {
                d.see(n, "p", sigmoid(h[0]), want("p"));
            }
        }
        // The runtime: a gru case's frames span its whole history window, newest last.
        if let Some(rt) = &danger_rt {
            d.see(n, "p", rt.at(&frames, first, frames.len() - 1), want("p"));
        }
        if let Some(rt) = &punish_rt {
            let (dmg, pk) = rt.predict(last, first);
            let clamped = want("dmg").clamp(0.0, DMG_MAX);
            d.see(n, "dmg", dmg / w.dmg_scale, clamped / w.dmg_scale);
            d.see(n, "p_kill", pk, want("p_kill"));
        }
    }
    d.cases = cases.len();
    d
}

#[test]
fn synthetic_golden_matches_exporter() {
    for m in ["danger", "punish"] {
        let d = check(&fixture(&format!("synthetic_{m}.bin")), &fixture(&format!("synthetic_{m}_golden.json")));
        assert_eq!(d.cases, 50, "{m} case count");
    }
}

/// Needs the owner's weights and golden file, which are never committed.
#[test]
fn golden_matches_exporter_private() {
    let (Some(m), Some(g)) = (std::env::var_os("SITE_MODEL"), std::env::var_os("SITE_GOLDEN")) else {
        eprintln!("golden test skipped (SITE_MODEL / SITE_GOLDEN not set)");
        return;
    };
    let d = check(Path::new(&m), Path::new(&g));
    assert!(d.cases > 0);
    let id = Weights::from_bytes(&std::fs::read(&m).unwrap()).unwrap().id;
    eprintln!("golden: {} cases, id {id}, max diff {:e} {:?}", d.cases, d.max, d.by_key);
}
