//! Fabricates small, spec-shaped `.slp` files for tests.
//!
//! Output follows the real layout (UBJSON framing, an Event Payloads size
//! table, a 3.18-sized Game Start, Post-Frame Updates, Game End, a `metadata`
//! object with `startAt`), so built files and real ones share one code path.
//! Builder misuse (port outside 1..=4) panics: this is test-only code.

use crate::events::{
    EVENT_PAYLOADS, GAME_END, GAME_START, GECKO_LIST, MESSAGE_SPLITTER, POST_FRAME, PRE_FRAME,
};
use crate::{PlayerFrame, PlayerKind};

/// v3.18 payload sizes (excluding the command byte), from the spec's tables.
const GAME_START_SIZE: usize = 0x2F8;
const POST_FRAME_SIZE: usize = 0x54;
const PRE_FRAME_SIZE: usize = 0x3F;
const GAME_END_SIZE: usize = 0x6;
const SPLITTER_SIZE: usize = 0x204;
const SPLITTER_BLOCK: usize = 512;

/// A plausible-looking gecko list: one 04-type write, then the end marker.
const GECKO_CODES: &[u8] = &[
    0x04, 0x1A, 0x45, 0x0C, 0x00, 0x00, 0x00, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00,
];

#[derive(Debug, Clone)]
struct Frame {
    frame: i32,
    port: u8,
    follower: bool,
    /// A zeroed Pre-Frame Update (no other fields) instead of a Post-Frame Update.
    pre: bool,
    stocks: u8,
    percent: f32,
    state: Option<PlayerFrame>,
}

#[derive(Debug, Clone)]
pub struct SlpBuilder {
    stage: u16,
    timer_secs: u32,
    stocks: u8,
    teams: bool,
    gecko: Vec<u8>,
    players: Vec<(u8, u8, PlayerKind)>,
    extra: Vec<(u8, Vec<u8>)>,
    frames: Vec<Frame>,
    end: Option<(u8, Option<u8>)>,
    start_at: String,
    codes: Vec<(u8, String)>,
    own_export: bool,
    version: [u8; 4],
    online: Vec<(u8, String, String, String)>,
    seed: u32,
    match_id: Option<(String, u32)>,
    costumes: Vec<(u8, u8)>,
}

impl Default for SlpBuilder {
    fn default() -> Self {
        Self::new()
    }
}

fn index(port: u8) -> usize {
    assert!((1..=4).contains(&port), "port {port} is not 1..=4");
    usize::from(port - 1)
}

