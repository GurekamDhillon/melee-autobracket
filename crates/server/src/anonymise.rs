//! Anonymising a removed Zitadel user (filled by the Zitadel hooks task).

use sqlx::SqliteConnection;

/// Whether `account` belongs to a removed user: its `sub` is tombstoned. Public pages (recaps,
/// stream overlays) show such a player as "player {id}" and serve nothing addressed to them.
/// An unknown account is not anonymised.
pub async fn is_anonymised(conn: &mut SqliteConnection, account: i64) -> Result<bool, sqlx::Error> {
    let sub: Option<String> = sqlx::query_scalar("SELECT sub FROM accounts WHERE id = ?")
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(sub) = sub else { return Ok(false) };
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM account_tombstones WHERE sub_sha256 = ?")
        .bind(crate::identity::sha256_hex(&sub))
        .fetch_optional(&mut *conn)
        .await?;
    Ok(found.is_some())
}
