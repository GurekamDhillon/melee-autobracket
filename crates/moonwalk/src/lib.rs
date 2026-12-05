//! Moonwalk: a player's year on Slippi, from their own replay folder, computed in the browser.
//!
//! [`stats`] turns per-game facts into the year's numbers and is tested natively; [`wasm`] is
//! the page's interface (plain `extern "C"` exports, no wasm-bindgen), built for
//! `wasm32-unknown-unknown` by `scripts/build-moonwalk-wasm.sh`.

pub mod stats;
pub mod wasm;
