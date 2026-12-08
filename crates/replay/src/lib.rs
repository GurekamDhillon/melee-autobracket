//! Minimal reader for Slippi `.slp` replay files.
//!
//! Extracts only the facts needed to verify a match result. Input is
//! untrusted: every malformed file yields a [`ReplayError`], never a panic.
//! Ports in all public types are 1-based (the file stores 0-based indices).

mod events;
pub mod live;
mod metadata;
mod raw;
#[cfg(feature = "testkit")]
pub mod testkit;

pub use metadata::{metadata_codes, metadata_has_key, metadata_start_at, normalize_code};
pub use raw::raw_element;

use events::{Events, GAME_END, GAME_START, POST_FRAME, PRE_FRAME};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerKind {
    Human,
    Cpu,
    Demo,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerStart {
    /// 1-based.
    pub port: u8,
    /// External character id.
    pub character: u8,
    pub kind: PlayerKind,
    pub start_stocks: u8,
    /// Costume index (Game Start player block +0x3: 0 is the default colour).
    pub costume: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerFinal {
    /// 1-based.
    pub port: u8,
    pub stocks: u8,
    pub percent: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameEnd {
    /// 1 = TIME!, 2 = GAME!, 7 = No Contest (2.0.0+).
    pub method: u8,
    /// 1-based port of the player who quit out (LRAS), if any.
    pub lras_initiator: Option<u8>,
}

/// What Game Start says about a port's online player (Slippi 3.9.0+; the uid from 3.11.0).
/// Empty strings when the replay predates a field or the game was offline. Written by the
/// player's own client, so it identifies, it does not prove.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnlineIdentity {
    /// 1-based.
    pub port: u8,
    pub display_name: String,
    /// As written (`ABCD#123`); see [`normalize_code`].
    pub code: String,
    pub uid: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReplayFacts {
    pub slippi_version: [u8; 4],
    pub stage: u16,
    pub timer_secs: u32,
    pub is_teams: bool,
    /// Non-Empty ports only, in port order.
    pub players: Vec<PlayerStart>,
    /// Whether the replay carries a non-empty Gecko code list; always
    /// `gecko_sha256.is_some()`.
    pub has_gecko: bool,
    /// SHA-256 of the Gecko code list bytes (see [`gecko_fnv32`] for which
    /// bytes), lowercase hex; `None` when there is no list. The legality identity.
    pub gecko_sha256: Option<String>,
    /// Highest Post-Frame Update frame number (-123 is the first frame); `i32::MIN` if none.
    pub last_frame: i32,
    pub end: Option<GameEnd>,
    /// Leader (non-follower) state on `last_frame`, in port order. A port with
    /// no update on that frame is absent.
    pub finals: Vec<PlayerFinal>,
    /// Connect codes from the metadata, `(1-based port, normalized code)` in port order; empty
    /// for offline and console replays (see [`metadata_codes`]). Not part of the derived
    /// outcome and not covered by the engine: the file's writer says it.
    pub codes: Vec<(u8, String)>,
    /// Game Start's random seed: the same in both players' copies of a netplay game.
    pub random_seed: u32,
    /// Game Start's online identities, one per non-empty port in port order.
    pub online: Vec<OnlineIdentity>,
    /// 3.14.0+: the online match id and game number (both copies agree); `None` offline.
    pub match_id: Option<String>,
    pub game_number: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplayError {
    #[error("not a Slippi replay file")]
    NotSlp,
    #[error("replay file is truncated")]
    Truncated,
    #[error("replay event stream has a malformed or incomplete event size table")]
    BadEventSizes,
    #[error("replay has no usable Game Start event")]
    MissingGameStart,
    /// A second Game Start, a second Game End, or a Pre- or Post-Frame Update after Game
    /// End: a file the engine and this reader could read as different games.
    #[error("replay has a second Game Start or Game End, or frames after Game End")]
    UnexpectedEvent,
}

/// Oldest Slippi version whose Post-Frame Update carries every [`PlayerFrame`] field
/// (hitlag, 3.8.0, is the newest).
pub const FRAMES_MIN_VERSION: [u8; 4] = [3, 8, 0, 0];

/// One player's leader state after a frame. Ports are 1-based; `char_id` is the internal
/// character id of the Post-Frame Update (it follows Zelda/Sheik transformations);
/// `hitstun` is the frames remaining, 0 when not in hitstun; `combo` is the game's combo
/// count against this player.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlayerFrame {
    pub port: u8,
    pub char_id: u8,
    pub action: u16,
    pub x: f32,
    pub y: f32,
    pub facing: f32,
    pub percent: f32,
    pub shield: f32,
    pub hitstun: f32,
    pub hitlag: f32,
    pub stocks: u8,
    pub airborne: bool,
    pub jumps: u8,
    pub self_vx: f32,
    pub self_vy: f32,
    pub attack_vx: f32,
    pub attack_vy: f32,
    pub ground_vx: f32,
    pub state_frame: f32,
    pub combo: u8,
}

/// Both players' state on one frame; `p[0]` is the lower port.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameState {
    pub frame: i32,
    pub stage: u16,
    pub p: [PlayerFrame; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FramesError {
    #[error(transparent)]
    Replay(#[from] ReplayError),
    #[error("replay is not a two-player game")]
    NotOneVsOne,
    #[error("replay version {0:?} predates the per-frame fields")]
    TooOld([u8; 4]),
}

/// Leader state per frame of a 1v1 replay, in frame order (-123 first), one entry for each
/// frame on which both players have an update. Under rollback the last copy of a frame
/// wins. Needs Slippi [`FRAMES_MIN_VERSION`] or newer.
pub fn frames(file: &[u8]) -> Result<Vec<FrameState>, FramesError> {
    frames_of(file, parse(file)?, false)
}

/// [`frames`] for the first game of a file, as [`parse_lenient`] reads it: everything after the
/// first Game End is left out. Only for Moonwalk (a player's own history).
pub fn frames_lenient(file: &[u8]) -> Result<Vec<FrameState>, FramesError> {
    frames_of(file, parse_lenient(file)?, true)
}

/// The frames of `file`, whose facts are `facts`; `first_game`: stop at the first Game End.
fn frames_of(file: &[u8], facts: ReplayFacts, first_game: bool) -> Result<Vec<FrameState>, FramesError> {
    if facts.slippi_version < FRAMES_MIN_VERSION {
        return Err(FramesError::TooOld(facts.slippi_version));
    }
    let ports: Vec<u8> = facts.players.iter().map(|p| p.port).collect();
    let [lo, hi] = ports[..] else {
        return Err(FramesError::NotOneVsOne);
    };
    let mut by_frame: std::collections::BTreeMap<i32, [Option<PlayerFrame>; 2]> =
        std::collections::BTreeMap::new();
    // `parse` already walked the stream once, so it is well-formed here.
    for event in Events::new(raw_element(file)?)? {
        let (code, ev) = event?;
        if first_game && code == GAME_END {
            break;
        }
        if code != POST_FRAME {
            continue;
        }
        let Some((pf, state)) = events::post_frame_state(ev) else {
            continue;
        };
        if pf.is_follower {
            continue;
        }
        let slot = if state.port == lo {
            0
        } else if state.port == hi {
            1
        } else {
            continue;
        };
        by_frame.entry(pf.frame).or_default()[slot] = Some(state);
    }
    Ok(by_frame
        .into_iter()
        .filter_map(|(frame, [a, b])| {
            Some(FrameState {
                frame,
                stage: facts.stage,
                p: [a?, b?],
            })
        })
        .collect())
}

pub fn parse(file: &[u8]) -> Result<ReplayFacts, ReplayError> {
    let mut events = Events::new(raw_element(file)?)?;
    // The spec places Game Start immediately after Event Payloads.
    let start = match events.next() {
        Some(Ok((GAME_START, ev))) => {
            events::game_start(ev).ok_or(ReplayError::MissingGameStart)?
        }
        Some(Err(e)) => return Err(e),
        _ => return Err(ReplayError::MissingGameStart),
    };

    let mut tally = Tally::new(true);
    for event in events {
        let (code, ev) = event?;
        tally.feed(code, ev)?;
    }
    Ok(tally.facts(start, metadata_codes(file)))
}

/// [`parse`] for a file that may hold more than one game, as slippi-js reads it: the first
/// game only. Reading stops at the first Game End (whatever follows is not read), and a
/// second Game Start before it is skipped.
///
/// Only for Moonwalk, a player's view of their own history. The bracket judge and ladder ingest
/// use [`parse`], which refuses such a file: the engine keeps the *last* Game Start, so a reader
/// that stopped at the first Game End could verify one game and rate another.
pub fn parse_lenient(file: &[u8]) -> Result<ReplayFacts, ReplayError> {
    let mut events = Events::new(raw_element(file)?)?;
    let start = match events.next() {
        Some(Ok((GAME_START, ev))) => {
            events::game_start(ev).ok_or(ReplayError::MissingGameStart)?
        }
        Some(Err(e)) => return Err(e),
        _ => return Err(ReplayError::MissingGameStart),
    };
    let mut tally = Tally::new(true);
    for event in events {
        let (code, ev) = event?;
        if code == GAME_START {
            continue;
        }
        tally.feed(code, ev)?;
        if tally.seen_end {
            break;
        }
    }
    Ok(tally.facts(start, metadata_codes(file)))
}

/// What the events after Game Start add up to; shared by [`parse`] and [`parse_head_tail`].
struct Tally {
    /// Whether to collect the Gecko list (the head-and-tail reader cannot see all of it).
    want_gecko: bool,
    gecko: Vec<u8>,
    last_frame: i32,
    /// The frame of the last Post-Frame Update in stream order.
    newest_frame: i32,
    end: Option<GameEnd>,
    seen_end: bool,
    /// Latest leader update per player index: (frame, stocks, percent).
    latest: [Option<(i32, u8, f32)>; 4],
}

impl Tally {
    fn new(want_gecko: bool) -> Self {
        Self {
            want_gecko,
            gecko: Vec::new(),
            last_frame: i32::MIN,
            newest_frame: i32::MIN,
            end: None,
            seen_end: false,
            latest: [None; 4],
        }
    }

    fn feed(&mut self, code: u8, ev: &[u8]) -> Result<(), ReplayError> {
        match code {
            // The engine keeps the last Game Start and never reads Game End: refuse any file
            // where that could differ from what is judged here.
            GAME_START => return Err(ReplayError::UnexpectedEvent),
            PRE_FRAME | POST_FRAME | GAME_END if self.seen_end => {
                return Err(ReplayError::UnexpectedEvent)
            }
            POST_FRAME => {
                let Some(pf) = events::post_frame(ev) else {
                    return Ok(());
                };
                self.last_frame = self.last_frame.max(pf.frame);
                self.newest_frame = pf.frame;
                let slot = &mut self.latest[usize::from(pf.index)];
                // `>=`: under rollback a re-sent frame supersedes the earlier copy.
                if !pf.is_follower && slot.is_none_or(|(frame, _, _)| pf.frame >= frame) {
                    *slot = Some((pf.frame, pf.stocks, pf.percent));
                }
            }
            GAME_END => {
                self.seen_end = true;
                if let Some((method, lras)) = events::game_end(ev) {
                    self.end = Some(GameEnd {
                        method,
                        lras_initiator: lras.map(|i| i + 1),
                    });
                }
            }
            _ => {
                if self.want_gecko {
                    if let Some(chunk) = events::gecko_chunk(code, ev) {
                        self.gecko.extend_from_slice(chunk);
                    }
                }
            }
        }
        Ok(())
    }

    fn facts(self, start: events::GameStart, codes: Vec<(u8, String)>) -> ReplayFacts {
        let last_frame = self.last_frame;
        let finals = (1u8..)
            .zip(self.latest)
            .filter_map(|(port, slot)| match slot {
                Some((frame, stocks, percent)) if frame == last_frame => Some(PlayerFinal {
                    port,
                    stocks,
                    percent,
                }),
                _ => None,
            })
            .collect();
        let gecko = self.gecko;
        ReplayFacts {
            slippi_version: start.version,
            stage: start.stage,
            timer_secs: start.timer_secs,
            is_teams: start.is_teams,
            players: start.players,
            has_gecko: !gecko.is_empty(),
            gecko_sha256: (!gecko.is_empty()).then(|| hex(&Sha256::digest(&gecko))),
            last_frame,
            end: self.end,
            finals,
            codes,
            random_seed: start.random_seed,
            online: start.online,
            match_id: start.match_id,
            game_number: start.game_number,
        }
    }
}

/// What [`parse_head_tail`] reads.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickFacts {
    /// As [`parse`] would give them, except that the Gecko list is not read: `has_gecko` is
    /// `false` and `gecko_sha256` `None` whatever the file holds.
    pub facts: ReplayFacts,
    /// The metadata's `startAt`, as [`metadata_start_at`] gives it.
    pub start_at: Option<String>,
}

/// The `{U\x03raw[$U#l` header and its 4-byte length.
const RAW_START: usize = raw::RAW_HEADER.len() + 4;

/// Reads a replay from its first bytes (`head`) and its last bytes (`tail`) alone, so a
/// caller can skip the frames in between: Game Start from the head; the last frames, Game End
/// and the metadata from the tail. `file_len` is the whole file's length; `tail` is its last
/// `tail.len()` bytes. When head and tail together cover the file this is [`parse`] on the
/// joined bytes.
///
/// The tail starts somewhere inside an event, so the reader takes the first offset from which
/// the size table walks exactly to the end of the `raw` element as a well-formed ending whose
/// last frame matches the metadata's `lastFrame` (when there is one). Any doubt is an error (most
/// often [`ReplayError::Truncated`]): the caller then reads the whole file and calls [`parse`].
///
/// An unfinished file ([`is_unfinished`]) is read as [`parse_unfinished`] reads it: the stream
/// runs to the end of the file and may stop inside an event; with no metadata to check against,
/// the newest frame must be the last one the stream holds.
pub fn parse_head_tail(head: &[u8], tail: &[u8], file_len: u64) -> Result<QuickFacts, ReplayError> {
    let len = usize::try_from(file_len).map_err(|_| ReplayError::Truncated)?;
    if tail.len() > len || head.len() > len {
        return Err(ReplayError::Truncated);
    }
    let tail_start = len - tail.len();
    if head.len() >= tail_start {
        let mut whole = head.to_vec();
        whole.extend_from_slice(&tail[head.len() - tail_start..]);
        let facts = if is_unfinished(&whole) {
            parse_unfinished(&whole)?
        } else {
            parse(&whole)?
        };
        return Ok(QuickFacts {
            facts,
            start_at: metadata_start_at(&whole),
        });
    }

    let Some(rest) = head.strip_prefix(raw::RAW_HEADER) else {
        return Err(if raw::RAW_HEADER.starts_with(head) {
            ReplayError::Truncated
        } else {
            ReplayError::NotSlp
        });
    };
    let (raw_len, _) = rest
        .split_first_chunk::<4>()
        .ok_or(ReplayError::Truncated)?;
    let raw_len =
        usize::try_from(u32::from_be_bytes(*raw_len)).map_err(|_| ReplayError::Truncated)?;
    // An unfinished file ([`parse_unfinished`]): the stream runs to the end of the file.
    let unfinished = raw_len == 0;
    let raw_end = if unfinished {
        len
    } else {
        RAW_START
            .checked_add(raw_len)
            .ok_or(ReplayError::Truncated)?
    };
    // The metadata must lie wholly in the tail, and the head must not reach the tail (handled
    // above), so the raw element spans both.
    if raw_end > len || raw_end < tail_start || raw_end <= head.len() {
        return Err(ReplayError::Truncated);
    }

    let mut events = Events::new(&head[RAW_START..])?;
    let start = match events.next() {
        Some(Ok((GAME_START, ev))) => {
            events::game_start(ev).ok_or(ReplayError::MissingGameStart)?
        }
        Some(Err(e)) => return Err(e),
        _ => return Err(ReplayError::MissingGameStart),
    };

    let raw_tail = &tail[RAW_START.saturating_sub(tail_start)..raw_end - tail_start];
    let meta = metadata::metadata_after_raw(&tail[raw_end - tail_start..]);

    // Find the event boundary: the first offset whose walk ends exactly at the end of `raw`
    // and reads as a well-formed ending (no Game Start, no unlisted code, nothing after Game
    // End). Most wrong offsets fail within an event or two.
    let span = events.max_event_len().min(raw_tail.len());
    let tally = (0..span)
        .find_map(|o| {
            let mut tally = Tally::new(false);
            for event in events.resume(&raw_tail[o..]) {
                let (code, ev) = match event {
                    // An unfinished file may end inside an event, as `parse_unfinished` reads it.
                    Err(ReplayError::Truncated) if unfinished => break,
                    other => other.ok()?,
                };
                tally.feed(code, ev).ok()?;
            }
            // It must hold a frame, and the metadata's last frame when it names one. An
            // unfinished file has no metadata: its newest frame must then be the stream's last
            // one, so a misread first event cannot pass off a stray frame number.
            let last = i64::from(tally.last_frame);
            let agrees = meta.last_frame.is_none_or(|m| m == last)
                && (!unfinished || tally.newest_frame == tally.last_frame);
            (tally.last_frame != i32::MIN && agrees).then_some(tally)
        })
        .ok_or(ReplayError::Truncated)?;
    Ok(QuickFacts {
        facts: tally.facts(start, meta.codes),
        start_at: meta.start_at,
    })
}

/// Whether `file` is a replay whose writer never finished it: the `raw` element's length is
/// still 0, as the recorder leaves it until the game is over. Slippi's own readers then take
/// the rest of the file as the event stream.
pub fn is_unfinished(file: &[u8]) -> bool {
    file.strip_prefix(raw::RAW_HEADER)
        .and_then(|rest| rest.first_chunk::<4>())
        .is_some_and(|len| *len == [0; 4])
}

/// Reads a replay its writer never finished ([`is_unfinished`]), as Slippi's own readers do:
/// the event stream runs to the end of the file, and a last event the writer did not complete
/// is dropped. Such a file has no metadata (`codes` is empty, no start time), and usually no
/// Game End, so [`winner_port`] gives `None`. It must hold Game Start and at least one frame.
///
/// Only for readers that show a player's history ([`parse`] stays strict for everything else):
/// an unfinished file is not a finished game.
pub fn parse_unfinished(file: &[u8]) -> Result<ReplayFacts, ReplayError> {
    if !is_unfinished(file) {
        return Err(ReplayError::NotSlp);
    }
    let mut events = Events::new(&file[RAW_START..])?;
    let start = match events.next() {
        Some(Ok((GAME_START, ev))) => {
            events::game_start(ev).ok_or(ReplayError::MissingGameStart)?
        }
        Some(Err(e)) => return Err(e),
        _ => return Err(ReplayError::MissingGameStart),
    };
    let mut tally = Tally::new(false);
    for event in events {
        // The writer stopped mid-event: the stream ends there.
        let (code, ev) = match event {
            Err(ReplayError::Truncated) => break,
            other => other?,
        };
        tally.feed(code, ev)?;
    }
    if tally.last_frame == i32::MIN {
        return Err(ReplayError::Truncated);
    }
    Ok(tally.facts(start, Vec::new()))
}

/// The engine's display hash of the replay's Gecko code list, as `slpcheck`
/// prints it in its `gecko_hash` CSV column: FNV-1a 64-bit over the list bytes,
/// truncated to the low 32 bits, 8 lowercase hex digits. `None` when there is
/// no list. For display and cross-checking only, never for legality (use
/// [`ReplayFacts::gecko_sha256`]).
///
/// The list bytes: walking the `raw` element's events in file order, every
/// Message Splitter event (0x10) of at least 0x205 bytes whose internal command
/// (0x203) is Gecko List (0x3D) contributes bytes `1..1 + min(size at 0x201, 512)`.
/// Errors when the event stream cannot be walked to its end; unlike [`parse`]
/// it needs no Game Start.
pub fn gecko_fnv32(file: &[u8]) -> Result<Option<String>, ReplayError> {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut any = false;
    for event in Events::new(raw_element(file)?)? {
        let (code, ev) = event?;
        for &b in events::gecko_chunk(code, ev).unwrap_or_default() {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            any = true;
        }
    }
    Ok(any.then(|| format!("{:08x}", hash as u32)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The winning port of a 1v1 between two humans, or `None` when the replay
/// does not determine one.
pub fn winner_port(f: &ReplayFacts) -> Option<u8> {
    let humans: Vec<u8> = f
        .players
        .iter()
        .filter(|p| p.kind == PlayerKind::Human)
        .map(|p| p.port)
        .collect();
    let [a, b] = humans[..] else { return None };
    let end = f.end.as_ref()?;

    if end.method == 7 {
        return match end.lras_initiator? {
            p if p == a => Some(b),
            p if p == b => Some(a),
            _ => None,
        };
    }

    let final_of = |port| f.finals.iter().find(|p| p.port == port);
    let (fa, fb) = (final_of(a)?, final_of(b)?);
    match fa.stocks.cmp(&fb.stocks) {
        std::cmp::Ordering::Greater => Some(a),
        std::cmp::Ordering::Less => Some(b),
        std::cmp::Ordering::Equal => match fa.percent.partial_cmp(&fb.percent)? {
            std::cmp::Ordering::Less => Some(a),
            std::cmp::Ordering::Greater => Some(b),
            std::cmp::Ordering::Equal => None,
        },
    }
}
