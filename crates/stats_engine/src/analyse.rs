//! The runtime API: one call per game for danger, openings (conversions with their expected
//! value) and habit counts, with whichever models are loaded.
//!
//! - **Danger** (side `k`, frames encoded with `k` first): P(side `k` loses a stock within 3 s),
//!   every [`DANGER_EVERY`] frames from frame 0, as the training data sampled it, plus the
//!   last frame. An `mlp` model reads the newest frame, a `gru` model the [`crate::history`]
//!   window.
//! - **Openings:** [`crate::conversions`], each with the punish model's expected damage and
//!   P(kill) from the state on the frame before its first hit (clamped to the first frame),
//!   the attacker first, as the training rows were built.
//! - **Habits:** [`crate::habits`], and [`splits`] to pull small counts towards a population
//!   prior. The recap's band is the viewer's rating quantile among rated ladder players (an
//!   unrated viewer gets `None`, the `"all"` prior); Moonwalk always passes `None`.

use std::collections::BTreeMap;

use replay::FrameState;
use serde::Serialize;

use crate::conversions::{conversions, Conversion};
use crate::encoding::{encode_frame, history_rows, move_category, Feat, NCAT, NNUM};
use crate::gru::{sigmoid, Gru};
use crate::habits::{habits, shrink, HabitCounts, PopTable, SHRINK_K};
use crate::mlp::{check_embed, embed, Mlp};
use crate::weights::Weights;

/// Frames between danger points.
pub const DANGER_EVERY: usize = 10;
/// Danger at or above this counts as time in danger.
pub const DANGER_LINE: f32 = 0.5;
/// The punish model was trained on damage clipped to `[0, DMG_MAX]`.
pub const DMG_MAX: f32 = 150.0;

/// Width of [`embed`]'s output for these weights.
fn embed_width(w: &Weights, extra: Option<&str>) -> usize {
    let f = Feat {
        num: [0.0; NNUM],
        cat: [0; NCAT],
    };
    embed(w, &f, extra.map(|e| (e, 0))).len()
}

fn expect_model(w: &Weights, model: &str) -> Result<(), String> {
    if w.model != model {
        return Err(format!("these are {} weights, not {model}", w.model));
    }
    Ok(())
}

#[derive(Debug, Clone)]
enum DangerNet {
    Mlp(Mlp),
    Gru(Gru),
}

/// The danger model (`GMSITE01`, model `danger`, head `p`, arch `mlp` or `gru`).
#[derive(Debug, Clone)]
pub struct DangerModel {
    w: Weights,
    net: DangerNet,
}

impl DangerModel {
    pub fn from_bytes(b: &[u8]) -> Result<DangerModel, String> {
        let w = Weights::from_bytes(b)?;
        expect_model(&w, "danger")?;
        if w.heads != ["p"] {
            return Err(format!("danger heads are {:?}, expected [\"p\"]", w.heads));
        }
        check_embed(&w, None)?;
        let width = embed_width(&w, None);
        let net = if w.arch == "gru" {
            let g = Gru::from_weights(&w)?;
            if g.in_dim() != width {
                return Err(format!("the GRU takes {} inputs, the embedding gives {width}", g.in_dim()));
            }
            DangerNet::Gru(g)
        } else {
            let m = Mlp::from_weights(&w, "net")?;
            if m.in_dim() != width || m.out_dim() != 1 {
                return Err(format!(
                    "net is {} -> {}, expected {width} -> 1",
                    m.in_dim(),
                    m.out_dim()
                ));
            }
            DangerNet::Mlp(m)
        };
        Ok(DangerModel { w, net })
    }

    pub fn id(&self) -> &str {
        &self.w.id
    }

    /// P(`side` loses a stock within 3 s) at `frames[i]`; a `gru` model reads the
    /// [`crate::history`] window of `frames` ending at `i`.
    pub fn at(&self, frames: &[FrameState], side: usize, i: usize) -> f32 {
        self.series(frames, side, &[i])[0].1
    }

    /// Danger for `side` at each of `points` (indices into `frames`).
    pub(crate) fn series(&self, frames: &[FrameState], side: usize, points: &[usize]) -> Vec<(i32, f32)> {
        let x = |i: usize| embed(&self.w, &encode_frame(&frames[i], side), None);
        match &self.net {
            DangerNet::Mlp(m) => points
                .iter()
                .map(|&i| (frames[i].frame, sigmoid(m.forward(&x(i))[0])))
                .collect(),
            DangerNet::Gru(g) => {
                // A row's gate inputs depend on its frame alone; on the 10-frame grid every
                // window reuses the rows of the points before it.
                let mut cache: Vec<Option<Vec<f32>>> = vec![None; frames.len()];
                points
                    .iter()
                    .map(|&i| {
                        let rows = history_rows(frames, i);
                        for &r in &rows {
                            if cache[r].is_none() {
                                cache[r] = Some(g.row(&x(r)));
                            }
                        }
                        let refs: Vec<&[f32]> =
                            rows.iter().map(|&r| cache[r].as_deref().expect("filled above")).collect();
                        (frames[i].frame, sigmoid(g.finish(&refs, &x(i))))
                    })
                    .collect()
            }
        }
    }
}

