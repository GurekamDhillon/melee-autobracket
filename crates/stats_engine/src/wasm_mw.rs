//! The page's interface: plain `extern "C"` functions over linear memory (the JS glue is
//! `crates/server/assets/pages/moonwalk.js`).
//!
//! 1. `mw_alloc(n)` a buffer, copy bytes in, pass it, `mw_free(ptr, n)` it.
//! 2. `mw_add_game(head, head_len, tail, tail_len, file_len)` per replay: its first bytes and
//!    its last bytes (or the whole file as `head` with an empty tail). Status:
//!    [`ADDED`], [`NEED_WHOLE`] (read the whole file and call again), [`UNREADABLE`].
//! 3. `mw_summary(code, code_len, year)` writes a JSON document and returns a pointer to it;
//!    `mw_result_len()` is its length. An empty code means the most frequent one; year 0 is
//!    all time. The document is `{"unreadable":…,"overview":…,"summary":…,"model":…,"play":…}`
//!    (see [`crate::year::stats`] and [`crate::year::play`]).
//! 4. `mw_reset()` forgets every game.
//!
//! Before adding games, `mw_set_offsets(ptr, len, first_day)` may give the player's UTC offset
//! per day (`len` bytes of little-endian `i16` minutes east of UTC, the first for `first_day`
//! days after 1970-01-01), so months and years follow their clock ([`stats::Offsets`]). Start
//! times in the JSON are then local (`2026-05-31T17:10:40`, no `Z`). Without it they are UTC.
//!
//! An unfinished replay (its writer never set the `raw` length; Slippi's readers take the rest
//! of the file) is read too: [`replay::parse_unfinished`]. It has no metadata, so no start time.
//! A whole file holding two games is read up to its first Game End ([`replay::parse_lenient`]).
//!
//! The frame pass (v2), after the fast pass:
//!
//! - `mw_set_model(ptr, len)` loads win% weights (`GMEVAL01`, from the page; never built in):
//!   1 when they load, 0 otherwise (and an empty buffer unloads them). Without a model there
//!   is no win% line and the summary's `play.win` is `null`. `mw_has_model()` says which.
//! - `mw_game_count()` is the number of games added so far; the game `mw_add_game` just added
//!   is `mw_game_count() - 1`.
//! - `mw_frame_targets(code, code_len)` writes a JSON list of the games of `code` (empty: the
//!   most frequent) that the frame pass has not read yet (`mw_result_len()` is its length).
//! - `mw_add_frames(index, ptr, len)` takes one of them whole: [`ADDED`], or [`UNREADABLE`]
//!   (not a 1v1 with per-frame data; it is not offered again).
//! - In a worker: `mw_analyse(ptr, len)` reads a whole replay in that instance (with its own
//!   model) and writes the frames as bytes ([`GameFrames::to_bytes`]; `mw_result_len()`, 0 when
//!   unreadable); the page's instance takes them with `mw_put_frames(index, ptr, len)`
//!   ([`ADDED`], or [`UNREADABLE`] for empty or bad bytes, and the game is not offered again).
//! - The summary then carries `"model"` and `"play"` ([`crate::year::play::PlayYear`]).
//!
//! The site models (danger, punish, the habits table), before the frame pass:
//!
//! - `mw_set_site_model(kind_ptr, kind_len, ptr, len)` loads one into the same models as the
//!   recap's `sm_set_model` ([`crate::wasm`]): 1 when it loads, else 0 (an empty buffer
//!   unloads that kind, and also answers 0). The page loads them in every instance, its own
//!   included (the habits table shrinks the year's counts there).
//! - With any of them loaded, the frame pass's bytes carry each game's results
//!   ([`GameFrames::to_bytes`] version 2) and `play` gains `"models"`
//!   ([`crate::year::play::YearModels`]); with none, the document is exactly as before.
//!
//! Nothing here does I/O: the bytes come from the page and the JSON goes back to it.

use std::sync::{Arc, Mutex};

use crate::winprob::WinProb;
use crate::year::play::{self, GameFrames};
use crate::year::stats::{self, GameFacts, Offsets};

pub const ADDED: i32 = 0;
pub const NEED_WHOLE: i32 = 1;
pub const UNREADABLE: i32 = 2;

/// The frame pass's progress on one game.
enum Frames {
    Pending,
    /// Boxed: with the site models a game's frames are large.
    Done(Box<GameFrames>),
    Failed,
}

struct State {
    games: Vec<GameFacts>,
    /// One per game.
    frames: Vec<Frames>,
    /// Shared so a replay is read without holding the lock: in the browser a panic traps and
    /// never unlocks, which would stop every later call.
    model: Option<Arc<WinProb>>,
    offsets: Offsets,
    unreadable: u32,
    out: Vec<u8>,
}

