//! The page's interface: plain `extern "C"` functions over linear memory (the JS glue is
//! `crates/server/assets/pages/moonwalk.js`).
//!
//! 1. `mw_alloc(n)` a buffer, copy bytes in, pass it, `mw_free(ptr, n)` it.
//! 2. `mw_add_game(head, head_len, tail, tail_len, file_len)` per replay: its first bytes and
//!    its last bytes (or the whole file as `head` with an empty tail). Status:
//!    [`ADDED`], [`NEED_WHOLE`] (read the whole file and call again), [`UNREADABLE`].
//! 3. `mw_summary(code, code_len, year)` writes a JSON document and returns a pointer to it;
//!    `mw_result_len()` is its length. An empty code means the most frequent one; year 0 is
//!    all time. The document is `{"overview":…,"summary":…}` (see [`crate::stats`]).
//! 4. `mw_reset()` forgets every game.
//!
//! Before adding games, `mw_set_offsets(ptr, len, first_day)` may give the player's UTC offset
//! per day (`len` bytes of little-endian `i16` minutes east of UTC, the first for `first_day`
//! days after 1970-01-01), so months and years follow their clock ([`stats::Offsets`]). Start
//! times in the JSON are then local (`2026-05-31T17:10:40`, no `Z`). Without it they are UTC.
//!
//! An unfinished replay (its writer never set the `raw` length; Slippi's readers take the rest
//! of the file) is read too: [`replay::parse_unfinished`]. It has no metadata, so no start time.
//!
//! Nothing here does I/O: the bytes come from the page and the JSON goes back to it.

use std::sync::Mutex;

use crate::stats::{self, GameFacts, Offsets};

pub const ADDED: i32 = 0;
pub const NEED_WHOLE: i32 = 1;
pub const UNREADABLE: i32 = 2;

struct State {
    games: Vec<GameFacts>,
    offsets: Offsets,
    unreadable: u32,
    out: Vec<u8>,
}

static STATE: Mutex<State> = Mutex::new(State {
    games: Vec::new(),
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
    match replay::parse_head_tail(head, tail, file_len) {
        Ok(q) => {
            let mut st = state();
            let start_at = q.start_at.map(|s| st.offsets.local(&s));
            st.games.push(GameFacts::from_replay(&q.facts, start_at));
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
    format!(
        "{{\"unreadable\":{},\"overview\":{},\"summary\":{}}}",
        st.unreadable,
        overview.to_json(),
        summary.to_json()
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

#[no_mangle]
pub extern "C" fn mw_reset() {
    let mut st = state();
    st.games.clear();
    st.unreadable = 0;
    st.out = Vec::new();
}
