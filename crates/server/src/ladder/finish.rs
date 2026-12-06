//! What a ladder player's trading card wears besides its rank frame: their best event finish
//! this season (the medal) and whether the card earns the full holographic foil (the
//! achievement). Events are the site's brackets; a ladder account reaches its bracket results
//! through the player it owns (`players.account_id`).

use std::collections::HashMap;

use serde_json::{json, Value};
use sqlx::{SqliteConnection, SqlitePool};

use super::{board, LadderConfig};
use crate::results::{load_complete_since, placings};
use crate::routes::ApiError;

/// The worst place that wins a medal (gold, silver, bronze).
pub const MEDAL_PLACES: u32 = 3;

/// A best event finish: the place (1..=[`MEDAL_PLACES`]) and the event.
#[derive(Clone, Debug, PartialEq)]
pub struct Finish {
    pub place: u32,
    pub event_id: i64,
    pub event: String,
}

impl Finish {
    /// `{"place", "event_id", "event"}` for the card's medal.
    pub fn to_json(&self) -> Value {
        json!({"place": self.place, "event_id": self.event_id, "event": self.event})
    }
}

/// The card's full holographic foil, kept rare: only for a season champion (rank 1 when the
/// last season ended; the title stays on the card through the season after) or for anyone who
/// won an event this season. Every other card keeps the plain sheen. The one place the rule
/// lives; the site only reads the `achievement` flag.
pub fn achievement(best: Option<&Finish>, season_champion: bool) -> bool {
    season_champion || best.is_some_and(|f| f.place == 1)
}

/// Best event finishes this season (complete events that started, else were created, at or
/// after the season's start), top [`MEDAL_PLACES`] only, by account: the best place, then the
/// newest event. An entrant counts for the account that owns its player (never by name).
pub async fn season_finishes(
    db: &SqlitePool,
    conn: &mut SqliteConnection,
    season: i64,
) -> Result<HashMap<i64, Finish>, ApiError> {
    let (started, ended): (i64, Option<i64>) =
        sqlx::query_as("SELECT started_at, ended_at FROM ladder_seasons WHERE id = ?")
            .bind(season)
            .fetch_one(&mut *conn)
            .await?;
    let mut best: HashMap<i64, Finish> = HashMap::new();
    // Newest first, so on an equal place the newest event stays.
    for ev in load_complete_since(db, started).await? {
        // An ended season counts only the events that started before it ended.
        if ended.is_some_and(|end| ev.summary.starts_at.unwrap_or(ev.summary.created_at) > end) {
            continue;
        }
        for p in placings(&ev) {
            if p.place > MEDAL_PLACES {
                continue;
            }
            let Some(account) = p.account_id else { continue };
            let better = best.get(&account).is_none_or(|b| p.place < b.place);
            if better {
                best.insert(
                    account,
                    Finish { place: p.place, event_id: ev.summary.id, event: ev.summary.name.clone() },
                );
            }
        }
    }
    Ok(best)
}

/// The account ranked 1 on the board when the latest ended season closed, if any.
pub async fn last_champion(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
) -> Result<Option<i64>, sqlx::Error> {
    champion_before(conn, cfg, i64::MAX).await
}

/// The account ranked 1 when the latest season before `season` (by id) that has ended closed:
/// the champion whose title a card of `season` carries ([`achievement`]).
pub async fn champion_before(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    season: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let last: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, ended_at FROM ladder_seasons WHERE ended_at IS NOT NULL AND id < ? ORDER BY id DESC LIMIT 1",
    )
    .bind(season)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((season, ended)) = last else { return Ok(None) };
    let ids: Vec<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_ratings WHERE season_id = ?")
        .bind(season)
        .fetch_all(&mut *conn)
        .await?;
    for id in ids {
        if board::rank(conn, cfg, season, ended, id).await? == Some(1) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(place: u32) -> Finish {
        Finish { place, event_id: 1, event: "E".into() }
    }

    #[test]
    fn foil_only_for_an_event_win_or_the_champion() {
        assert!(!achievement(None, false));
        assert!(!achievement(Some(&f(2)), false));
        assert!(!achievement(Some(&f(3)), false));
        assert!(achievement(Some(&f(1)), false));
        assert!(achievement(None, true));
    }
}
