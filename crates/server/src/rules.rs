//! The site ruleset: what a new event is played under unless its organiser says otherwise.

use proto::Ruleset;
use sqlx::SqliteConnection;

use crate::config::Config;

/// The ruleset new events get.
pub async fn current(_conn: &mut SqliteConnection, cfg: &Config) -> Result<Ruleset, sqlx::Error> {
    Ok(cfg.ruleset.clone())
}
