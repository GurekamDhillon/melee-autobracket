//! The danger GRU (the `DangerGRU` weights), over a
//! [`crate::history`] window of embedded frames.
//!
//! `logit = head([h_n, relu(cur(x_last)), e.st[stage]])`, where `h_n` is a one-layer
//! `torch.nn.GRU` (gate order r, z, n; `h_0 = 0`) run over `relu(inp(x_t))`, oldest first.
//! The stage embedding is the last `e.st` width of `x_last`, as [`crate::embed`] lays it out.

use crate::mlp::{matvec, Mlp};
use crate::weights::Weights;

#[derive(Debug, Clone)]
pub struct Gru {
    inp: Mlp,
    cur: Mlp,
    head: Mlp,
    /// `[3h, in]`, `[3h, h]`, `[3h]`, `[3h]`.
    w_ih: Vec<f32>,
    w_hh: Vec<f32>,
    b_ih: Vec<f32>,
    b_hh: Vec<f32>,
    h: usize,
    st_dim: usize,
}

impl Gru {
    pub fn from_weights(w: &Weights) -> Result<Gru, String> {
        let inp = Mlp::from_weights(w, "inp")?;
        let cur = Mlp::from_weights(w, "cur")?;
        let head = Mlp::from_weights(w, "head")?;
        let tensor = |name: &str| {
            w.tensor(name)
                .map(|(s, d)| (s.to_vec(), d.to_vec()))
                .ok_or_else(|| format!("weights have no {name}"))
        };
        let (sih, w_ih) = tensor("gru.weight_ih_l0")?;
        let (shh, w_hh) = tensor("gru.weight_hh_l0")?;
        let (sbi, b_ih) = tensor("gru.bias_ih_l0")?;
        let (sbh, b_hh) = tensor("gru.bias_hh_l0")?;
        let h = shh.first().copied().unwrap_or(0) / 3;
        let st_dim = match w.tensor("e.st") {
            Some((&[_, d], _)) => d,
            _ => return Err("weights have no 2-D e.st".into()),
        };
        if h == 0
            || sih != [3 * h, inp.out_dim()]
            || shh != [3 * h, h]
            || sbi != [3 * h]
            || sbh != [3 * h]
        {
            return Err(format!(
                "GRU shapes {sih:?} {shh:?} {sbi:?} {sbh:?} do not fit inp width {}",
                inp.out_dim()
            ));
        }
        if cur.in_dim() != inp.in_dim() {
            return Err(format!("cur takes {} inputs, inp {}", cur.in_dim(), inp.in_dim()));
        }
        if head.in_dim() != h + cur.out_dim() + st_dim || head.out_dim() != 1 {
            return Err(format!(
                "head is {} -> {}, expected {} -> 1",
                head.in_dim(),
                head.out_dim(),
                h + cur.out_dim() + st_dim
            ));
        }
        Ok(Gru {
            inp,
            cur,
            head,
            w_ih,
            w_hh,
            b_ih,
            b_hh,
            h,
            st_dim,
        })
    }

    /// Width of one embedded frame.
    pub fn in_dim(&self) -> usize {
        self.inp.in_dim()
    }

    /// The input-side gate pre-activations of one embedded frame, `W_ih relu(inp(x)) + b_ih`.
    /// They depend on that frame alone, so callers may cache them across windows.
    pub fn row(&self, x: &[f32]) -> Vec<f32> {
        let a = self.inp.forward_relu(x);
        let mut gi = vec![0.0; 3 * self.h];
        matvec(&self.w_ih, &self.b_ih, &a, &mut gi);
        gi
    }

    /// The logit for a window: `rows` from [`Gru::row`], oldest first, and the newest frame
    /// embedded.
    pub fn finish(&self, rows: &[&[f32]], x_last: &[f32]) -> f32 {
        let h = self.h;
        let mut hs = vec![0.0f32; h];
        let mut gh = vec![0.0f32; 3 * h];
        for (t, gi) in rows.iter().enumerate() {
            if t == 0 {
                gh.copy_from_slice(&self.b_hh); // W_hh h_0 = 0
            } else {
                matvec(&self.w_hh, &self.b_hh, &hs, &mut gh);
            }
            for j in 0..h {
                let r = sigmoid(gi[j] + gh[j]);
                let z = sigmoid(gi[h + j] + gh[h + j]);
                let n = (gi[2 * h + j] + r * gh[2 * h + j]).tanh();
                hs[j] = (1.0 - z) * n + z * hs[j];
            }
        }
        let mut x = hs;
        x.extend(self.cur.forward_relu(x_last));
        x.extend_from_slice(&x_last[x_last.len() - self.st_dim..]);
        self.head.forward(&x)[0]
    }
}

