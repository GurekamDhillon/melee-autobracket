//! Shared protocol for the bracket server and CLI: JSON request/response
//! types and the Ed25519 request-signing scheme that stands in for accounts.

pub mod ingame;
pub mod procedure;
pub mod ruleset;
pub mod sign;
pub mod types;

pub use ed25519_dalek::{SigningKey, VerifyingKey};
pub use ingame::*;
pub use procedure::Procedure;
pub use ruleset::Ruleset;
pub use sign::{
    canonical, check_headers, sign_request, verify_request, SignError, SignedHeaders, MAX_SKEW_SECS,
};
pub use types::*;
