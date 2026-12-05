//! Recaps: a short run of cards per player for a finished set, linked by a public share id.
//! Cards hold account ids; names are resolved when a page is rendered.

use std::collections::HashMap;

use rand::RngCore;
use sqlx::SqliteConnection;

mod cards;
pub mod worker;

pub use cards::Card;

#[derive(Debug, Clone, PartialEq)]
pub struct Recap {
    pub share_id: String,
    pub version: i64,
    pub viewer: i64,
    pub cards: Vec<Card>,
}

fn new_share_id() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// Builds (or rebuilds) both players' recaps of a finished set. A rebuild keeps the share id
/// and raises the version.
pub async fn build_set_recaps(
    conn: &mut SqliteConnection,
    set_id: i64,
    now: i64,
) -> Result<(), sqlx::Error> {
    let players: Option<(i64, i64)> =
        sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
            .bind(set_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((a, b)) = players else { return Ok(()) };
    for viewer in [a, b] {
        let Some(cards) = cards::set_cards(conn, set_id, viewer).await? else { continue };
        let json = serde_json::to_string(&cards).expect("cards serialise");
        sqlx::query(
            "INSERT INTO recaps (share_id, scope, subject_id, account_id, version, cards_json,
                                 created_at, updated_at)
             VALUES (?, 'set', ?, ?, 1, ?, ?, ?)
             ON CONFLICT (scope, subject_id, account_id) DO UPDATE SET
                 version = version + 1, cards_json = excluded.cards_json,
                 updated_at = excluded.updated_at",
        )
        .bind(new_share_id())
        .bind(set_id)
        .bind(viewer)
        .bind(json)
        .bind(now)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

pub async fn load(conn: &mut SqliteConnection, share_id: &str) -> Result<Option<Recap>, sqlx::Error> {
    let row: Option<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT share_id, version, account_id, cards_json FROM recaps WHERE share_id = ?",
    )
    .bind(share_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|(share_id, version, viewer, json)| {
        serde_json::from_str(&json).ok().map(|cards| Recap { share_id, version, viewer, cards })
    }))
}

/// Display names for account ids.
pub async fn names(
    conn: &mut SqliteConnection,
    ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let mut out = HashMap::new();
    for &id in ids {
        out.insert(id, crate::ladder::display_name(conn, id).await?);
    }
    Ok(out)
}