pub(crate) fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v).exp())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoding::{Feat, NNUM};
    use crate::mlp::embed;
    use crate::testkit::synthetic_weights;

    /// A plain, uncached re-statement of torch's GRU equations, to check [`Gru`] against.
    fn reference(w: &Weights, xs: &[Vec<f32>]) -> f32 {
        let t = |n: &str| w.tensor(n).unwrap().1.to_vec();
        let lin = |name: &str, x: &[f32]| -> Vec<f32> {
            let (s, wd) = w.tensor(&format!("{name}.weight")).unwrap();
            let b = t(&format!("{name}.bias"));
            (0..s[0])
                .map(|o| b[o] + (0..s[1]).map(|i| wd[o * s[1] + i] * x[i]).sum::<f32>())
                .collect()
        };
        let relu = |v: Vec<f32>| v.into_iter().map(|x| x.max(0.0)).collect::<Vec<_>>();
        let (wih, whh, bih, bhh) = (
            t("gru.weight_ih_l0"),
            t("gru.weight_hh_l0"),
            t("gru.bias_ih_l0"),
            t("gru.bias_hh_l0"),
        );
        let h = bhh.len() / 3;
        let mut hs = vec![0.0f32; h];
        for x in xs {
            let a = relu(lin("inp.0", x));
            let mv = |m: &[f32], v: &[f32], g: usize| -> Vec<f32> {
                (0..h)
                    .map(|j| (0..v.len()).map(|i| m[(g * h + j) * v.len() + i] * v[i]).sum())
                    .collect()
            };
            let next: Vec<f32> = (0..h)
                .map(|j| {
                    let ir = mv(&wih, &a, 0)[j] + bih[j];
                    let iz = mv(&wih, &a, 1)[j] + bih[h + j];
                    let inn = mv(&wih, &a, 2)[j] + bih[2 * h + j];
                    let hr = mv(&whh, &hs, 0)[j] + bhh[j];
                    let hz = mv(&whh, &hs, 1)[j] + bhh[h + j];
                    let hn = mv(&whh, &hs, 2)[j] + bhh[2 * h + j];
                    let r = sigmoid(ir + hr);
                    let z = sigmoid(iz + hz);
                    let n = (inn + r * hn).tanh();
                    (1.0 - z) * n + z * hs[j]
                })
                .collect();
            hs = next;
        }
        let last = xs.last().unwrap();
        let mut x = hs;
        x.extend(relu(lin("cur.0", last)));
        x.extend_from_slice(&last[last.len() - 4..]);
        let x = relu(lin("head.0", &x));
        let x = relu(lin("head.3", &x));
        lin("head.6", &x)[0]
    }

    #[test]
    fn gru_matches_reference() {
        let w = Weights::from_bytes(&synthetic_weights("danger", "gru", &["p"], 7)).unwrap();
        let g = Gru::from_weights(&w).unwrap();
        let xs: Vec<Vec<f32>> = (0..7u16)
            .map(|k| {
                let mut num = [0.0; NNUM];
                for (i, v) in num.iter_mut().enumerate() {
                    *v = ((i as f32 + 1.0) * (k as f32 + 0.5)).sin();
                }
                embed(&w, &Feat { num, cat: [k * 9, 3 + k, k, 2, k % 7] }, None)
            })
            .collect();
        assert_eq!(xs[0].len(), g.in_dim());
        let rows: Vec<Vec<f32>> = xs.iter().map(|x| g.row(x)).collect();
        let refs: Vec<&[f32]> = rows.iter().map(Vec::as_slice).collect();
        let got = g.finish(&refs, xs.last().unwrap());
        let want = reference(&w, &xs);
        assert!((got - want).abs() < 1e-5, "{got} vs {want}");
        assert!(Gru::from_weights(&Weights::from_bytes(&synthetic_weights("danger", "mlp", &["p"], 7)).unwrap()).is_err());
    }
}
