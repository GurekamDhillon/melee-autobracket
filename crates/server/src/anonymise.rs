//! Anonymising a removed Zitadel user (filled by the Zitadel hooks task).

use std::collections::HashSet;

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

/// Which of `ids` are anonymised ([`is_anonymised`]), in two queries whatever their number.
pub async fn anonymised_among(conn: &mut SqliteConnection, ids: &[i64]) -> Result<HashSet<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let ids = serde_json::to_string(ids).expect("ids serialise");
    let subs: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, sub FROM accounts WHERE id IN (SELECT value FROM json_each(?))")
            .bind(ids)
            .fetch_all(&mut *conn)
            .await?;
    let hashes: Vec<(i64, String)> =
        subs.into_iter().map(|(id, sub)| (id, crate::identity::sha256_hex(&sub))).collect();
    let all = serde_json::to_string(&hashes.iter().map(|h| &h.1).collect::<Vec<_>>()).expect("hashes serialise");
    let found: HashSet<String> = sqlx::query_scalar(
        "SELECT sub_sha256 FROM account_tombstones WHERE sub_sha256 IN (SELECT value FROM json_each(?))",
    )
    .bind(all)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    Ok(hashes.into_iter().filter(|(_, h)| found.contains(h)).map(|(id, _)| id).collect())
}
