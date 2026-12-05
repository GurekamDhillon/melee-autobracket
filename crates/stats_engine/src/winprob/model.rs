//! The `GMEVAL01` MLP: feature encoding, mirroring and plain-f32 inference. Ported from the
//! live eval bar so the numbers match its PyTorch golden.

use replay::{FrameState, PlayerFrame};

pub use crate::encoding::{ACT_VOCAB, CH_VOCAB, NNUM, PB, ST_VOCAB};
use crate::encoding::encode_frame;

pub const MAGIC: &[u8; 8] = b"GMEVAL01";
pub const VERSION: u32 = 1;
pub const MAX_NEXTRA: usize = 6;
pub const MAX_NIN: usize = NNUM + MAX_NEXTRA; // 41
pub const ACT_DIM: usize = 16;
pub const CH_DIM: usize = 8;
pub const ST_DIM: usize = 4;
pub const H1: usize = 512;
pub const H2: usize = 256;
pub const H3: usize = 128;
pub const MAX_IN_DIM: usize = MAX_NIN + 2 * ACT_DIM + 2 * CH_DIM + 3 + ST_DIM; // 96

/// Raw Slippi-equivalent per-player state snapshot for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerRaw {
    pub char_id: i32,
    pub action: i32,
    pub x: f32,
    pub y: f32,
    pub facing: f32,
    pub percent: f32,
    pub shield: f32,
    pub hitstun: f32,
    pub hitlag: f32,
    pub stocks: i32,
    pub airborne: i32,
    pub jumps: i32,
    pub svx: f32,
    pub svy: f32,
    pub atkx: f32,
    pub atky: f32,
    pub grx: f32,
    pub sframe: f32,
    pub combo: i32,
}

/// Raw 1v1 match state snapshot for one frame (P1 = lower port, P2 = higher port).
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameRaw {
    pub frame: i32,
    pub stage: i32,
    pub p1: PlayerRaw,
    pub p2: PlayerRaw,
}

impl PlayerRaw {
    /// The replay crate's view of this player. Values outside a field's range saturate, which
    /// the encoding's clips map to the same features as the old per-field code did.
    fn state(&self) -> PlayerFrame {
        let u8_of = |v: i32| v.clamp(0, u8::MAX as i32) as u8;
        PlayerFrame {
            port: 0,
            char_id: u8_of(self.char_id),
            action: self.action.clamp(0, u16::MAX as i32) as u16,
            x: self.x,
            y: self.y,
            facing: self.facing,
            percent: self.percent,
            shield: self.shield,
            hitstun: self.hitstun,
            hitlag: self.hitlag,
            stocks: u8_of(self.stocks),
            airborne: self.airborne > 0,
            jumps: u8_of(self.jumps),
            self_vx: self.svx,
            self_vy: self.svy,
            attack_vx: self.atkx,
            attack_vy: self.atky,
            ground_vx: self.grx,
            state_frame: self.sframe,
            combo: u8_of(self.combo),
        }
    }
}

impl FrameRaw {
    fn state(&self) -> FrameState {
        FrameState {
            frame: self.frame,
            stage: self.stage.clamp(0, u16::MAX as i32) as u16,
            p: [self.p1.state(), self.p2.state()],
        }
    }
}

/// Encode raw 1v1 state into `(num, cat)`: the feature layout the weights were trained on.
/// Per player [`PB`] scaled and clamped numbers (position, facing, percent, shield, hitstun,
/// hitlag, stocks, airborne, jumps, self and attack velocities, ground speed, state frame,
/// combo count), then the frame number and any extra neutral features; `cat` holds both
/// players' actions, both characters and the stage bucket. It goes through the engine's one
/// encoder ([`encode_frame`] with P1 first).
pub fn encode_features(
    f: &FrameRaw,
    nextra: usize,
    neutral_extra: &[f32; MAX_NEXTRA],
    num: &mut [f32; MAX_NIN],
    cat: &mut [usize; 5],
) {
    let e = encode_frame(&f.state(), 0);
    num[..NNUM].copy_from_slice(&e.num);
    let n = nextra.min(MAX_NEXTRA);
    num[NNUM..NNUM + n].copy_from_slice(&neutral_extra[..n]);
    for (c, &v) in cat.iter_mut().zip(&e.cat) {
        *c = usize::from(v);
    }
}

