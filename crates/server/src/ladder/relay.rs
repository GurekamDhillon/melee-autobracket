//! Ladder sets on the live relay (docs/ladder.md, "Watching a ladder set live").
//!
//! The Launcher writes each watched broadcast's game into a growing `.slp` in its spectate
//! folder ([`ladder_viewer::ViewerEvent::GameStarted`] names the file). [`follow`] tails that
//! file and feeds its event bytes into the live relay ([`crate::live`]) under the reserved
//! event id [`LADDER_EVENT`] and the ladder set's id, as the messages a host engine streams
//! (`start_game`, `game_event`, `end_game`; docs/design/live-relay.md). So a ladder set is
//! watched exactly as a streamed bracket set is: `GET /v1/live/0/{set}`.
//!
//! `GET /ladder/api/spectate/{code}` is the lookup the game's `spectate?code=` link asks: the
//! active ladder set of the player with that connect code, when the relay has a game of it.
//!
//! Display only, like the rest of the relay: nothing here is read by ingest or ratings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use base64::Engine as _;
use ladder_viewer::Broadcast;
use serde_json::{json, Value};

use super::live_push::PUSH_CONNECTS_PER_MINUTE;
use crate::live::{Ingest, LiveSet, Source};
use crate::routes::ApiError;
use crate::state::AppState;

/// The relay's event id for ladder sets. Bracket events are SQLite row ids, which start at 1.
pub const LADDER_EVENT: i64 = 0;

/// How often the growing file is read.
const POLL: Duration = Duration::from_millis(100);
/// How long to wait for the Launcher to create the file it named.
const FILE_WAIT: Duration = Duration::from_secs(15);
/// A file that does not grow for this long is given up (the Launcher stopped writing it).
const IDLE: Duration = Duration::from_secs(60);
/// The longest one game is followed.
const MAX_GAME: Duration = Duration::from_secs(3600);
/// Most raw bytes in one `game_event` (well under the relay's 64 KiB message limit once base64).
const MAX_MESSAGE_RAW: usize = 16 * 1024;
/// Largest file followed (as `ladder_viewer::MAX_SLP_BYTES`).
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// `{U\x03raw[$U#l`: the start of every `.slp`, then the raw element's length (u32, big
/// endian; 0 while the game is being written), then the raw event bytes.
const HEADER: &[u8; 11] = b"{U\x03raw[$U#l";
const RAW_START: usize = 15;

const EVENT_PAYLOADS: u8 = 0x35;
const PRE_FRAME: u8 = 0x37;
const GAME_END: u8 = 0x39;
const FRAME_START: u8 = 0x3A;

/// Who feeds a set's game now: the viewer tailing a broadcast, or a player's own client pushing
/// (one source per set at a time; the first one in keeps it until it lets go).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Feeder {
    Viewer,
    /// A push connection: the pushing account and the connection's number.
    Push { account: i64, conn: u64 },
}

/// The sets with a feeder running (one per set: a second source for the same set is not fed in
/// while the first one's game runs). See [`super::live_push`] for the rule.
#[derive(Default)]
pub struct Followers {
    sets: std::sync::Mutex<std::collections::HashMap<i64, Feeder>>,
    next_conn: std::sync::atomic::AtomicU64,
    /// Push connection attempts per set in the last minute (the connect rate cap).
    attempts: std::sync::Mutex<std::collections::HashMap<i64, std::collections::VecDeque<std::time::Instant>>>,
}

