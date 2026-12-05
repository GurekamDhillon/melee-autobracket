//! A game's frames as bytes, for the page's worker: what [`crate::analyse::analyse_frames`]
//! needs and nothing else (no names, codes or metadata).
//!
//! Layout, little-endian: `b"SMFR"`, `u32` frame count, `u16` stage, then per frame an `i32`
//! frame number and both players' [`PlayerFrame`] fields in declaration order (`u8` port,
//! `u8` char_id, `u16` action, seven `f32` x..hitlag, `u8` stocks, `u8` airborne (0 or 1),
//! `u8` jumps, six `f32` self_vx..state_frame, `u8` combo: [`PLAYER_BYTES`]).

use replay::{FrameState, PlayerFrame};

pub const MAGIC: &[u8; 4] = b"SMFR";
/// Bytes of one [`PlayerFrame`].
pub const PLAYER_BYTES: usize = 60;
const HEADER: usize = 4 + 4 + 2;
const FRAME_BYTES: usize = 4 + 2 * PLAYER_BYTES;

/// The blob of `frames` (one game, so one stage: the first frame's).
pub fn to_blob(frames: &[FrameState]) -> Vec<u8> {
    let mut b = Vec::with_capacity(HEADER + frames.len() * FRAME_BYTES);
    b.extend_from_slice(MAGIC);
    b.extend_from_slice(&u32::try_from(frames.len()).unwrap_or(u32::MAX).to_le_bytes());
    b.extend_from_slice(&frames.first().map_or(0, |f| f.stage).to_le_bytes());
    for f in frames.iter().take(u32::MAX as usize) {
        b.extend_from_slice(&f.frame.to_le_bytes());
        for p in &f.p {
            put_player(&mut b, p);
        }
    }
    b
}

fn put_player(b: &mut Vec<u8>, p: &PlayerFrame) {
    b.push(p.port);
    b.push(p.char_id);
    b.extend_from_slice(&p.action.to_le_bytes());
    for v in [p.x, p.y, p.facing, p.percent, p.shield, p.hitstun, p.hitlag] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(p.stocks);
    b.push(u8::from(p.airborne));
    b.push(p.jumps);
    for v in [
        p.self_vx,
        p.self_vy,
        p.attack_vx,
        p.attack_vy,
        p.ground_vx,
        p.state_frame,
    ] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(p.combo);
}

/// Reads [`PlayerFrame`] fields off the front of a slice.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (a, rest) = self.0.split_first_chunk::<N>().expect("length checked by from_blob");
        self.0 = rest;
        *a
    }
    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }
    fn f32(&mut self) -> f32 {
        f32::from_le_bytes(self.take())
    }
    fn player(&mut self) -> Option<PlayerFrame> {
        let port = self.u8();
        let char_id = self.u8();
        let action = u16::from_le_bytes(self.take());
        let [x, y, facing, percent, shield, hitstun, hitlag] = [(); 7].map(|_| self.f32());
        let stocks = self.u8();
        let airborne = match self.u8() {
            0 => false,
            1 => true,
            _ => return None,
        };
        let jumps = self.u8();
        let [self_vx, self_vy, attack_vx, attack_vy, ground_vx, state_frame] = [(); 6].map(|_| self.f32());
        let combo = self.u8();
        Some(PlayerFrame {
            port,
            char_id,
            action,
            x,
            y,
            facing,
            percent,
            shield,
            hitstun,
            hitlag,
            stocks,
            airborne,
            jumps,
            self_vx,
            self_vy,
            attack_vx,
            attack_vy,
            ground_vx,
            state_frame,
            combo,
        })
    }
}

/// The frames of a blob; `None` unless it is exactly one well-formed blob.
pub fn from_blob(b: &[u8]) -> Option<Vec<FrameState>> {
    if b.get(..4)? != MAGIC {
        return None;
    }
    let n = u32::from_le_bytes(b.get(4..8)?.try_into().ok()?) as usize;
    let stage = u16::from_le_bytes(b.get(8..10)?.try_into().ok()?);
    let body = &b[HEADER..];
    if Some(body.len()) != n.checked_mul(FRAME_BYTES) {
        return None;
    }
    let mut r = Reader(body);
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let frame = i32::from_le_bytes(r.take());
        let a = r.player()?;
        let c = r.player()?;
        out.push(FrameState {
            frame,
            stage,
            p: [a, c],
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_bytes_matches_layout() {
        let mut b = Vec::new();
        put_player(&mut b, &PlayerFrame::default());
        assert_eq!(b.len(), PLAYER_BYTES);
    }

    #[test]
    fn bad_airborne_byte_is_refused() {
        let f = FrameState {
            frame: 3,
            stage: 31,
            p: [PlayerFrame::default(); 2],
        };
        let mut b = to_blob(&[f]);
        b[HEADER + 4 + 33] = 2; // the first player's airborne byte
        assert!(from_blob(&b).is_none());
        b[HEADER + 4 + 33] = 1;
        assert!(from_blob(&b).unwrap()[0].p[0].airborne);
    }
}
