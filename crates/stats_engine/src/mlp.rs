//! Plain-f32 inference for `GMSITE01` MLPs, and the shared input embedding.

use crate::encoding::Feat;
use crate::weights::Weights;

/// The model input for one frame: `num`, then the embeddings `e.act[cat0]`, `e.act[cat1]`,
/// `e.ch[cat2]`, `e.ch[cat3]`, `e.st[cat4]` and, when given, row `idx` of the tensor named
/// by `extra_cat` (the trained embeddings' step order plus the stage embedding). Indices past a
/// table clip to its last row.
///
/// # Panics
/// When an embedding tensor is missing or not 2-D; check with [`check_embed`] at load.
pub fn embed(w: &Weights, f: &Feat, extra_cat: Option<(&str, u16)>) -> Vec<f32> {
    let mut x = Vec::with_capacity(f.num.len() + 64);
    x.extend_from_slice(&f.num);
    let mut row = |name: &str, idx: u16| {
        let (shape, data) = w
            .tensor(name)
            .unwrap_or_else(|| panic!("weights have no {name} embedding"));
        let [rows, dim] = shape[..] else {
            panic!("{name} is not a 2-D embedding")
        };
        let r = usize::from(idx).min(rows.saturating_sub(1));
        x.extend_from_slice(&data[r * dim..(r + 1) * dim]);
    };
    row("e.act", f.cat[0]);
    row("e.act", f.cat[1]);
    row("e.ch", f.cat[2]);
    row("e.ch", f.cat[3]);
    row("e.st", f.cat[4]);
    if let Some((name, idx)) = extra_cat {
        row(name, idx);
    }
    x
}

/// `Err` unless every table [`embed`] reads with `extra` is present, 2-D and non-empty.
pub fn check_embed(w: &Weights, extra: Option<&str>) -> Result<(), String> {
    for name in ["e.act", "e.ch", "e.st"].into_iter().chain(extra) {
        match w.tensor(name) {
            Some((&[rows, dim], _)) if rows > 0 && dim > 0 => {}
            Some((shape, _)) => return Err(format!("{name} has shape {shape:?}, expected [rows, dim]")),
            None => return Err(format!("weights have no {name} embedding")),
        }
    }
    Ok(())
}

/// `bias + row · x` with eight running sums, so the compiler can vectorise it (the sum order
/// differs from a plain fold by float rounding only).
#[inline]
pub(crate) fn dot(bias: f32, row: &[f32], x: &[f32]) -> f32 {
    let (rc, rt) = row.as_chunks::<8>();
    let (xc, xt) = x.as_chunks::<8>();
    let mut acc = [0.0f32; 8];
    for (r, v) in rc.iter().zip(xc) {
        for k in 0..8 {
            acc[k] += r[k] * v[k];
        }
    }
    let tail = rt.iter().zip(xt).fold(0.0, |a, (&w, &v)| a + w * v);
    bias + ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7])) + tail
}

/// `out = w · x + b` for a row-major `[out, x.len()]` matrix.
pub(crate) fn matvec(w: &[f32], b: &[f32], x: &[f32], out: &mut [f32]) {
    let n = x.len();
    for (o, (y, &bias)) in out.iter_mut().zip(b).enumerate() {
        *y = dot(bias, &w[o * n..(o + 1) * n], x);
    }
}

#[derive(Debug, Clone)]
struct Linear {
    w: Vec<f32>, // [out * inp], row-major as torch stores it
    b: Vec<f32>, // [out]
    inp: usize,
}

/// Linear layers `{prefix}.{i}.weight/bias` in index order, ReLU between them and no final
/// activation (a `torch.nn.Sequential` of Linear/ReLU/Dropout, with the gaps in `i` being
/// the parameter-free layers).
#[derive(Debug, Clone)]
pub struct Mlp {
    layers: Vec<Linear>,
}

impl Mlp {
    pub fn from_weights(w: &Weights, prefix: &str) -> Result<Mlp, String> {
        let mut idx: Vec<usize> = w
            .tensor_names()
            .filter_map(|n| {
                n.strip_prefix(prefix)?
                    .strip_prefix('.')?
                    .strip_suffix(".weight")?
                    .parse()
                    .ok()
            })
            .collect();
        idx.sort_unstable();
        if idx.is_empty() {
            return Err(format!("no layers {prefix}.N.weight"));
        }
        let mut layers: Vec<Linear> = Vec::with_capacity(idx.len());
        for i in idx {
            let (ws, wd) = w.tensor(&format!("{prefix}.{i}.weight")).expect("listed above");
            let (bs, bd) = w
                .tensor(&format!("{prefix}.{i}.bias"))
                .ok_or(format!("no {prefix}.{i}.bias"))?;
            let [out, inp] = ws[..] else {
                return Err(format!("{prefix}.{i}.weight has shape {ws:?}"));
            };
            if bs != [out] {
                return Err(format!("{prefix}.{i}.bias has shape {bs:?}, expected [{out}]"));
            }
            if let Some(prev) = layers.last() {
                if prev.b.len() != inp {
                    return Err(format!(
                        "{prefix}.{i} takes {inp} inputs, the layer before gives {}",
                        prev.b.len()
                    ));
                }
            }
            layers.push(Linear {
                w: wd.to_vec(),
                b: bd.to_vec(),
                inp,
            });
        }
        Ok(Mlp { layers })
    }

    /// Width of the input vector.
    pub fn in_dim(&self) -> usize {
        self.layers[0].inp
    }

    /// Width of the output vector.
    pub fn out_dim(&self) -> usize {
        self.layers.last().map_or(0, |l| l.b.len())
    }

