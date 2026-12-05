//! Moonwalk: a player's year on Slippi, from their own replay folder, computed in the browser.
//!
//! [`stats`] turns per-game facts into the year's numbers and is tested natively; [`play`] adds
//! what whole replays give (stock times, the win% line and the year's moments). The page's
//! interface is [`crate::wasm_mw`] (plain `extern "C"` `mw_*` exports, no wasm-bindgen), built
//! into `stats_engine.wasm` by `scripts/build-stats-engine-wasm.sh`.

pub mod play;
pub mod stats;
