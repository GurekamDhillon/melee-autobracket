//! The one stats and model engine for melee.rs pages: ladder, bracket recaps and Moonwalk.
//!
//! It holds the single feature and history encoding ([`encoding`]), the `GMSITE01` weights
//! format ([`weights`]), a plain-f32 MLP runtime ([`mlp`]) and the win% model
//! ([`winprob`]). No weights are part of this repository; callers load them from files.

pub mod conversions;
pub mod encoding;
pub mod habits;
pub mod mlp;
#[cfg(feature = "testkit")]
pub mod testkit;
pub mod weights;
pub mod winprob;

pub use conversions::{conversions, Conversion, OpeningType};
pub use encoding::{
    encode_frame, history, move_category, Feat, ENCODING_VERSION, HISTORY_STEPS, HISTORY_STRIDE, NCAT,
    NNUM, PB,
};
pub use habits::{habits, shrink, HabitCounts, PopTable, SHRINK_K};
pub use mlp::{embed, Mlp};
pub use weights::Weights;