impl Followers {
    fn lock(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<i64, Feeder>> {
        self.sets.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn claim(&self, set: i64) -> bool {
        let mut sets = self.lock();
        if sets.contains_key(&set) {
            return false;
        }
        sets.insert(set, Feeder::Viewer);
        true
    }
    pub(crate) fn release(&self, set: i64) {
        let mut sets = self.lock();
        if sets.get(&set) == Some(&Feeder::Viewer) {
            sets.remove(&set);
        }
    }
    /// A push connection of `account` takes `set`: refused while the viewer or the other player
    /// feeds it; the same account's newer connection replaces its older one (a reconnect).
    /// Returns the connection's number.
    pub(crate) fn claim_push(&self, set: i64, account: i64) -> Option<u64> {
        let mut sets = self.lock();
        match sets.get(&set) {
            None => {}
            Some(Feeder::Push { account: a, .. }) if *a == account => {}
            Some(_) => return None,
        }
        let conn = self.next_conn.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        sets.insert(set, Feeder::Push { account, conn });
        Some(conn)
    }
    pub(crate) fn release_push(&self, set: i64, conn: u64) {
        let mut sets = self.lock();
        if matches!(sets.get(&set), Some(Feeder::Push { conn: c, .. }) if *c == conn) {
            sets.remove(&set);
        }
    }
    /// One more push connection attempt on `set`: false past [`PUSH_CONNECTS_PER_MINUTE`].
    pub(crate) fn attempt(&self, set: i64) -> bool {
        let now = std::time::Instant::now();
        let mut all = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60)));
        let q = all.entry(set).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60)) {
            q.pop_front();
        }
        if q.len() >= PUSH_CONNECTS_PER_MINUTE {
            return false;
        }
        q.push_back(now);
        true
    }
    /// Whether a game of `set` is being fed now (it is being played).
    pub fn following(&self, set: i64) -> bool {
        self.lock().contains_key(&set)
    }
    /// The account whose own client pushes `set`'s game now, if one does.
    pub fn pusher(&self, set: i64) -> Option<i64> {
        match self.lock().get(&set) {
            Some(Feeder::Push { account, .. }) => Some(*account),
            _ => None,
        }
    }
    /// Who feeds `set` now: `"viewer"` (a broadcast tailed by the ladder viewer), `"push"` (a
    /// player's own client) or `None`.
    pub fn feeder(&self, set: i64) -> Option<&'static str> {
        self.lock().get(&set).map(|f| match f {
            Feeder::Viewer => "viewer",
            Feeder::Push { .. } => "push",
        })
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ladder/api/spectate/{code}", get(lookup))
        .route("/ladder/api/sets/{set}/games/{n}/live", get(super::live_push::push))
}

/// The active set `broadcast` belongs to (its code is one of the set's two codes).
fn set_of(state: &AppState, b: &Broadcast) -> Option<i64> {
    let code = super::broadcast_code(b)?;
    let sets = state.ladder.sets.lock().unwrap_or_else(|e| e.into_inner());
    sets.iter().find(|(_, a, b)| *a == code || *b == code).map(|s| s.0)
}

/// Starts following `path` (a game the Launcher began writing for `broadcast`) into the relay,
/// when the broadcast is of an active set and the relay is on. Returns at once.
pub fn start(state: &AppState, broadcast: &Broadcast, path: PathBuf) {
    if !state.cfg.live_relay {
        return;
    }
    let Some(set) = set_of(state, broadcast) else {
        return;
    };
    if !state.ladder.relay.claim(set) {
        return;
    }
    let st = state.clone();
    let task = tokio::spawn(async move {
        let game_no = next_game_no(&st, set).await;
        let live = st.live.set(LADDER_EVENT, set);
        match follow(&live, game_no, &path, crate::db::now_unix()).await {
            Ok(n) => tracing::info!(set, game_no, messages = n, "ladder relay: game followed"),
            Err(e) => tracing::warn!(set, game_no, error = %e, "ladder relay: game not followed"),
        }
        st.ladder.relay.release(set);
    });
    state.tasks.add(task.abort_handle());
}

/// The relay's game number for the next game of `set`: after the set's stored games and after
/// any game the relay already holds for it (a game the ingest refused is not stored).
async fn next_game_no(state: &AppState, set: i64) -> i64 {
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_games WHERE set_id = ?")
        .bind(set)
        .fetch_one(&state.db)
        .await
        .unwrap_or(0);
    let held = state
        .live
        .list(Some(LADDER_EVENT))
        .into_iter()
        .find(|i| i.set_id == set)
        .map_or(0, |i| i.game_no);
    stored.max(held) + 1
}

/// Forgets the relay streams of ladder sets that are no longer active (called every tick).
pub fn prune(state: &AppState, active: &[(i64, String, String)]) {
    for info in state.live.list(Some(LADDER_EVENT)) {
        if !active.iter().any(|s| s.0 == info.set_id) {
            state.live.forget(LADDER_EVENT, info.set_id);
        }
    }
}

