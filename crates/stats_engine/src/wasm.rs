//! The page's interface: plain `extern "C"` functions over linear memory, in Moonwalk's
//! pattern (the JS glue is `crates/server/assets/pages/engine.js`, `Engine.call`).
//!
//! 1. `sm_alloc(n)` a buffer, copy bytes in, pass it, `sm_free(ptr, n)` it.
//! 2. `sm_set_model(kind_ptr, kind_len, ptr, len)` loads `danger` or `punish` weights
//!    (`GMSITE01`) or the `habits` population table (JSON): 1 when they load, else 0 (and the
//!    model loaded before stays; the result, `sm_result_len()` long, is then `{"error":"…"}`).
//! 3. `sm_analyse_slp(ptr, len)` (a whole `.slp`) or `sm_analyse_blob(ptr, len)` (a
//!    [`crate::blob`]) writes the JSON of [`GameModels`], or `{"error":"…"}`, and returns a
//!    pointer to it; `sm_result_len()` is its length.
//! 4. `sm_shrink(counts_ptr, len, pair_self, pair_other, band)` takes one player's
//!    [`HabitCounts`] as JSON, their character and the opponent's, and a rating band (0..=3,
//!    or 255 for none: the `"all"` prior), and writes [`Splits`] as JSON (or an error). The
//!    recap passes the viewer's rating quantile among rated ladder players, 255 when the viewer
//!    is unrated; Moonwalk always passes 255.
//!
//! Nothing here does I/O: the bytes come from the page and the JSON goes back to it.

use std::sync::{Arc, Mutex};

use crate::analyse::{analyse, analyse_frames, splits, GameModels, Models, Splits};
use crate::habits::HabitCounts;

struct State {
    /// Shared so a game is analysed without holding the lock: in the browser a panic traps
    /// and never unlocks, which would stop every later call.
    models: Option<Arc<Models>>,
    out: Vec<u8>,
}

static STATE: Mutex<State> = Mutex::new(State {
    models: None,
    out: Vec::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn models() -> Arc<Models> {
    state().models.clone().unwrap_or_default()
}

/// The loaded models, shared with Moonwalk's frame pass (`mw_set_site_model` loads into them
/// too); `None` while none is loaded.
pub(crate) fn site_models() -> Option<Arc<Models>> {
    state().models.clone().filter(|m| m.any())
}

/// Unloads model `kind` (Moonwalk's `mw_set_site_model` with an empty buffer); false for an
/// unknown kind.
pub(crate) fn clear_model(kind: &str) -> bool {
    let mut m = (*models()).clone();
    let ok = m.clear(kind);
    state().models = Some(Arc::new(m));
    ok
}

/// A buffer of `len` bytes for the page to fill; give it back with [`sm_free`].
#[no_mangle]
pub extern "C" fn sm_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `ptr` and `len` must be exactly what one [`sm_alloc`] call took and returned.
#[no_mangle]
pub unsafe extern "C" fn sm_free(ptr: *mut u8, len: usize) {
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

/// Stores `json` as the result and returns a pointer to it.
fn result(json: String) -> *const u8 {
    let mut st = state();
    st.out = json.into_bytes();
    st.out.as_ptr()
}

/// The length of the last result.
#[no_mangle]
pub extern "C" fn sm_result_len() -> usize {
    state().out.len()
}

fn error_json(e: &str) -> String {
    serde_json::json!({ "error": e }).to_string()
}

/// [`sm_set_model`] on slices: 1 when the model loads, else 0 with the reason as the result.
pub fn set_model(kind: &str, b: &[u8]) -> i32 {
    let mut m = (*models()).clone();
    match m.set(kind, b) {
        Ok(_) => {
            state().models = Some(Arc::new(m));
            1
        }
        Err(e) => {
            result(error_json(&format!("{kind}: {e}")));
            0
        }
    }
}

/// The last result as text (for tests).
#[doc(hidden)]
pub fn last_result() -> String {
    String::from_utf8_lossy(&state().out).into_owned()
}

/// # Safety
/// Each pointer must be valid for reads of its length (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn sm_set_model(kind_ptr: *const u8, kind_len: usize, ptr: *const u8, len: usize) -> i32 {
    let kind = String::from_utf8_lossy(bytes(kind_ptr, kind_len)).into_owned();
    set_model(&kind, bytes(ptr, len))
}

fn game_json(g: Result<GameModels, String>) -> String {
    match g.and_then(|g| serde_json::to_string(&g).map_err(|e| e.to_string())) {
        Ok(j) => j,
        Err(e) => error_json(&e),
    }
}

/// [`sm_analyse_slp`] on a slice.
pub fn analyse_slp_json(file: &[u8]) -> String {
    game_json(analyse(&models(), file))
}

/// [`sm_analyse_blob`] on a slice.
pub fn analyse_blob_json(blob: &[u8]) -> String {
    let g = crate::blob::from_blob(blob)
        .ok_or_else(|| "not a frames blob".to_owned())
        .map(|f| analyse_frames(&models(), &f));
    game_json(g)
}

/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn sm_analyse_slp(ptr: *const u8, len: usize) -> *const u8 {
    result(analyse_slp_json(bytes(ptr, len)))
}

/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn sm_analyse_blob(ptr: *const u8, len: usize) -> *const u8 {
    result(analyse_blob_json(bytes(ptr, len)))
}

/// [`sm_shrink`] on a slice.
pub fn shrink_json(counts: &[u8], pair_self: u32, pair_other: u32, band: u32) -> String {
    let parsed = (|| -> Result<Splits, String> {
        let c: HabitCounts = serde_json::from_slice(counts).map_err(|e| e.to_string())?;
        let pair = (
            u8::try_from(pair_self).map_err(|_| "pair_self is not a character id")?,
            u8::try_from(pair_other).map_err(|_| "pair_other is not a character id")?,
        );
        let band = match band {
            255 => None,
            0..=3 => Some(band as u8),
            _ => return Err(format!("band {band} is not 0..=3 or 255")),
        };
        Ok(splits(models().pop.as_ref(), &c, pair, band))
    })();
    match parsed.and_then(|s| serde_json::to_string(&s).map_err(|e| e.to_string())) {
        Ok(j) => j,
        Err(e) => error_json(&e),
    }
}

/// # Safety
/// `ptr` must be valid for reads of `len` bytes (or null with length 0).
#[no_mangle]
pub unsafe extern "C" fn sm_shrink(ptr: *const u8, len: usize, pair_self: u32, pair_other: u32, band: u32) -> *const u8 {
    result(shrink_json(bytes(ptr, len), pair_self, pair_other, band))
}