static STATE: Mutex<State> = Mutex::new(State {
    games: Vec::new(),
    frames: Vec::new(),
    model: None,
    offsets: Offsets {
        first_day: 0,
        minutes: Vec::new(),
    },
    unreadable: 0,
    out: Vec::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A buffer of `len` bytes for the page to fill; give it back with [`mw_free`].
#[no_mangle]
pub extern "C" fn mw_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `ptr` and `len` must be exactly what one [`mw_alloc`] call took and returned.
#[no_mangle]
pub unsafe extern "C" fn mw_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(Vec::from_raw_parts(ptr, 0, len.max(1)));
    }
}

unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

/// One replay; see the module docs for the status.
///
/// # Safety
/// Each pointer must be valid for reads of its length (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_add_game(
    head_ptr: *const u8,
    head_len: usize,
    tail_ptr: *const u8,
    tail_len: usize,
    file_len: u32,
) -> i32 {
    add_game(
        bytes(head_ptr, head_len),
        bytes(tail_ptr, tail_len),
        u64::from(file_len),
    )
}

/// [`mw_add_game`] on slices.
pub fn add_game(head: &[u8], tail: &[u8], file_len: u64) -> i32 {
    let whole = head.len() as u64 >= file_len;
    // A whole file the strict reader refuses may hold two games (a recorder that never closed
    // the first): Moonwalk reads the first, as slippi-js does.
    let read = replay::parse_head_tail(head, tail, file_len).or_else(|e| match e {
        replay::ReplayError::UnexpectedEvent if whole => replay::parse_lenient(head).map(|facts| {
            replay::QuickFacts {
                start_at: replay::metadata_start_at(head),
                facts,
            }
        }),
        e => Err(e),
    });
    match read {
        Ok(q) => {
            let mut st = state();
            let start_at = q.start_at.map(|s| st.offsets.local(&s));
            st.games.push(GameFacts::from_replay(&q.facts, start_at));
            st.frames.push(Frames::Pending);
            ADDED
        }
        Err(_) if !whole => NEED_WHOLE,
        Err(_) => {
            state().unreadable += 1;
            UNREADABLE
        }
    }
}

/// The JSON document for `code` (empty: the most frequent) and `year` (0: all time).
pub fn summary_json(code: &str, year: i32) -> String {
    let st = state();
    let overview = stats::overview(&st.games);
    let code = if code.is_empty() {
        overview.codes.first().map_or("", |c| c.code.as_str())
    } else {
        code
    };
    let year = (year != 0).then_some(year);
    let summary = stats::summarize(&st.games, code, year);
    let read: Vec<(&GameFacts, &GameFrames)> = st
        .games
        .iter()
        .zip(&st.frames)
        .filter_map(|(g, f)| match f {
            Frames::Done(f) => Some((g, &**f)),
            _ => None,
        })
        .collect();
    let site = crate::wasm::site_models();
    let play = play::play_year_with(&read, code, year, site.as_deref().and_then(|m| m.pop.as_ref()));
    format!(
        "{{\"unreadable\":{},\"overview\":{},\"summary\":{},\"model\":{},\"play\":{}}}",
        st.unreadable,
        overview.to_json(),
        summary.to_json(),
        st.model.is_some(),
        play.to_json()
    )
}

/// # Safety
/// `code_ptr` must be valid for reads of `code_len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_summary(code_ptr: *const u8, code_len: usize, year: i32) -> *const u8 {
    let code = String::from_utf8_lossy(bytes(code_ptr, code_len)).into_owned();
    let json = summary_json(&code, year);
    let mut st = state();
    st.out = json.into_bytes();
    st.out.as_ptr()
}

/// The length of the last [`mw_summary`] document.
#[no_mangle]
pub extern "C" fn mw_result_len() -> usize {
    state().out.len()
}

/// The player's UTC offsets (see the module docs); for the games added after it.
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_set_offsets(ptr: *const u8, len: usize, first_day: i32) {
    set_offsets(bytes(ptr, len), first_day);
}

/// [`mw_set_offsets`] on a slice.
pub fn set_offsets(le_minutes: &[u8], first_day: i32) {
    let (pairs, _) = le_minutes.as_chunks::<2>();
    state().offsets = Offsets {
        first_day: i64::from(first_day),
        minutes: pairs.iter().map(|&p| i16::from_le_bytes(p)).collect(),
    };
}

/// Loads the win% weights (see the module docs): 1 when they load, else 0.
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_set_model(ptr: *const u8, len: usize) -> i32 {
    set_model(bytes(ptr, len))
}

/// [`mw_set_model`] on a slice.
pub fn set_model(b: &[u8]) -> i32 {
    let model = if b.is_empty() {
        None
    } else {
        WinProb::from_bytes(b).ok().map(Arc::new)
    };
    let ok = model.is_some();
    state().model = model;
    i32::from(ok)
}

/// Loads site model `kind` (see the module docs): 1 when it loads, else 0.
///
/// # Safety
/// Each pointer must be valid for reads of its length (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_set_site_model(kind_ptr: *const u8, kind_len: usize, ptr: *const u8, len: usize) -> i32 {
    let kind = String::from_utf8_lossy(bytes(kind_ptr, kind_len)).into_owned();
    set_site_model(&kind, bytes(ptr, len))
}