    /// # Panics
    /// When `x.len() != self.in_dim()`.
    pub fn forward(&self, x: &[f32]) -> Vec<f32> {
        assert_eq!(x.len(), self.in_dim(), "Mlp input width");
        let last = self.layers.len() - 1;
        let mut h = x.to_vec();
        for (k, l) in self.layers.iter().enumerate() {
            let mut y = vec![0.0; l.b.len()];
            matvec(&l.w, &l.b, &h, &mut y);
            if k < last {
                relu(&mut y);
            }
            h = y;
        }
        h
    }

    /// [`Mlp::forward`] with a ReLU on the output as well: the punish trunk, and the GRU
    /// model's one-layer `inp` and `cur` blocks. The training side's forward pass
    /// applies the same ReLU after the trunk; this is the one place the Rust side does.
    pub fn forward_relu(&self, x: &[f32]) -> Vec<f32> {
        let mut h = self.forward(x);
        relu(&mut h);
        h
    }
}

fn relu(v: &mut [f32]) {
    v.iter_mut().for_each(|x| *x = x.max(0.0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{Feat, ENCODING_VERSION, NCAT, NNUM};
    use crate::testkit::{synthetic_weights, write_gmsite01};
    use crate::weights::Weights;

    fn feat() -> Feat {
        let mut num = [0.0; NNUM];
        for (k, v) in num.iter_mut().enumerate() {
            *v = k as f32 * 0.1;
        }
        Feat {
            num,
            cat: [3, 5, 2, 7, 4],
        }
    }

    #[test]
    fn embed_order_and_extra() {
        let t = [
            (
                "e.act".to_string(),
                vec![8, 2],
                (0..16).map(|v| v as f32).collect(),
            ),
            (
                "e.ch".to_string(),
                vec![8, 1],
                (0..8).map(|v| 100.0 + v as f32).collect(),
            ),
            (
                "e.st".to_string(),
                vec![8, 1],
                (0..8).map(|v| 200.0 + v as f32).collect(),
            ),
            (
                "e.mv".to_string(),
                vec![8, 1],
                (0..8).map(|v| 300.0 + v as f32).collect(),
            ),
        ];
        let w = Weights::from_bytes(&write_gmsite01(
            "punish",
            1,
            ENCODING_VERSION,
            "mlp",
            &["dmg"],
            &t,
        ))
        .unwrap();
        let f = feat();
        let x = embed(&w, &f, None);
        assert_eq!(x.len(), NNUM + 2 + 2 + 1 + 1 + 1);
        assert_eq!(x[..NNUM], f.num);
        assert_eq!(x[NNUM..], [6.0, 7.0, 10.0, 11.0, 102.0, 107.0, 204.0]);
        let x = embed(&w, &f, Some(("e.mv", 6)));
        assert_eq!(*x.last().unwrap(), 306.0);
        // Indices past the table clip to its last row.
        let mut g = f;
        g.cat[0] = 999;
        assert_eq!(embed(&w, &g, None)[NNUM..NNUM + 2], [14.0, 15.0]);
        let _ = NCAT;
    }

    #[test]
    fn mlp_forward_relu_between_layers_only() {
        // Layers net.0 (2->2) and net.3 (2->1); indices need not be contiguous.
        let t = [
            ("net.0.weight".to_string(), vec![2, 2], vec![1.0, 0.0, 0.0, -1.0]),
            ("net.0.bias".to_string(), vec![2], vec![0.0, 0.0]),
            ("net.3.weight".to_string(), vec![1, 2], vec![2.0, 5.0]),
            ("net.3.bias".to_string(), vec![1], vec![-10.0]),
        ];
        let w =
            Weights::from_bytes(&write_gmsite01("danger", 1, ENCODING_VERSION, "mlp", &["p"], &t)).unwrap();
        let m = Mlp::from_weights(&w, "net").unwrap();
        assert_eq!(m.in_dim(), 2);
        // h = relu([3, -4]) = [3, 0]; out = 2*3 + 0 - 10 = -4 (no final activation).
        assert_eq!(m.forward(&[3.0, 4.0]), vec![-4.0]);
        assert_eq!(m.forward_relu(&[3.0, 4.0]), vec![0.0]);
        assert_eq!(m.forward_relu(&[6.0, 0.0]), vec![2.0]);
        assert!(Mlp::from_weights(&w, "trunk").is_err());
    }

    #[test]
    fn mlp_rejects_mismatched_shapes() {
        let t = [
            ("net.0.weight".to_string(), vec![2, 2], vec![0.0; 4]),
            ("net.0.bias".to_string(), vec![2], vec![0.0; 2]),
            ("net.1.weight".to_string(), vec![1, 3], vec![0.0; 3]),
            ("net.1.bias".to_string(), vec![1], vec![0.0]),
        ];
        let w =
            Weights::from_bytes(&write_gmsite01("danger", 1, ENCODING_VERSION, "mlp", &["p"], &t)).unwrap();
        assert!(Mlp::from_weights(&w, "net").is_err());
    }

    #[test]
    fn synthetic_danger_mlp_runs_on_embedding() {
        let w = Weights::from_bytes(&synthetic_weights("danger", "mlp", &["p"], 1)).unwrap();
        let m = Mlp::from_weights(&w, "net").unwrap();
        let x = embed(&w, &feat(), None);
        assert_eq!(x.len(), m.in_dim());
        let y = m.forward(&x);
        assert_eq!(y.len(), 1);
        assert!(y[0].is_finite());
        let w = Weights::from_bytes(&synthetic_weights("punish", "mlp", &["dmg", "kill"], 1)).unwrap();
        let m = Mlp::from_weights(&w, "trunk").unwrap();
        assert_eq!(embed(&w, &feat(), Some(("e.mv", 3))).len(), m.in_dim());
    }
}