/// Tails the `.slp` at `path` as the Launcher writes it and feeds it into `live` as game
/// `game_no`: `start_game`, one `game_event` per frame (whole events only), `end_game` after
/// the Game End event (or once the file's raw length is final). Returns the messages sent.
pub async fn follow(live: &LiveSet, game_no: i64, path: &Path, now: i64) -> Result<u64, String> {
    let generation = live
        .claim(game_no, Source::Viewer, now)
        .map_err(|b| format!("another source feeds this set ({b:?})"))?;
    let mut cursor = 0u64;
    let mut send = |kind: &str, payload: Option<&[u8]>| -> Result<(), String> {
        let mut msg = json!({ "type": kind, "cursor": cursor, "next_cursor": cursor + 1 });
        if let Some(p) = payload {
            msg["payload"] = Value::from(base64::engine::general_purpose::STANDARD.encode(p));
        }
        match live.ingest(generation, &msg.to_string()) {
            Ingest::Ok | Ingest::Reply(_) => {
                cursor += 1;
                Ok(())
            }
            Ingest::Close(why) => Err(format!("relay refused the stream: {why}")),
        }
    };

    let started = tokio::time::Instant::now();
    let mut file = loop {
        match tokio::fs::File::open(path).await {
            Ok(f) => break f,
            Err(_) if started.elapsed() < FILE_WAIT => tokio::time::sleep(POLL).await,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    };
    send("start_game", None)?;

    let mut buf: Vec<u8> = Vec::new();
    let mut read_to = 0u64;
    let mut parser = Parser::default();
    let mut last_growth = tokio::time::Instant::now();
    loop {
        let grew = read_more(&mut file, &mut buf, &mut read_to).await?;
        if grew {
            last_growth = tokio::time::Instant::now();
        }
        if buf.len() >= RAW_START {
            if &buf[..HEADER.len()] != HEADER {
                return Err("not a .slp file".into());
            }
            let raw_len = u32::from_be_bytes([buf[11], buf[12], buf[13], buf[14]]) as usize;
            let end = if raw_len == 0 { buf.len() } else { (RAW_START + raw_len).min(buf.len()) };
            let messages = parser.take(&buf[RAW_START..end])?;
            for m in &messages {
                send("game_event", Some(m))?;
            }
            let complete = raw_len != 0 && parser.consumed == raw_len;
            if parser.ended || complete {
                send("end_game", None)?;
                return Ok(cursor);
            }
        }
        if read_to > MAX_FILE {
            return Err("file too large".into());
        }
        if last_growth.elapsed() > IDLE || started.elapsed() > MAX_GAME {
            // The game was cut off: close it for viewers so the page does not hang.
            send("end_game", None)?;
            return Err("the file stopped growing before the game's end".into());
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Appends what was written to `file` since `read_to`. Whether anything was read.
async fn read_more(file: &mut tokio::fs::File, buf: &mut Vec<u8>, read_to: &mut u64) -> Result<bool, String> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    file.seek(std::io::SeekFrom::Start(*read_to)).await.map_err(|e| e.to_string())?;
    let mut chunk = Vec::new();
    let n = file.read_to_end(&mut chunk).await.map_err(|e| e.to_string())?;
    *read_to += n as u64;
    buf.extend_from_slice(&chunk);
    // The header's length is rewritten in place when the game ends: read it again.
    if buf.len() >= RAW_START && n == 0 {
        let mut head = [0u8; RAW_START];
        file.seek(std::io::SeekFrom::Start(0)).await.map_err(|e| e.to_string())?;
        if file.read_exact(&mut head).await.is_ok() {
            buf[..RAW_START].copy_from_slice(&head);
        }
    }
    Ok(n > 0)
}

/// Splits the raw event stream into relay messages: whole events only, a new message at each
/// frame's first event (Frame Start, or the first Pre-Frame Update of a frame in streams
/// without Frame Start), at most [`MAX_MESSAGE_RAW`] bytes each.
#[derive(Default)]
pub struct Parser {
    sizes: Option<Box<[Option<u16>; 256]>>,
    /// Raw bytes already turned into messages.
    pub consumed: usize,
    /// The Game End event has been read.
    pub ended: bool,
    /// The command of the last event read.
    last: u8,
}

impl Parser {
    /// The messages of the whole events in `raw[self.consumed..]` (`raw` is the stream from its
    /// start, as far as it is written).
    pub fn take(&mut self, raw: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        let mut cur: Vec<u8> = Vec::new();
        let mut at = self.consumed;
        while !self.ended && at < raw.len() {
            let code = raw[at];
            let len = match &self.sizes {
                None => {
                    if code != EVENT_PAYLOADS {
                        return Err("the event stream does not start with Event Payloads".into());
                    }
                    let Some(&n) = raw.get(at + 1) else { break };
                    let n = usize::from(n);
                    if n == 0 || (n - 1) % 3 != 0 {
                        return Err("bad Event Payloads size".into());
                    }
                    if raw.len() < at + 1 + n {
                        break;
                    }
                    let mut sizes = Box::new([None; 256]);
                    for p in raw[at + 2..at + 1 + n].chunks_exact(3) {
                        sizes[usize::from(p[0])] = Some(u16::from_be_bytes([p[1], p[2]]));
                    }
                    self.sizes = Some(sizes);
                    1 + n
                }
                Some(sizes) => match sizes[usize::from(code)] {
                    Some(s) => 1 + usize::from(s),
                    None => return Err(format!("unknown event 0x{code:02x} at raw offset {at}")),
                },
            };
            if raw.len() < at + len {
                break; // the rest of this event is not written yet
            }
            let has_frame_start = self.sizes.as_ref().is_some_and(|s| s[usize::from(FRAME_START)].is_some());
            let frame_begins = code == FRAME_START || (!has_frame_start && code == PRE_FRAME && self.last != PRE_FRAME);
            if !cur.is_empty() && (frame_begins || cur.len() + len > MAX_MESSAGE_RAW) {
                out.push(std::mem::take(&mut cur));
            }
            cur.extend_from_slice(&raw[at..at + len]);
            at += len;
            self.last = code;
            if code == GAME_END {
                self.ended = true;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        self.consumed = at;
        Ok(out)
    }
}

/// The relay's viewer URL base from `[ladder] site`: `https://h` -> `wss://h`, `http://h` ->
/// `ws://h`.
fn ws_base(site: &str) -> Option<String> {
    let site = site.trim_end_matches('/');
    if let Some(rest) = site.strip_prefix("https://") {
        Some(format!("wss://{rest}"))
    } else {
        site.strip_prefix("http://").map(|rest| format!("ws://{rest}"))
    }
}

/// `GET /ladder/api/spectate/{code}` (code `TAG-123` or `TAG#123`): `{event_id, set_id,
/// watch_url}` when the player is in an active ladder set the relay has a game of; 404
/// otherwise (one answer for every reason).
async fn lookup(State(state): State<AppState>, UrlPath(code): UrlPath<String>) -> Result<Json<Value>, ApiError> {
    let not_live = || ApiError::new(StatusCode::NOT_FOUND, "not live");
    let cfg = state.cfg.ladder.as_ref().ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such route"))?;
    if !state.cfg.live_relay {
        return Err(not_live());
    }
    let code = replay::normalize_code(&code.replacen('-', "#", 1)).ok_or_else(not_live)?;
    let set: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state = 'active' AND (code_a = ? OR code_b = ?)
         ORDER BY id DESC LIMIT 1",
    )
    .bind(&code)
    .bind(&code)
    .fetch_optional(&state.db)
    .await?;
    let set = set.ok_or_else(not_live)?;
    if !state.live.list(Some(LADDER_EVENT)).iter().any(|i| i.set_id == set) {
        return Err(not_live());
    }
    let base = ws_base(&cfg.site).ok_or_else(not_live)?;
    Ok(Json(json!({
        "event_id": LADDER_EVENT,
        "set_id": set,
        "watch_url": format!("{base}/v1/live/{LADDER_EVENT}/{set}"),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream() -> Vec<u8> {
        // Event Payloads: 0x36 (3 bytes), 0x3A (4), 0x37 (2), 0x39 (1).
        let mut raw = vec![EVENT_PAYLOADS, 13, 0x36, 0, 3, FRAME_START, 0, 4, PRE_FRAME, 0, 2, GAME_END, 0, 1];
        raw.extend([0x36, 1, 2, 3]);
        for f in 0..3u8 {
            raw.extend([FRAME_START, f, 0, 0, 0]);
            raw.extend([PRE_FRAME, 1, f]);
            raw.extend([PRE_FRAME, 2, f]);
        }
        raw.extend([GAME_END, 2]);
        raw
    }

    #[test]
    fn messages_are_whole_events_split_at_each_frame() {
        let raw = stream();
        let mut p = Parser::default();
        let all = p.take(&raw).unwrap();
        assert!(p.ended);
        assert_eq!(p.consumed, raw.len());
        assert_eq!(all.concat(), raw);
        // head (payloads + game start), three frames (the last with Game End)
        assert_eq!(all.len(), 4);
        assert_eq!(all[0][0], EVENT_PAYLOADS);
        assert!(all[1..].iter().all(|m| m[0] == FRAME_START));
    }

    #[test]
    fn a_partly_written_event_waits_for_the_rest() {
        let raw = stream();
        let mut p = Parser::default();
        let mut got = Vec::new();
        for cut in [1, 9, 15, 20, 21, 33, raw.len()] {
            got.extend(p.take(&raw[..cut]).unwrap());
        }
        assert!(p.ended);
        assert_eq!(got.concat(), raw);
    }

    #[test]
    fn an_unknown_event_is_an_error() {
        let mut raw = stream();
        raw[14] = 0x77;
        assert!(Parser::default().take(&raw).is_err());
    }

    #[test]
    fn watch_url_scheme_follows_the_site() {
        assert_eq!(ws_base("https://melee.rs/").as_deref(), Some("wss://melee.rs"));
        assert_eq!(ws_base("http://127.0.0.1:8790").as_deref(), Some("ws://127.0.0.1:8790"));
        assert_eq!(ws_base("melee.rs"), None);
    }
}