impl SlpBuilder {
    /// Final Destination, 8 minutes, 4 stocks, singles, no gecko codes, no players.
    pub fn new() -> Self {
        Self {
            stage: 32,
            timer_secs: 480,
            stocks: 4,
            teams: false,
            gecko: Vec::new(),
            players: Vec::new(),
            extra: Vec::new(),
            frames: Vec::new(),
            end: None,
            start_at: "2026-11-15T20:00:00Z".to_string(),
            codes: Vec::new(),
            own_export: false,
            version: [3, 18, 0, 0],
            online: Vec::new(),
            seed: 0,
            match_id: None,
            costumes: Vec::new(),
        }
    }
    pub fn stage(mut self, stage: u16) -> Self {
        self.stage = stage;
        self
    }
    pub fn timer_secs(mut self, secs: u32) -> Self {
        self.timer_secs = secs;
        self
    }
    /// Starting stocks for every player.
    pub fn stocks(mut self, stocks: u8) -> Self {
        self.stocks = stocks;
        self
    }
    pub fn teams(mut self, teams: bool) -> Self {
        self.teams = teams;
        self
    }
    /// Emit a small non-empty Gecko List (`true`) or none (`false`).
    pub fn gecko(self, gecko: bool) -> Self {
        self.gecko_bytes(if gecko { GECKO_CODES } else { &[] })
    }
    /// Emit exactly these Gecko List bytes, as Message Splitter chunks of up to
    /// 512 bytes each like real files (so a longer list spans several events).
    /// Empty means no list.
    pub fn gecko_bytes(mut self, list: &[u8]) -> Self {
        self.gecko = list.to_vec();
        self
    }
    /// Occupy a 1-based port. Unset ports are Empty.
    pub fn player(mut self, port: u8, character: u8, kind: PlayerKind) -> Self {
        index(port);
        self.players.push((port, character, kind));
        self
    }
    /// A leader Post-Frame Update. Events are written in call order.
    pub fn frame(mut self, frame: i32, port: u8, stocks: u8, percent: f32) -> Self {
        index(port);
        self.frames.push(Frame {
            frame,
            port,
            follower: false,
            pre: false,
            stocks,
            percent,
            state: None,
        });
        self
    }
    /// A leader Post-Frame Update with every field of `state` written (`state.port` is
    /// ignored in favour of `port`; `hitstun > 0` also sets the in-hitstun flag).
    pub fn frame_state(mut self, frame: i32, port: u8, state: PlayerFrame) -> Self {
        index(port);
        self.frames.push(Frame {
            frame,
            port,
            follower: false,
            pre: false,
            stocks: state.stocks,
            percent: state.percent,
            state: Some(state),
        });
        self
    }
    /// A follower (Nana) Post-Frame Update.
    pub fn follower_frame(mut self, frame: i32, port: u8, stocks: u8, percent: f32) -> Self {
        index(port);
        self.frames.push(Frame {
            frame,
            port,
            follower: true,
            pre: false,
            stocks,
            percent,
            state: None,
        });
        self
    }
    /// A zeroed Pre-Frame Update for `port` (frame number and port only), which readers such
    /// as slippi-js need before they treat a frame as complete. Written in call order, so call
    /// it just before that frame's post-frame update.
    pub fn pre_frame(mut self, frame: i32, port: u8) -> Self {
        index(port);
        self.frames.push(Frame {
            frame,
            port,
            follower: false,
            pre: true,
            stocks: 0,
            percent: 0.0,
            state: None,
        });
        self
    }
    /// Game End with the given method and 1-based LRAS initiator port.
    pub fn end(mut self, method: u8, lras: Option<u8>) -> Self {
        if let Some(p) = lras {
            index(p);
        }
        self.end = Some((method, lras));
        self
    }
    /// Write `code` as `port`'s connect code in the metadata (`players.<i>.names.code`).
    pub fn code(mut self, port: u8, code: &str) -> Self {
        index(port);
        self.codes.push((port, code.to_string()));
        self
    }
    /// Write `port`'s Game Start display name, connect code (`#` written full-width, as Slippi
    /// does) and Slippi uid.
    pub fn online(mut self, port: u8, name: &str, code: &str, uid: &str) -> Self {
        index(port);
        self.online
            .push((port, name.to_string(), code.to_string(), uid.to_string()));
        self
    }
    /// `port`'s costume index (default 0).
    pub fn costume(mut self, port: u8, costume: u8) -> Self {
        index(port);
        self.costumes.push((port, costume));
        self
    }
    /// Game Start's random seed.
    pub fn seed(mut self, seed: u32) -> Self {
        self.seed = seed;
        self
    }
    /// Game Start's match id and game number.
    pub fn match_id(mut self, id: &str, game_number: u32) -> Self {
        self.match_id = Some((id.to_string(), game_number));
        self
    }
    /// Write the metadata marker our own engine's exports carry (`gameplayCodes`).
    pub fn own_export(mut self, own: bool) -> Self {
        self.own_export = own;
        self
    }
    /// The Slippi version written in Game Start (default 3.18.0.0).
    pub fn version(mut self, version: [u8; 4]) -> Self {
        self.version = version;
        self
    }
    pub fn start_at(mut self, start_at: &str) -> Self {
        self.start_at = start_at.to_string();
        self
    }
    /// An arbitrary event, written after Game Start (and the gecko list) and
    /// declared in the size table with `payload.len()`.
    pub fn event(mut self, code: u8, payload: Vec<u8>) -> Self {
        self.extra.push((code, payload));
        self
    }

