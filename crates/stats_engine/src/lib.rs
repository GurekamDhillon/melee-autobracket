//! The one stats and model engine for melee.rs pages: ladder, bracket recaps and Moonwalk.
//!
//! It holds the single feature and history encoding ([`encoding`]), the `GMSITE01` weights
//! format ([`weights`]), a plain-f32 MLP runtime ([`mlp`]) and the win% model
//! ([`winprob`]); the site models' runtime ([`analyse`]), the frames blob ([`blob`]),
//! Moonwalk's year in review ([`year`]) and the pages' wasm interfaces (`wasm`: `sm_*`;
//! `wasm_mw`: Moonwalk's `mw_*`; both behind the `wasm-api` feature, in one
//! `stats_engine.wasm`). No weights are part of this repository; callers load them from files.

pub mod analyse;
pub mod blob;
pub mod conversions;
pub mod encoding;
pub mod gru;
pub mod habits;
pub mod mlp;
pub mod moves;
#[cfg(feature = "testkit")]
pub mod testkit;
#[cfg(feature = "wasm-api")]
pub mod wasm;
#[cfg(feature = "wasm-api")]
pub mod wasm_mw;
pub mod weights;
pub mod winprob;
pub mod year;

pub use analyse::{analyse, analyse_frames, GameModels, Models, Opening};
pub use conversions::{conversions, Conversion, OpeningType};
pub use encoding::{
    encode_frame, history, history_rows, move_category, Feat, ENCODING_VERSION, HISTORY_STEPS, HISTORY_STRIDE, NCAT,
    NNUM, PB,
};
pub use habits::{habits, shrink, HabitCounts, PopTable, SHRINK_K};
pub use mlp::{embed, Mlp};
pub use moves::{move_events, MoveEvent};
pub use weights::Weights;
