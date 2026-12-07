//! Set procedures: the TO steps of a bracket set (stage strikes, bans, picks under the stage
//! clause, character order), held by the site. [`def`] is the definition an event's ruleset
//! carries; [`engine`] runs it.

mod def;
mod engine;

pub use def::*;
pub use engine::*;