/// Swap P1 and P2 in `(num, cat)`, the mirror the weights were trained with: each player's
/// block of numbers, each pair of extra features, and their action and character ids trade
/// places; the frame number and the stage stay.
pub fn mirror_features(
    num: &[f32; MAX_NIN],
    cat: &[usize; 5],
    nextra: usize,
    m_num: &mut [f32; MAX_NIN],
    m_cat: &mut [usize; 5],
) {
    m_num[..PB].copy_from_slice(&num[PB..2 * PB]);
    m_num[PB..2 * PB].copy_from_slice(&num[..PB]);
    m_num[2 * PB] = num[2 * PB];
    let mut j = 0;
    while j + 1 < nextra {
        m_num[NNUM + j] = num[NNUM + j + 1];
        m_num[NNUM + j + 1] = num[NNUM + j];
        j += 2;
    }
    if j < nextra {
        m_num[NNUM + j] = num[NNUM + j];
    }
    m_cat[0] = cat[1];
    m_cat[1] = cat[0];
    m_cat[2] = cat[3];
    m_cat[3] = cat[2];
    m_cat[4] = cat[4];
}

/// Plain-Rust MLP model loaded from a `GMEVAL01` binary.
pub struct EvalModel {
    pub nextra: usize,
    pub in_dim: usize,
    pub neutral_extra: [f32; MAX_NEXTRA],
    act: Vec<f32>, // [ACT_VOCAB * ACT_DIM]
    ch: Vec<f32>,  // [CH_VOCAB * CH_DIM]
    st: Vec<f32>,  // [ST_VOCAB * ST_DIM]
    w0: Vec<f32>,  // [H1 * in_dim]
    b0: Vec<f32>,  // [H1]
    w1: Vec<f32>,  // [H2 * H1]
    b1: Vec<f32>,  // [H2]
    w2: Vec<f32>,  // [H3 * H2]
    b2: Vec<f32>,  // [H3]
    w3: Vec<f32>,  // [H3]
    b3: f32,
}

