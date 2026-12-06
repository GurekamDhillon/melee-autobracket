//! The site ruleset: what a new event is played under unless its organiser says otherwise. An
//! organiser sets it on the admin page (`settings` row `ruleset`); until then, and if the stored
//! one no longer parses or validates, it is the config file's `ruleset`.

use proto::Ruleset;
use sqlx::SqliteConnection;

use crate::config::Config;

/// The `settings` key the site ruleset is stored under.
const KEY: &str = "ruleset";

/// The ruleset new events get.
pub async fn current(conn: &mut SqliteConnection, cfg: &Config) -> Result<Ruleset, sqlx::Error> {
    Ok(stored(conn).await?.map(|(r, _)| r).unwrap_or_else(|| cfg.ruleset.clone()))
}

/// The organiser-set ruleset and when it was set, if there is a valid one.
pub async fn stored(conn: &mut SqliteConnection) -> Result<Option<(Ruleset, i64)>, sqlx::Error> {
    let row: Option<(String, i64)> =
        sqlx::query_as("SELECT value, updated_at FROM settings WHERE key = ?")
            .bind(KEY)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((json, at)) = row else { return Ok(None) };
    match serde_json::from_str::<Ruleset>(&json) {
        Ok(r) if r.validate().is_ok() => Ok(Some((r, at))),
        _ => {
            tracing::warn!("stored ruleset does not validate; using the config's");
            Ok(None)
        }
    }
}

/// Stores `r` (already validated) as the site ruleset.
pub async fn store(conn: &mut SqliteConnection, r: &Ruleset, now: i64) -> Result<(), sqlx::Error> {
    let json = serde_json::to_string(r).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(KEY)
    .bind(json)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Drops the organiser-set ruleset: new events get the config file's again.
pub async fn reset(conn: &mut SqliteConnection) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query("DELETE FROM settings WHERE key = ?")
        .bind(KEY)
        .execute(conn)
        .await?
        .rows_affected()
        > 0)
}
