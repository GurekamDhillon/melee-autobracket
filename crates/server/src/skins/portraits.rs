//! Portrait jobs for the box (filled in by Task 7). Until then a skin has no portrait.

use serde_json::Value;
use sqlx::{SqliteConnection, SqlitePool};

pub async fn admin_view(_db: &SqlitePool, _skin: i64, _key: &str) -> Result<Value, sqlx::Error> {
    Ok(Value::Null)
}

pub async fn queue(_conn: &mut SqliteConnection, _skin: i64, _now: i64) -> Result<(), sqlx::Error> {
    Ok(())
}
