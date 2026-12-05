//! Synthetic weights for tests: seeded random numbers in the real shapes. Never real weights.

use crate::encoding::{ACT_VOCAB, CH_VOCAB, ENCODING_VERSION, NNUM, ST_VOCAB};
use crate::weights::{FORMAT_VERSION, MAGIC};

/// One tensor: `(name, shape, data)`.
pub type TensorSpec = (String, Vec<usize>, Vec<f32>);

/// Serialise a `GMSITE01` file. No size cap: tests use it to build oversized files.
pub fn write_gmsite01(
    model: &str,
    version: u32,
    encoding: u32,
    arch: &str,
    heads: &[&str],
    tensors: &[TensorSpec],
) -> Vec<u8> {
    let header = serde_json::json!({
        "model": model,
        "version": version,
        "encoding": encoding,
        "arch": arch,
        "history": {"steps": crate::HISTORY_STEPS, "stride": crate::HISTORY_STRIDE},
        "heads": heads,
        "dmg_scale": 100.0,
        "tensors": tensors.iter().map(|(n, s, _)| serde_json::json!({"name": n, "shape": s})).collect::<Vec<_>>(),
    });
    let json = serde_json::to_vec(&header).expect("header serialises");
    let mut b = Vec::new();
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    b.extend_from_slice(&(json.len() as u32).to_le_bytes());
    b.extend_from_slice(&json);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    for (_, shape, data) in tensors {
        assert_eq!(
            shape.iter().product::<usize>(),
            data.len(),
            "tensor data does not fill its shape"
        );
        for v in data {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    b
}

/// SplitMix64, so the bytes are stable across platforms and Rust versions.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [-0.1, 0.1).
    fn weight(&mut self) -> f32 {
        ((self.next() >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.2
    }
}

/// A seeded random `GMSITE01` file for `model` (`danger`, `punish`, ...) with `arch` `mlp` or
/// `gru`, in the tensor layout of the site models:
/// - embeddings `e.act`, `e.ch`, `e.st` (and `e.mv` [8, 4] for `punish`);
/// - `mlp`: `net.{0,3,6}` with one output per head, or for `punish` a trunk `trunk.{0,3}` and
///   one linear head `{head}.weight/bias` per head;
/// - `gru`: the GRU layout (`inp.0`, `gru.*_l0`, `cur.0`, `head.{0,3,6}`).
pub fn synthetic_weights(model: &str, arch: &str, heads: &[&str], seed: u64) -> Vec<u8> {
    let mut b = Builder {
        rng: Rng(seed),
        t: Vec::new(),
    };
    b.add("e.act", &[ACT_VOCAB, 16]);
    b.add("e.ch", &[CH_VOCAB, 8]);
    b.add("e.st", &[ST_VOCAB, 4]);
    let punish = model == "punish";
    if punish {
        b.add("e.mv", &[8, 4]);
    }
    let input = NNUM + 2 * 16 + 2 * 8 + 4 + if punish { 4 } else { 0 };
    let nh = heads.len().max(1);
    match (arch, punish) {
        ("gru", _) => {
            let h = 16;
            b.linear("inp.0", h, input);
            // torch.nn.GRU parameter names and shapes.
            b.add("gru.weight_ih_l0", &[3 * h, h]);
            b.add("gru.weight_hh_l0", &[3 * h, h]);
            b.add("gru.bias_ih_l0", &[3 * h]);
            b.add("gru.bias_hh_l0", &[3 * h]);
            b.linear("cur.0", h, input);
            b.linear("head.0", 32, 2 * h + 4);
            b.linear("head.3", 16, 32);
            b.linear("head.6", nh, 16);
        }
        (_, true) => {
            b.linear("trunk.0", 32, input);
            b.linear("trunk.3", 32, 32);
            for head in heads {
                b.linear(head, 1, 32);
            }
        }
        _ => {
            b.linear("net.0", 32, input);
            b.linear("net.3", 16, 32);
            b.linear("net.6", nh, 16);
        }
    }
    write_gmsite01(model, 1, ENCODING_VERSION, arch, heads, &b.t)
}

struct Builder {
    rng: Rng,
    t: Vec<TensorSpec>,
}

impl Builder {
    fn add(&mut self, name: &str, shape: &[usize]) {
        let n = shape.iter().product();
        let data = (0..n).map(|_| self.rng.weight()).collect();
        self.t.push((name.to_string(), shape.to_vec(), data));
    }

    fn linear(&mut self, name: &str, out: usize, inp: usize) {
        self.add(&format!("{name}.weight"), &[out, inp]);
        self.add(&format!("{name}.bias"), &[out]);
    }
}

/// A seeded random danger model in the site models' shapes for hidden width `h`:
/// `mlp` is `DangerMLP(h)` (`net.{0,3,6,9}`: h, h/2, h/4, 1), `gru` is `DangerGRU(h)`
/// (`inp.0`, `gru.*_l0`, `cur.0`, `head.{0,3,6}`: 256, 64, 1). For the speed check.
pub fn site_danger_weights(arch: &str, h: usize, seed: u64) -> Vec<u8> {
    let mut b = Builder {
        rng: Rng(seed),
        t: Vec::new(),
    };
    b.add("e.act", &[ACT_VOCAB, 16]);
    b.add("e.ch", &[CH_VOCAB, 8]);
    b.add("e.st", &[ST_VOCAB, 4]);
    let input = NNUM + 2 * 16 + 2 * 8 + 4;
    if arch == "gru" {
        b.linear("inp.0", h, input);
        b.add("gru.weight_ih_l0", &[3 * h, h]);
        b.add("gru.weight_hh_l0", &[3 * h, h]);
        b.add("gru.bias_ih_l0", &[3 * h]);
        b.add("gru.bias_hh_l0", &[3 * h]);
        b.linear("cur.0", h, input);
        b.linear("head.0", 256, 2 * h + 4);
        b.linear("head.3", 64, 256);
        b.linear("head.6", 1, 64);
    } else {
        b.linear("net.0", h, input);
        b.linear("net.3", h / 2, h);
        b.linear("net.6", h / 4, h / 2);
        b.linear("net.9", 1, h / 4);
    }
    write_gmsite01("danger", 1, ENCODING_VERSION, arch, &["p"], &b.t)
}

/// A seeded random punish model in the `PunishMLP(h)` shapes: `e.mv`
/// [8, 4], `trunk.{0,3,6}` (h, h/2, h/4), heads `dmg` and `kill` [1, h/4]. For the speed check.
pub fn site_punish_weights(h: usize, seed: u64) -> Vec<u8> {
    let mut b = Builder {
        rng: Rng(seed),
        t: Vec::new(),
    };
    b.add("e.act", &[ACT_VOCAB, 16]);
    b.add("e.ch", &[CH_VOCAB, 8]);
    b.add("e.st", &[ST_VOCAB, 4]);
    b.add("e.mv", &[8, 4]);
    let input = NNUM + 2 * 16 + 2 * 8 + 4 + 4;
    b.linear("trunk.0", h, input);
    b.linear("trunk.3", h / 2, h);
    b.linear("trunk.6", h / 4, h / 2);
    b.linear("dmg", 1, h / 4);
    b.linear("kill", 1, h / 4);
    write_gmsite01("punish", 1, ENCODING_VERSION, "mlp", &["dmg", "kill"], &b.t)
}

/// A one-layer danger `mlp` whose every weight is zero and whose logit is `bias`, so every
/// frame gets danger `sigmoid(bias)`.
pub fn constant_danger(bias: f32) -> Vec<u8> {
    let input = NNUM + 2 * 16 + 2 * 8 + 4;
    let zeros = |name: &str, shape: Vec<usize>| {
        let n = shape.iter().product();
        (name.to_string(), shape, vec![0.0; n])
    };
    let t = [
        zeros("e.act", vec![ACT_VOCAB, 16]),
        zeros("e.ch", vec![CH_VOCAB, 8]),
        zeros("e.st", vec![ST_VOCAB, 4]),
        zeros("net.0.weight", vec![1, input]),
        ("net.0.bias".to_string(), vec![1], vec![bias]),
    ];
    write_gmsite01("danger", 1, ENCODING_VERSION, "mlp", &["p"], &t)
}

/// A synthetic 1v1 game of `n` frames from frame -123: every 240 frames one side (taking
/// turns) is hit into a damage state for 30 frames (+12%), every 2,000 frames the side hit
/// loses a stock, and every 500 frames the other side techs in place after the hit. Ports 1
/// and 4, Fox (1) vs Marth (18) on Battlefield. Never real data.
pub fn synthetic_game(n: usize, seed: u32) -> Vec<replay::FrameState> {
    use replay::{FrameState, PlayerFrame};
    let base = |port: u8, char_id: u8| PlayerFrame {
        port,
        char_id,
        action: 0x0E,
        stocks: 4,
        facing: 1.0,
        ..PlayerFrame::default()
    };
    let mut p = [base(1, 1), base(4, 18)];
    let mut out = Vec::with_capacity(n);
    for k in 0..n {
        let frame = k as i32 - 123;
        let t = k as f32 + seed as f32 * 17.0;
        for (s, pl) in p.iter_mut().enumerate() {
            pl.x = 60.0 * (t / (90.0 + 40.0 * s as f32)).sin() + if s == 0 { -20.0 } else { 20.0 };
            pl.y = (10.0 * (t / 37.0).sin()).max(0.0);
            pl.airborne = pl.y > 0.0;
            pl.state_frame += 1.0;
            pl.facing = if s == 0 { 1.0 } else { -1.0 };
        }
        if frame >= 0 {
            let phase = frame % 240;
            let victim = ((frame / 240) % 2) as usize;
            let attacker = 1 - victim;
            if phase == 0 {
                p[victim].percent += 12.0;
                p[attacker].action = 0x41;
                p[attacker].state_frame = 0.0;
            }
            if phase < 30 {
                p[victim].action = 0x4B;
                p[victim].hitstun = (30 - phase) as f32;
            } else if phase == 30 {
                p[victim].action = if frame % 500 < 240 { 0xC7 } else { 0x0E };
                p[victim].hitstun = 0.0;
                p[attacker].action = 0x0E;
            } else if phase == 40 {
                p[victim].action = 0x0E;
            }
            if frame % 2000 == 29 && frame > 0 {
                p[victim].stocks = p[victim].stocks.saturating_sub(1).max(1);
                p[victim].percent = 0.0;
            }
        }
        out.push(FrameState {
            frame,
            stage: 31,
            p,
        });
    }
    out
}

/// The tiny deterministic `GMEVAL01` model of the win% tests. Never real weights.
pub fn winprob_model_bytes(nextra: usize) -> Vec<u8> {
    crate::winprob::model::testutil::synthetic_model_bytes(nextra)
}