/// The punish value model (`GMSITE01`, model `punish`, arch `mlp`): a `trunk` MLP with a ReLU
/// after it ([`Mlp::forward_relu`]), then the linear heads `dmg` (damage / `dmg_scale`) and
/// `kill` (a logit), read as tensors `{head}.weight` / `{head}.bias`.
#[derive(Debug, Clone)]
pub struct PunishModel {
    w: Weights,
    trunk: Mlp,
    dmg: (Vec<f32>, f32),
    kill: (Vec<f32>, f32),
}

impl PunishModel {
    pub fn from_bytes(b: &[u8]) -> Result<PunishModel, String> {
        let w = Weights::from_bytes(b)?;
        expect_model(&w, "punish")?;
        if w.arch != "mlp" {
            return Err(format!("punish arch {:?} is not supported", w.arch));
        }
        check_embed(&w, Some("e.mv"))?;
        let trunk = Mlp::from_weights(&w, "trunk")?;
        let width = embed_width(&w, Some("e.mv"));
        if trunk.in_dim() != width {
            return Err(format!("trunk takes {} inputs, the embedding gives {width}", trunk.in_dim()));
        }
        let head = |name: &str| -> Result<(Vec<f32>, f32), String> {
            if !w.heads.iter().any(|h| h == name) {
                return Err(format!("punish weights have no {name} head"));
            }
            let (ws, wd) = w
                .tensor(&format!("{name}.weight"))
                .ok_or_else(|| format!("no {name}.weight"))?;
            let (bs, bd) = w
                .tensor(&format!("{name}.bias"))
                .ok_or_else(|| format!("no {name}.bias"))?;
            if ws != [1, trunk.out_dim()] || bs != [1] {
                return Err(format!(
                    "{name} head has shapes {ws:?} {bs:?}, expected [1, {}] [1]",
                    trunk.out_dim()
                ));
            }
            Ok((wd.to_vec(), bd[0]))
        };
        let dmg = head("dmg")?;
        let kill = head("kill")?;
        Ok(PunishModel { w, trunk, dmg, kill })
    }

    pub fn id(&self) -> &str {
        &self.w.id
    }

    /// `(expected damage, P(kill))` for a conversion by `attacker` from `frame`; the damage is
    /// clamped to `[0, DMG_MAX]`.
    pub fn predict(&self, frame: &FrameState, attacker: usize) -> (f32, f32) {
        let mv = u16::from(move_category(frame.p[attacker].action));
        let x = embed(&self.w, &encode_frame(frame, attacker), Some(("e.mv", mv)));
        let h = self.trunk.forward_relu(&x);
        let lin = |(wd, b): &(Vec<f32>, f32)| crate::mlp::dot(*b, wd, &h);
        let dmg = (lin(&self.dmg) * self.w.dmg_scale).clamp(0.0, DMG_MAX);
        (dmg, sigmoid(lin(&self.kill)))
    }
}

/// The loaded models; any may be missing.
#[derive(Debug, Clone, Default)]
pub struct Models {
    pub danger: Option<DangerModel>,
    pub punish: Option<PunishModel>,
    pub pop: Option<PopTable>,
}

impl Models {
    /// Loads `bytes` as model `kind` (`danger`, `punish` or `habits`, the population table)
    /// and returns its id (the weights' id, or the table's `version`). On an error the model
    /// loaded before stays.
    pub fn set(&mut self, kind: &str, bytes: &[u8]) -> Result<String, String> {
        match kind {
            "danger" => {
                let m = DangerModel::from_bytes(bytes)?;
                let id = m.id().to_owned();
                self.danger = Some(m);
                Ok(id)
            }
            "punish" => {
                let m = PunishModel::from_bytes(bytes)?;
                let id = m.id().to_owned();
                self.punish = Some(m);
                Ok(id)
            }
            "habits" => {
                if bytes.len() > crate::weights::MAX_BYTES {
                    return Err(format!("population table is {} bytes, over the 2 MiB cap", bytes.len()));
                }
                let t = PopTable::from_json(bytes)?;
                let id = t.version.clone();
                self.pop = Some(t);
                Ok(id)
            }
            _ => Err(format!("unknown model kind {kind:?}")),
        }
    }

    /// Unloads model `kind`; false for an unknown kind.
    pub fn clear(&mut self, kind: &str) -> bool {
        match kind {
            "danger" => self.danger = None,
            "punish" => self.punish = None,
            "habits" => self.pop = None,
            _ => return false,
        }
        true
    }

    /// Whether any model is loaded.
    pub fn any(&self) -> bool {
        self.danger.is_some() || self.punish.is_some() || self.pop.is_some()
    }

    /// `kind -> id` of every loaded model.
    pub fn ids(&self) -> BTreeMap<String, String> {
        let mut ids = BTreeMap::new();
        if let Some(m) = &self.danger {
            ids.insert("danger".to_owned(), m.id().to_owned());
        }
        if let Some(m) = &self.punish {
            ids.insert("punish".to_owned(), m.id().to_owned());
        }
        if let Some(t) = &self.pop {
            ids.insert("habits".to_owned(), t.version.clone());
        }
        ids
    }
}

