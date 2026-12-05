//! Moonwalk: a player's year on Slippi, from their own replay folder, computed in the browser.
//!
//! [`stats`] turns per-game facts into the year's numbers and is tested natively; [`play`] adds
//! what whole replays give (stock times, the win% line and the year's moments); [`wasm`] is
//! the page's interface (plain `extern "C"` exports, no wasm-bindgen), built for
//! `wasm32-unknown-unknown` by `scripts/build-moonwalk-wasm.sh`.

pub mod play;
pub mod stats;
pub mod wasm;
