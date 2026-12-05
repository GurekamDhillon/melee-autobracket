//! Win-probability model for 1v1 Slippi games. The code lives in [`stats_engine::winprob`];
//! this crate keeps the old path working for existing callers.

pub use stats_engine::winprob::*;

/// Weights of a tiny deterministic model, for tests. Never real weights.
#[cfg(feature = "testkit")]
pub fn synthetic_model_bytes() -> Vec<u8> {
    stats_engine::testkit::winprob_model_bytes(0)
}