    pub fn build(&self) -> Vec<u8> {
        let mut sizes: Vec<(u8, usize)> = vec![
            (GAME_START, GAME_START_SIZE),
            (POST_FRAME, POST_FRAME_SIZE),
            (GAME_END, GAME_END_SIZE),
            (MESSAGE_SPLITTER, SPLITTER_SIZE),
            (GECKO_LIST, GECKO_CODES.len()),
        ];
        if self.frames.iter().any(|f| f.pre) {
            sizes.push((PRE_FRAME, PRE_FRAME_SIZE));
        }
        for (code, payload) in &self.extra {
            match sizes.iter().find(|(c, _)| c == code) {
                Some(&(_, size)) => {
                    assert_eq!(
                        size,
                        payload.len(),
                        "event {code:#x} declared with another size"
                    )
                }
                None => sizes.push((*code, payload.len())),
            }
        }

        let mut s = vec![
            EVENT_PAYLOADS,
            u8::try_from(sizes.len() * 3 + 1).expect("size table"),
        ];
        for (code, size) in &sizes {
            s.push(*code);
            s.extend_from_slice(&u16::try_from(*size).expect("event size").to_be_bytes());
        }

        s.extend(self.game_start());
        for (i, chunk) in self.gecko.chunks(SPLITTER_BLOCK).enumerate() {
            let mut ev = vec![0u8; 1 + SPLITTER_SIZE];
            ev[0] = MESSAGE_SPLITTER;
            ev[1..1 + chunk.len()].copy_from_slice(chunk);
            ev[0x201..0x203].copy_from_slice(&(chunk.len() as u16).to_be_bytes());
            ev[0x203] = GECKO_LIST;
            ev[0x204] = u8::from((i + 1) * SPLITTER_BLOCK >= self.gecko.len());
            s.extend(ev);
        }
        for (code, payload) in &self.extra {
            s.push(*code);
            s.extend_from_slice(payload);
        }
        for f in &self.frames {
            if f.pre {
                let mut ev = vec![0u8; 1 + PRE_FRAME_SIZE];
                ev[0] = PRE_FRAME;
                ev[0x1..0x5].copy_from_slice(&f.frame.to_be_bytes());
                ev[0x5] = index(f.port) as u8;
                s.extend(ev);
                continue;
            }
            let mut ev = vec![0u8; 1 + POST_FRAME_SIZE];
            ev[0] = POST_FRAME;
            ev[0x1..0x5].copy_from_slice(&f.frame.to_be_bytes());
            ev[0x5] = index(f.port) as u8;
            ev[0x6] = u8::from(f.follower);
            ev[0x16..0x1A].copy_from_slice(&f.percent.to_be_bytes());
            ev[0x21] = f.stocks;
            if let Some(st) = &f.state {
                let put = |ev: &mut Vec<u8>, off: usize, v: f32| {
                    ev[off..off + 4].copy_from_slice(&v.to_be_bytes())
                };
                ev[0x7] = st.char_id;
                ev[0x8..0xA].copy_from_slice(&st.action.to_be_bytes());
                put(&mut ev, 0xA, st.x);
                put(&mut ev, 0xE, st.y);
                put(&mut ev, 0x12, st.facing);
                put(&mut ev, 0x1A, st.shield);
                ev[0x1F] = st.combo;
                put(&mut ev, 0x22, st.state_frame);
                if st.hitstun > 0.0 {
                    ev[0x29] |= 0x02;
                    put(&mut ev, 0x2B, st.hitstun);
                }
                ev[0x2F] = u8::from(st.airborne);
                ev[0x32] = st.jumps;
                put(&mut ev, 0x35, st.self_vx);
                put(&mut ev, 0x39, st.self_vy);
                put(&mut ev, 0x3D, st.attack_vx);
                put(&mut ev, 0x41, st.attack_vy);
                put(&mut ev, 0x45, st.ground_vx);
                put(&mut ev, 0x49, st.hitlag);
            }
            s.extend(ev);
        }
        if let Some((method, lras)) = self.end {
            let mut ev = vec![0u8; 1 + GAME_END_SIZE];
            ev[0] = GAME_END;
            ev[0x1] = method;
            ev[0x2] = lras.map_or(0xFF, |p| index(p) as u8); // int8 -1 = not applicable
            for i in 0..4 {
                let occupied = self
                    .players
                    .iter()
                    .any(|&(p, _, k)| index(p) == i && k != PlayerKind::Empty);
                ev[0x3 + i] = if occupied { 0 } else { 0xFF };
            }
            s.extend(ev);
        }

        let mut file = b"{U\x03raw[$U#l".to_vec();
        file.extend_from_slice(&u32::try_from(s.len()).expect("raw length").to_be_bytes());
        file.extend(s);
        file.extend_from_slice(b"U\x08metadata{");
        ubjson_key(&mut file, "startAt");
        ubjson_string(&mut file, &self.start_at);
        ubjson_key(&mut file, "lastFrame");
        file.push(b'l');
        let last = self.frames.iter().map(|f| f.frame).max().unwrap_or(-123);
        file.extend_from_slice(&last.to_be_bytes());
        ubjson_key(&mut file, "playedOn");
        ubjson_string(&mut file, "dolphin");
        if self.own_export {
            ubjson_key(&mut file, "gameplayCodes");
            ubjson_string(&mut file, "0");
        }
        if !self.codes.is_empty() {
            ubjson_key(&mut file, "players");
            file.push(b'{');
            for (port, code) in &self.codes {
                ubjson_key(&mut file, &(port - 1).to_string());
                file.push(b'{');
                ubjson_key(&mut file, "names");
                file.push(b'{');
                ubjson_key(&mut file, "code");
                ubjson_string(&mut file, code);
                file.extend_from_slice(b"}}");
            }
            file.push(b'}');
        }
        file.extend_from_slice(b"}}");
        file
    }

