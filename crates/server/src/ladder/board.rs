//! The season's leaderboard in two queries, however many players it has: every rated player's
//! rating row and name (ranked here), then the last ten rated sets of the players shown.

use serde::Serialize;
use sqlx::SqliteConnection;

use super::{rating, LadderConfig};

/// The most rows a board shows (the viewer's own row comes on top of these).
pub const PAGE: usize = 200;

/// One player on the board.
#[derive(Serialize, Debug, Clone)]
pub struct Row {
    pub account_id: i64,
    pub name: String,
    /// 1 for the top: established players first, each group by conservative rating.
    pub rank: usize,
    pub rating: f64,
    pub rd: f64,
    pub wins: i64,
    pub losses: i64,
    pub provisional: bool,
    /// `[wins, losses]` over the player's last ten rated sets this season.
    pub last10: [i64; 2],
    /// The rating before the oldest of those sets, then after each, oldest first.
    pub trend: Vec<f64>,
    /// The rating change from the player's last rated set this season.
    pub delta: Option<f64>,
}

/// The shown rows and how many players the season has.
#[derive(Debug)]
pub struct Board {
    pub total: usize,
    pub rows: Vec<Row>,
}

/// Every rated player of `season`, ranked: one query.
async fn ranked(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    season: i64,
    now: i64,
) -> Result<Vec<Row>, sqlx::Error> {
    type Rated = (i64, f64, f64, f64, i64, i64, i64, i64, Option<String>);
    let rated: Vec<Rated> = sqlx::query_as(concat!(
        "SELECT r.account_id, r.rating, r.rd, r.vol, r.sets, r.wins, r.losses, r.rated_at, ",
        name_sql!(),
        " FROM ladder_ratings r LEFT JOIN accounts a ON a.id = r.account_id WHERE r.season_id = ?"
    ))
    .bind(season)
    .fetch_all(&mut *conn)
    .await?;
    let mut rows: Vec<Row> = rated
        .into_iter()
        .map(|(id, r, rd, vol, sets, wins, losses, at, name)| {
            let c = rating::from_row(cfg, (r, rd, vol, sets, wins, losses, at), now);
            Row {
                account_id: id,
                name: name.unwrap_or_else(|| format!("player {id}")),
                rank: 0,
                rating: c.rating.rating,
                rd: c.rating.rd,
                wins: c.wins,
                losses: c.losses,
                provisional: c.provisional(cfg),
                last10: [0, 0],
                trend: Vec::new(),
                delta: None,
            }
        })
        .collect();
    rows.sort_by(|x, y| {
        x.provisional
            .cmp(&y.provisional)
            .then((y.rating - 2.0 * y.rd).total_cmp(&(x.rating - 2.0 * x.rd)))
            .then(x.account_id.cmp(&y.account_id))
    });
    for (i, r) in rows.iter_mut().enumerate() {
        r.rank = i + 1;
    }
    Ok(rows)
}

/// `account`'s place on the season's board, if rated.
pub async fn rank(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    season: i64,
    now: i64,
    account: i64,
) -> Result<Option<usize>, sqlx::Error> {
    Ok(ranked(conn, cfg, season, now).await?.iter().find(|r| r.account_id == account).map(|r| r.rank))
}

/// The top [`PAGE`] players of `season`, plus `me`'s row when it ranks lower, each with their
/// last ten sets: two queries.
pub async fn page(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    season: i64,
    now: i64,
    me: Option<i64>,
) -> Result<Board, sqlx::Error> {
    let all = ranked(conn, cfg, season, now).await?;
    let total = all.len();
    let mut rows: Vec<Row> = Vec::with_capacity(PAGE.min(total) + 1);
    for r in all {
        if r.rank <= PAGE || Some(r.account_id) == me {
            rows.push(r);
        }
    }
    let ids = serde_json::to_string(&rows.iter().map(|r| r.account_id).collect::<Vec<_>>())
        .expect("ids serialise");
    // Newest first per player: (account, before, after, set winner).
    let recent: Vec<(i64, f64, f64, Option<i64>)> = sqlx::query_as(
        "SELECT account_id, rating_before, rating_after, winner FROM (
             SELECT h.account_id, h.rating_before, h.rating_after, s.winner,
                    ROW_NUMBER() OVER (PARTITION BY h.account_id ORDER BY h.id DESC) AS n
             FROM ladder_rating_history h JOIN ladder_sets s ON s.id = h.set_id
             WHERE h.season_id = ? AND h.account_id IN (SELECT value FROM json_each(?)))
         WHERE n <= 10 ORDER BY account_id, n",
    )
    .bind(season)
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut by_id: std::collections::HashMap<i64, Vec<(f64, f64, Option<i64>)>> = std::collections::HashMap::new();
    for (id, before, after, winner) in recent {
        by_id.entry(id).or_default().push((before, after, winner));
    }
    for r in &mut rows {
        let Some(sets) = by_id.get(&r.account_id) else { continue };
        let won = sets.iter().filter(|s| s.2 == Some(r.account_id)).count() as i64;
        r.last10 = [won, sets.len() as i64 - won];
        r.trend = sets.iter().rev().map(|s| s.1).collect();
        if let Some(oldest) = sets.last() {
            r.trend.insert(0, oldest.0);
        }
        r.delta = sets.first().map(|s| s.1 - s.0);
    }
    Ok(Board { total, rows })
}
