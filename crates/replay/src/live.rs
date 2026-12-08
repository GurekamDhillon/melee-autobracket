//! A game read as it is played: the live relay's event bytes, fed in as they arrive (whole
//! events per chunk, as the relay sends them), turned into the same [`FrameState`]s
//! [`crate::frames`] reads from a finished file. Display only.

use crate::events::{self, EVENT_PAYLOADS, GAME_END, GAME_START, POST_FRAME};
use crate::{FrameState, PlayerFrame, PlayerStart, FRAMES_MIN_VERSION};

/// What Game Start said about a 1v1: the stage and both players, lower port first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveStart {
    pub stage: u16,
    pub players: [PlayerStart; 2],
}

/// The decoder. A chunk that cannot be walked (an unknown event, a cut event) ends the
/// decoding of that chunk; the next chunk starts on an event boundary again.
#[derive(Debug, Default)]
pub struct LiveFrames {
    sizes: Option<Box<[Option<u16>; 256]>>,
    start: Option<LiveStart>,
    /// Game Start was read but the game is not a 1v1 with per-frame data.
    unsupported: bool,
    pending: Option<(i32, [Option<PlayerFrame>; 2])>,
    last: Option<i32>,
    ended: bool,
}

impl LiveFrames {
    pub fn new() -> Self {
        Self::default()
    }

    /// Game Start, once read, when the game is a 1v1 this decoder follows.
    pub fn start(&self) -> Option<&LiveStart> {
        self.start.as_ref()
    }

    /// Game Start was read and the game is not one this decoder follows.
    pub fn unsupported(&self) -> bool {
        self.unsupported
    }

    /// The Game End event has been read.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Feeds one chunk of whole events and appends the frames it completed to `out`.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<FrameState>) {
        let mut at = 0usize;
        while at < bytes.len() {
            let code = bytes[at];
            if code == EVENT_PAYLOADS {
                let Some(&n) = bytes.get(at + 1) else { return };
                let n = usize::from(n);
                if n == 0 || (n - 1) % 3 != 0 || bytes.len() < at + 1 + n {
                    return;
                }
                let mut sizes = Box::new([None; 256]);
                for p in bytes[at + 2..at + 1 + n].chunks_exact(3) {
                    let s = u16::from_be_bytes([p[1], p[2]]);
                    if s != 0 {
                        sizes[usize::from(p[0])] = Some(s);
                    }
                }
                self.sizes = Some(sizes);
                at += 1 + n;
                continue;
            }
            let Some(size) = self.sizes.as_ref().and_then(|s| s[usize::from(code)]) else { return };
            let end = at + 1 + usize::from(size);
            if end > bytes.len() {
                return;
            }
            let ev = &bytes[at..end];
            match code {
                GAME_START => self.game_start(ev),
                POST_FRAME => self.post_frame(ev, out),
                GAME_END => self.ended = true,
                _ => {}
            }
            at = end;
        }
    }

    fn game_start(&mut self, ev: &[u8]) {
        let Some(gs) = events::game_start(ev) else {
            self.unsupported = true;
            return;
        };
        match <[PlayerStart; 2]>::try_from(gs.players) {
            Ok(players) if gs.version >= FRAMES_MIN_VERSION => {
                self.start = Some(LiveStart { stage: gs.stage, players });
                self.unsupported = false;
            }
            _ => {
                self.start = None;
                self.unsupported = true;
            }
        }
    }

    fn post_frame(&mut self, ev: &[u8], out: &mut Vec<FrameState>) {
        let Some(start) = &self.start else { return };
        let Some((pf, state)) = events::post_frame_state(ev) else { return };
        if pf.is_follower || self.last.is_some_and(|l| pf.frame <= l) {
            return;
        }
        let slot = if state.port == start.players[0].port {
            0
        } else if state.port == start.players[1].port {
            1
        } else {
            return;
        };
        let stage = start.stage;
        let pending = match &mut self.pending {
            Some((f, slots)) if *f == pf.frame => slots,
            _ => &mut self.pending.insert((pf.frame, [None, None])).1,
        };
        pending[slot] = Some(state);
        if let [Some(a), Some(b)] = *pending {
            out.push(FrameState { frame: pf.frame, stage, p: [a, b] });
            self.last = Some(pf.frame);
            self.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::SlpBuilder;
    use crate::PlayerKind as K;

    #[test]
    fn reads_the_same_frames_as_the_file_reader_in_any_chunking() {
        let mut b = SlpBuilder::new().player(1, 2, K::Human).player(3, 20, K::Human);
        for f in -123..200 {
            b = b.frame(f, 1, 4, f.max(0) as f32 * 0.5).frame(f, 3, 4, 0.0);
        }
        let file = b.end(2, None).build();
        let want = crate::frames(&file).unwrap();
        let raw = crate::raw_element(&file).unwrap();
        // Split at event boundaries with the file's own walker.
        let mut cuts = vec![0usize];
        let mut ev = crate::events::Events::new(raw).unwrap();
        let first = 1 + usize::from(raw[1]);
        cuts.push(first);
        let mut at = first;
        while let Some(Ok((_, e))) = ev.next() {
            at += e.len();
            cuts.push(at);
        }
        for step in [1usize, 3, 50] {
            let mut lf = LiveFrames::new();
            let mut got = Vec::new();
            let mut i = 0;
            while i + 1 < cuts.len() {
                let j = (i + step).min(cuts.len() - 1);
                lf.push(&raw[cuts[i]..cuts[j]], &mut got);
                i = j;
            }
            assert_eq!(got, want, "step {step}");
            assert!(lf.ended());
            assert_eq!(lf.start().unwrap().players[1].port, 3);
        }
    }
}