    fn game_start(&self) -> Vec<u8> {
        const INFO: usize = 0x5;
        let mut ev = vec![0u8; 1 + GAME_START_SIZE];
        ev[0] = GAME_START;
        ev[0x1..0x5].copy_from_slice(&self.version);
        ev[INFO + 0x8] = u8::from(self.teams);
        ev[INFO + 0xE..INFO + 0x10].copy_from_slice(&self.stage.to_be_bytes());
        ev[INFO + 0x10..INFO + 0x14].copy_from_slice(&self.timer_secs.to_be_bytes());
        for i in 0..4 {
            let base = INFO + 0x24 * i;
            ev[base + 0x61] = 3; // Empty unless set below
        }
        for &(port, character, kind) in &self.players {
            let base = INFO + 0x24 * index(port);
            ev[base + 0x60] = character;
            ev[base + 0x61] = match kind {
                PlayerKind::Human => 0,
                PlayerKind::Cpu => 1,
                PlayerKind::Demo => 2,
                PlayerKind::Empty => 3,
            };
            ev[base + 0x62] = self.stocks;
            ev[base + 0x63] = self
                .costumes
                .iter()
                .find(|(p, _)| *p == port)
                .map_or(0, |(_, c)| *c);
        }
        ev[0x1A4] = 0x2; // major scene: VS mode
        ev[0x13D..0x141].copy_from_slice(&self.seed.to_be_bytes());
        let sjis = |text: &str| -> Vec<u8> {
            let mut out = Vec::new();
            for c in text.chars() {
                if c == '#' {
                    out.extend_from_slice(&[0x81, 0x94]);
                } else {
                    out.push(u8::try_from(c).expect("ASCII"));
                }
            }
            out
        };
        for (port, name, code, uid) in &self.online {
            let i = index(*port);
            for (off, len, text) in [(0x1A5, 0x1F, name), (0x221, 0xA, code), (0x249, 0x1D, uid)] {
                let bytes = sjis(text);
                assert!(bytes.len() < len, "{text:?} too long");
                ev[off + len * i..off + len * i + bytes.len()].copy_from_slice(&bytes);
            }
        }
        if let Some((id, n)) = &self.match_id {
            assert!(id.len() < 0x33);
            ev[0x2BE..0x2BE + id.len()].copy_from_slice(id.as_bytes());
            ev[0x2F1..0x2F5].copy_from_slice(&n.to_be_bytes());
        }
        ev
    }
}

fn ubjson_key(out: &mut Vec<u8>, key: &str) {
    out.push(b'U');
    out.push(u8::try_from(key.len()).expect("short key"));
    out.extend_from_slice(key.as_bytes());
}

fn ubjson_string(out: &mut Vec<u8>, value: &str) {
    out.push(b'S');
    match u8::try_from(value.len()) {
        Ok(n) => out.extend_from_slice(&[b'U', n]),
        Err(_) => {
            out.push(b'l');
            out.extend_from_slice(
                &u32::try_from(value.len())
                    .expect("string length")
                    .to_be_bytes(),
            );
        }
    }
    out.extend_from_slice(value.as_bytes());
}

/// A legal 4-stock singles game on Final Destination between humans on ports
/// 1 (Fox) and 2 (Marth); `winner_port` takes the last stock of the other.
pub fn simple_game(winner_port: u8, start_at: &str) -> Vec<u8> {
    assert!(
        winner_port == 1 || winner_port == 2,
        "winner_port must be 1 or 2"
    );
    let loser = 3 - winner_port;
    SlpBuilder::new()
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(5400, winner_port, 2, 63.0)
        .frame(5400, loser, 0, 0.0)
        .end(2, None)
        .start_at(start_at)
        .build()
}