/// One conversion and what the punish model expected of it (`None` without the model).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Opening {
    pub conv: Conversion,
    pub expected: Option<f32>,
    pub p_kill: Option<f32>,
}

/// One game's model results; sides follow [`FrameState::p`] (the lower port is side 0).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GameModels {
    pub lower_port: u8,
    /// Per side, `(frame, danger)` every [`DANGER_EVERY`] frames from frame 0, plus the last.
    pub danger: Option<[Vec<(i32, f32)>; 2]>,
    /// Per side, the share of danger points at or above [`DANGER_LINE`].
    pub danger_time: Option<[f32; 2]>,
    /// Per side, the first highest point.
    pub danger_peak: Option<[(i32, f32); 2]>,
    pub openings: Vec<Opening>,
    pub habits: [HabitCounts; 2],
    /// `kind -> id` of the models used.
    pub ids: BTreeMap<String, String>,
}

/// `(time in danger, peak)` of one side's series: the share of points at or above
/// [`DANGER_LINE`], and the first highest point (`(0, 0.0)` for an empty series).
pub fn danger_summary(series: &[(i32, f32)]) -> (f32, (i32, f32)) {
    if series.is_empty() {
        return (0.0, (0, 0.0));
    }
    let over = series.iter().filter(|&&(_, p)| p >= DANGER_LINE).count();
    let peak = series
        .iter()
        .copied()
        .fold((0, f32::NEG_INFINITY), |best, pt| if pt.1 > best.1 { pt } else { best });
    (over as f32 / series.len() as f32, peak)
}

/// Danger points: frames `>= 0` on the [`DANGER_EVERY`] grid, then the last frame.
pub(crate) fn danger_points(frames: &[FrameState]) -> Vec<usize> {
    let mut v: Vec<usize> = frames
        .iter()
        .enumerate()
        .filter(|(_, f)| f.frame >= 0 && (f.frame as usize).is_multiple_of(DANGER_EVERY))
        .map(|(i, _)| i)
        .collect();
    if let Some(last) = frames.len().checked_sub(1) {
        if v.last() != Some(&last) {
            v.push(last);
        }
    }
    v
}

/// [`analyse_frames`] on a whole `.slp`: refuses anything but a 1v1 with per-frame data
/// (Slippi 3.8 or newer).
pub fn analyse(models: &Models, file: &[u8]) -> Result<GameModels, String> {
    let frames = replay::frames(file).map_err(|e| e.to_string())?;
    Ok(analyse_frames(models, &frames))
}

/// Danger, openings and habits of one 1v1 game's frames, in frame order.
pub fn analyse_frames(models: &Models, frames: &[FrameState]) -> GameModels {
    let danger = models.danger.as_ref().map(|m| {
        let points = danger_points(frames);
        [m.series(frames, 0, &points), m.series(frames, 1, &points)]
    });
    let summary = danger
        .as_ref()
        .map(|d| [danger_summary(&d[0]), danger_summary(&d[1])]);
    let openings = conversions(frames)
        .into_iter()
        .map(|conv| {
            let (expected, p_kill) = match &models.punish {
                Some(m) => {
                    // The last frame before the first hit, clamped to the first frame.
                    let i = frames
                        .partition_point(|f| f.frame < conv.start_frame)
                        .saturating_sub(1);
                    let (e, k) = m.predict(&frames[i], conv.attacker);
                    (Some(e), Some(k))
                }
                None => (None, None),
            };
            Opening {
                conv,
                expected,
                p_kill,
            }
        })
        .collect();
    GameModels {
        lower_port: frames.first().map_or(0, |f| f.p[0].port),
        danger,
        danger_time: summary.map(|s| [s[0].0, s[1].0]),
        danger_peak: summary.map(|s| [s[0].1, s[1].1]),
        openings,
        habits: habits(frames),
        ids: models.ids(),
    }
}

/// Each habit group's split for one player (`None` where there is nothing to split).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Splits {
    pub tech: Option<Vec<f32>>,
    pub oos: Option<Vec<f32>>,
    pub ledge: Option<Vec<f32>>,
    pub getup: Option<Vec<f32>>,
}

/// `counts` pulled towards the population's split for the character `pair` (own, opponent)
/// and rating `band` ([`shrink`] with [`SHRINK_K`]); without a table, the raw splits.
pub fn splits(pop: Option<&PopTable>, counts: &HabitCounts, pair: (u8, u8), band: Option<u8>) -> Splits {
    let one = |group: &str, c: &[u32]| {
        let prior = pop.and_then(|t| t.prior(pair, band, group));
        shrink(c, prior.as_deref(), SHRINK_K)
    };
    Splits {
        tech: one("tech", &counts.tech),
        oos: one("oos", &counts.oos),
        ledge: one("ledge", &counts.ledge),
        getup: one("getup", &counts.getup),
    }
}