/// [`mw_set_site_model`] on slices.
pub fn set_site_model(kind: &str, b: &[u8]) -> i32 {
    if b.is_empty() {
        crate::wasm::clear_model(kind);
        return 0;
    }
    crate::wasm::set_model(kind, b)
}

/// 1 when win% weights are loaded.
#[no_mangle]
pub extern "C" fn mw_has_model() -> i32 {
    i32::from(state().model.is_some())
}

/// Games added so far.
#[no_mangle]
pub extern "C" fn mw_game_count() -> u32 {
    u32::try_from(state().games.len()).unwrap_or(u32::MAX)
}

/// The games of `code` (empty: the most frequent) the frame pass has yet to read, as JSON.
pub fn frame_targets(code: &str) -> String {
    let st = state();
    let code = if code.is_empty() {
        stats::overview(&st.games)
            .codes
            .first()
            .map_or(String::new(), |c| c.code.clone())
    } else {
        code.to_string()
    };
    let idx: Vec<usize> = st
        .games
        .iter()
        .zip(&st.frames)
        .enumerate()
        .filter(|(_, (g, f))| {
            matches!(f, Frames::Pending) && g.players.len() == 2 && g.player_with(&code).is_some()
        })
        .map(|(i, _)| i)
        .collect();
    stats::list(&idx, |i| i.to_string())
}

/// # Safety
/// `code_ptr` must be valid for reads of `code_len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_frame_targets(code_ptr: *const u8, code_len: usize) -> *const u8 {
    let code = String::from_utf8_lossy(bytes(code_ptr, code_len)).into_owned();
    let json = frame_targets(&code);
    let mut st = state();
    st.out = json.into_bytes();
    st.out.as_ptr()
}

/// The model, cloned out of the state so the lock is free while a replay is read.
fn model() -> Option<Arc<WinProb>> {
    state().model.clone()
}

/// Whether a panic left the state's lock poisoned (natively; in the browser it would trap with
/// the lock held). For tests: reading a replay must never hold it.
#[doc(hidden)]
pub fn state_poisoned() -> bool {
    STATE.is_poisoned()
}

/// The frame pass on game `index`, from its whole file.
pub fn add_frames(index: u32, file: &[u8]) -> i32 {
    if index as usize >= state().frames.len() {
        return UNREADABLE;
    }
    let site = crate::wasm::site_models();
    let read = play::analyse_file_with_models(file, model().as_deref(), site.as_deref());
    let mut st = state();
    let Some(slot) = st.frames.get_mut(index as usize) else {
        return UNREADABLE;
    };
    let ok = read.is_some();
    *slot = read.map_or(Frames::Failed, |g| Frames::Done(Box::new(g)));
    if ok {
        ADDED
    } else {
        UNREADABLE
    }
}

/// The frame pass on one whole replay, as bytes for [`put_frames`] (empty when unreadable).
pub fn analyse(file: &[u8]) -> Vec<u8> {
    let site = crate::wasm::site_models();
    analyse_with(file, |f, m| play::analyse_file_with_models(f, m, site.as_deref()))
}

/// [`analyse`] with the reader given; the lock is not held while it runs.
#[doc(hidden)]
pub fn analyse_with(
    file: &[u8],
    read: impl FnOnce(&[u8], Option<&WinProb>) -> Option<GameFrames>,
) -> Vec<u8> {
    let model = model();
    read(file, model.as_deref()).map_or_else(Vec::new, |g| g.to_bytes())
}

/// [`analyse`]; the bytes are the result (`mw_result_len()` long).
///
/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_analyse(ptr: *const u8, len: usize) -> *const u8 {
    let out = analyse(bytes(ptr, len));
    let mut st = state();
    st.out = out;
    st.out.as_ptr()
}

/// Game `index`'s frames from [`analyse`]'s bytes.
pub fn put_frames(index: u32, b: &[u8]) -> i32 {
    let mut st = state();
    let Some(slot) = st.frames.get_mut(index as usize) else {
        return UNREADABLE;
    };
    match GameFrames::from_bytes(b) {
        Some(g) => {
            *slot = Frames::Done(Box::new(g));
            ADDED
        }
        None => {
            *slot = Frames::Failed;
            UNREADABLE
        }
    }
}

/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_put_frames(index: u32, ptr: *const u8, len: usize) -> i32 {
    put_frames(index, bytes(ptr, len))
}

/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn mw_add_frames(index: u32, ptr: *const u8, len: usize) -> i32 {
    add_frames(index, bytes(ptr, len))
}

/// Forgets every game (the model and the offsets stay).
#[no_mangle]
pub extern "C" fn mw_reset() {
    let mut st = state();
    st.games.clear();
    st.frames.clear();
    st.unreadable = 0;
    st.out = Vec::new();
}