/// `file` (a [`SlpBuilder`] replay) as its writer leaves it while the game is still being
/// recorded: the `raw` length still 0, no metadata, no Game End, and the stream's last `cut`
/// bytes not yet written (so it can stop inside an event).
pub fn unfinished(file: &[u8], cut: usize) -> Vec<u8> {
    let header = crate::raw::RAW_HEADER.len();
    let raw_len = u32::from_be_bytes(file[header..header + 4].try_into().expect("raw length"));
    let start = header + 4;
    let mut stream = file[start..start + raw_len as usize].to_vec();
    let end = 1 + GAME_END_SIZE;
    if stream.len() >= end && stream[stream.len() - end] == GAME_END {
        stream.truncate(stream.len() - end);
    }
    stream.truncate(stream.len() - cut);
    let mut out = file[..header].to_vec();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&stream);
    out
}

/// `first` and `second` ([`SlpBuilder`] replays) as one file, the way a recorder that never
/// closed the first game writes it: `first`'s stream, then `second`'s from its Game Start on,
/// then `first`'s metadata. Both must declare the same event sizes.
pub fn two_games(first: &[u8], second: &[u8]) -> Vec<u8> {
    let header = crate::raw::RAW_HEADER.len();
    let raw = |f: &[u8]| {
        let len = u32::from_be_bytes(f[header..header + 4].try_into().expect("raw length"));
        (header + 4, header + 4 + len as usize)
    };
    let (a0, a1) = raw(first);
    let (b0, b1) = raw(second);
    let a = &first[a0..a1];
    let b = &second[b0..b1];
    let payloads = 1 + usize::from(b[1]);
    assert_eq!(a[..payloads], b[..payloads], "the two games declare other event sizes");
    let mut stream = a.to_vec();
    stream.extend_from_slice(&b[payloads..]);
    let mut out = first[..header].to_vec();
    out.extend_from_slice(&u32::try_from(stream.len()).expect("raw length").to_be_bytes());
    out.extend_from_slice(&stream);
    out.extend_from_slice(&first[a1..]);
    out
}

/// One scripted punish of [`punish_game`]: port `attacker` hits the other port `hits` times
/// (every 12 frames from `start`, `damage` percent each); a `kill` takes a stock 25 frames after
/// the last hit; `offstage` puts the victim far off the stage for it.
#[derive(Debug, Clone, Copy)]
pub struct ScriptedPunish {
    pub attacker: u8,
    pub start: i32,
    pub hits: u32,
    pub damage: f32,
    pub kill: bool,
    pub offstage: bool,
}

impl ScriptedPunish {
    /// The frame of the last hit.
    pub fn last_hit(&self) -> i32 {
        self.start + 12 * (self.hits.max(1) as i32 - 1)
    }
}

/// A 1v1 game between ports 1 and 2 (Final Destination) on frames `-123 ..= last_frame` in which
/// exactly the `script`'s punishes happen, in start order, at least 100 frames apart. Both stay in
/// control otherwise; a victim's percent and stocks carry over from one punish to the next.
pub fn punish_game(script: &[ScriptedPunish], last_frame: i32) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .stage(32)
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human);
    let (mut percent, mut stocks) = ([0.0f32; 2], [4u8; 2]);
    for f in -123..=last_frame {
        let mut action = [0x0Eu16; 2];
        let mut x = [0.0f32; 2];
        for p in script {
            let v = usize::from(3 - p.attacker - 1);
            let last = p.last_hit();
            if f >= p.start && f <= last + 15 {
                action[v] = 0x4B;
            }
            if p.offstage && f >= p.start && f <= last + 25 {
                x[v] = 120.0;
            }
            if f >= p.start && f <= last && (f - p.start) % 12 == 0 {
                percent[v] += p.damage;
            }
            if p.kill && f == last + 25 {
                stocks[v] -= 1;
                percent[v] = 0.0;
            }
        }
        for port in 1..=2u8 {
            let i = usize::from(port - 1);
            b = b.frame_state(
                f,
                port,
                PlayerFrame {
                    port,
                    action: action[i],
                    percent: percent[i],
                    stocks: stocks[i],
                    x: x[i],
                    ..PlayerFrame::default()
                },
            );
        }
    }
    b.end(2, None).build()
}