impl EvalModel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let read_u32 = |pos: &mut usize| -> Result<u32, String> {
            let s = bytes.get(*pos..*pos + 4).ok_or("unexpected EOF in header")?;
            *pos += 4;
            Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        };
        let read_f32s = |pos: &mut usize, n: usize| -> Result<Vec<f32>, String> {
            let nb = n.checked_mul(4).ok_or("size overflow")?;
            let s = bytes.get(*pos..*pos + nb).ok_or("unexpected EOF in tensor payload")?;
            *pos += nb;
            let mut out = Vec::with_capacity(n);
            for &c in s.as_chunks::<4>().0 {
                out.push(f32::from_le_bytes(c));
            }
            Ok(out)
        };

        if bytes.get(0..8) != Some(MAGIC.as_slice()) {
            return Err("bad magic (expected GMEVAL01)".into());
        }
        let mut pos = 8usize;
        let version = read_u32(&mut pos)?;
        let pb = read_u32(&mut pos)? as usize;
        let nnum = read_u32(&mut pos)? as usize;
        let nextra = read_u32(&mut pos)? as usize;
        let act_vocab = read_u32(&mut pos)? as usize;
        let act_dim = read_u32(&mut pos)? as usize;
        let ch_vocab = read_u32(&mut pos)? as usize;
        let ch_dim = read_u32(&mut pos)? as usize;
        let st_vocab = read_u32(&mut pos)? as usize;
        let st_dim = read_u32(&mut pos)? as usize;
        let h1 = read_u32(&mut pos)? as usize;
        let h2 = read_u32(&mut pos)? as usize;
        let h3 = read_u32(&mut pos)? as usize;
        let in_dim = read_u32(&mut pos)? as usize;

        if version != VERSION {
            return Err(format!("unsupported version {version}"));
        }
        if pb != PB || nnum != NNUM || nextra > MAX_NEXTRA {
            return Err(format!("unsupported feature shape pb={pb} nnum={nnum} nextra={nextra}"));
        }
        let expected_in = nnum + nextra + 2 * ACT_DIM + 2 * CH_DIM + 3 + ST_DIM;
        if act_vocab != ACT_VOCAB
            || act_dim != ACT_DIM
            || ch_vocab != CH_VOCAB
            || ch_dim != CH_DIM
            || st_vocab != ST_VOCAB
            || st_dim != ST_DIM
            || h1 != H1
            || h2 != H2
            || h3 != H3
            || in_dim != expected_in
        {
            return Err(format!("unexpected MLP dimensions in_dim={in_dim} (expected {expected_in})"));
        }

        let mut neutral_extra = [0.0f32; MAX_NEXTRA];
        if nextra > 0 {
            let v = read_f32s(&mut pos, nextra)?;
            neutral_extra[..nextra].copy_from_slice(&v);
        }

        let meta_len = read_u32(&mut pos)? as usize;
        if pos.checked_add(meta_len).is_none_or(|e| e > bytes.len()) {
            return Err("unexpected EOF in metadata JSON".into());
        }
        pos += meta_len;

        let act = read_f32s(&mut pos, ACT_VOCAB * ACT_DIM)?;
        let ch = read_f32s(&mut pos, CH_VOCAB * CH_DIM)?;
        let st = read_f32s(&mut pos, ST_VOCAB * ST_DIM)?;
        let w0 = read_f32s(&mut pos, H1 * in_dim)?;
        let b0 = read_f32s(&mut pos, H1)?;
        let w1 = read_f32s(&mut pos, H2 * H1)?;
        let b1 = read_f32s(&mut pos, H2)?;
        let w2 = read_f32s(&mut pos, H3 * H2)?;
        let b2 = read_f32s(&mut pos, H3)?;
        let w3 = read_f32s(&mut pos, H3)?;
        let b3_v = read_f32s(&mut pos, 1)?;
        if pos != bytes.len() {
            return Err(format!("trailing bytes in model file: {} unused", bytes.len() - pos));
        }

        Ok(Self { nextra, in_dim, neutral_extra, act, ch, st, w0, b0, w1, b1, w2, b2, w3, b3: b3_v[0] })
    }

    #[inline]
    fn forward_logit(&self, num: &[f32; MAX_NIN], cat: &[usize; 5]) -> f32 {
        let nin = NNUM + self.nextra;
        let mut x = [0.0f32; MAX_IN_DIM];
        let mut p = 0;
        x[p..p + nin].copy_from_slice(&num[..nin]);
        p += nin;
        let a1 = cat[0] * ACT_DIM;
        x[p..p + ACT_DIM].copy_from_slice(&self.act[a1..a1 + ACT_DIM]);
        p += ACT_DIM;
        let a2 = cat[1] * ACT_DIM;
        x[p..p + ACT_DIM].copy_from_slice(&self.act[a2..a2 + ACT_DIM]);
        p += ACT_DIM;
        let c1 = cat[2] * CH_DIM;
        x[p..p + CH_DIM].copy_from_slice(&self.ch[c1..c1 + CH_DIM]);
        p += CH_DIM;
        let c2 = cat[3] * CH_DIM;
        x[p..p + CH_DIM].copy_from_slice(&self.ch[c2..c2 + CH_DIM]);
        p += CH_DIM;
        // diffs(num): stock diff, percent diff / 100, time
        x[p] = (num[7] - num[PB + 7]) * 4.0;
        x[p + 1] = num[3] - num[PB + 3];
        x[p + 2] = num[2 * PB];
        p += 3;
        let s0 = cat[4] * ST_DIM;
        x[p..p + ST_DIM].copy_from_slice(&self.st[s0..s0 + ST_DIM]);

        let xs = &x[..self.in_dim];

        let mut h1 = [0.0f32; H1];
        for (i, out) in h1.iter_mut().enumerate() {
            let row = &self.w0[i * self.in_dim..(i + 1) * self.in_dim];
            let mut acc = self.b0[i];
            for (&w, &v) in row.iter().zip(xs.iter()) {
                acc += w * v;
            }
            *out = if acc > 0.0 { acc } else { 0.0 };
        }

        let mut h2 = [0.0f32; H2];
        for (i, out) in h2.iter_mut().enumerate() {
            let row = &self.w1[i * H1..(i + 1) * H1];
            let mut acc = self.b1[i];
            for (&w, &v) in row.iter().zip(h1.iter()) {
                acc += w * v;
            }
            *out = if acc > 0.0 { acc } else { 0.0 };
        }

        let mut h3 = [0.0f32; H3];
        for (i, out) in h3.iter_mut().enumerate() {
            let row = &self.w2[i * H2..(i + 1) * H2];
            let mut acc = self.b2[i];
            for (&w, &v) in row.iter().zip(h2.iter()) {
                acc += w * v;
            }
            *out = if acc > 0.0 { acc } else { 0.0 };
        }

        let mut logit = self.b3;
        for (&w, &v) in self.w3.iter().zip(h3.iter()) {
            logit += w * v;
        }
        logit
    }

    #[inline]
    fn sigmoid(z: f32) -> f32 {
        1.0 / (1.0 + (-z).exp())
    }

    /// Raw (un-symmetrised) P1 win probability.
    #[inline]
    pub fn predict_raw(&self, num: &[f32; MAX_NIN], cat: &[usize; 5]) -> f32 {
        Self::sigmoid(self.forward_logit(num, cat))
    }

    /// Encode one raw frame with explicit extra features and return `(p_raw, p_sym)`.
    #[inline]
    pub fn eval_frame_with_extra(&self, f: &FrameRaw, extra: &[f32; MAX_NEXTRA]) -> (f32, f32) {
        let mut num = [0.0f32; MAX_NIN];
        let mut cat = [0usize; 5];
        encode_features(f, self.nextra, extra, &mut num, &mut cat);
        let p_raw = self.predict_raw(&num, &cat);
        let mut m_num = [0.0f32; MAX_NIN];
        let mut m_cat = [0usize; 5];
        mirror_features(&num, &cat, self.nextra, &mut m_num, &mut m_cat);
        let p_sym = 0.5 * (p_raw + (1.0 - self.predict_raw(&m_num, &m_cat)));
        (p_raw, p_sym)
    }

    /// Encode one raw frame using the model's neutral extra features and return `(p_raw, p_sym)`.
    #[inline]
    pub fn eval_frame(&self, f: &FrameRaw) -> (f32, f32) {
        self.eval_frame_with_extra(f, &self.neutral_extra)
    }
}

#[cfg(any(test, feature = "testkit"))]
pub(crate) mod testutil {
    use super::*;

    /// Deterministic tiny weights, so every layer activates without saturating.
    pub(crate) fn synthetic_model_bytes(nextra: usize) -> Vec<u8> {
        let in_dim = NNUM + nextra + 2 * ACT_DIM + 2 * CH_DIM + 3 + ST_DIM;
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        for v in [
            VERSION,
            PB as u32,
            NNUM as u32,
            nextra as u32,
            ACT_VOCAB as u32,
            ACT_DIM as u32,
            CH_VOCAB as u32,
            CH_DIM as u32,
            ST_VOCAB as u32,
            ST_DIM as u32,
            H1 as u32,
            H2 as u32,
            H3 as u32,
            in_dim as u32,
        ] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let neutral = [0.0f32, 0.0, 1.0, 1.0, 0.0, 0.0];
        for &v in &neutral[..nextra] {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        let meta = b"{}";
        buf.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        buf.extend_from_slice(meta);

        // Deterministic tiny weights so every layer activates cleanly without saturation
        let push_f = |b: &mut Vec<u8>, n: usize, f: &dyn Fn(usize) -> f32| {
            for i in 0..n {
                b.extend_from_slice(&f(i).to_le_bytes());
            }
        };
        push_f(&mut buf, ACT_VOCAB * ACT_DIM, &|i| ((i % 13) as f32 - 6.0) * 0.01);
        push_f(&mut buf, CH_VOCAB * CH_DIM, &|i| ((i % 7) as f32 - 3.0) * 0.02);
        push_f(&mut buf, ST_VOCAB * ST_DIM, &|i| ((i % 5) as f32 - 2.0) * 0.02);
        push_f(&mut buf, H1 * in_dim, &|i| ((i % 17) as f32 - 8.0) * 0.005);
        push_f(&mut buf, H1, &|i| (i % 3) as f32 * 0.01);
        push_f(&mut buf, H2 * H1, &|i| ((i % 11) as f32 - 5.0) * 0.004);
        push_f(&mut buf, H2, &|_| 0.01);
        push_f(&mut buf, H3 * H2, &|i| ((i % 9) as f32 - 4.0) * 0.004);
        push_f(&mut buf, H3, &|_| 0.01);
        push_f(&mut buf, H3, &|i| if i % 2 == 0 { 0.05 } else { -0.04 });
        push_f(&mut buf, 1, &|_| 0.02);
        buf
    }
}
