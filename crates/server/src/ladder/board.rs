//! The season's leaderboard in two queries, however many players it has: every rated player's
//! rating row and name (ranked here), then the last ten rated sets of the players shown.

use std::sync::LazyLock;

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
    /// Those sets' results as `W` and `L`, oldest first (the newest last).
    pub form: String,
    /// The rating before the oldest of those sets, then after each, oldest first.
    pub trend: Vec<f64>,
    /// The rating change from the player's last rated set this season.
    pub delta: Option<f64>,
    /// `[character, costume]` the player played most this season (external id), once any game
    /// counted.
    pub main: Option<[i64; 2]>,
    /// The best event finish this season in the top 3 (`finish::Finish::to_json`), or null.
    pub best_finish: Option<serde_json::Value>,
    /// The card's full foil (`finish::achievement`).
    pub achievement: bool,
    /// Whether the player's season card has its own page (`/cards/view/player/..`): false for an
    /// anonymised player, whose card page is a 404.
    pub card: bool,
    /// When the player's rating last changed (unix seconds): their last rated set this season.
    pub rated_at: i64,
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
                form: String::new(),
                trend: Vec::new(),
                delta: None,
                main: None,
                best_finish: None,
                achievement: false,
                card: true,
                rated_at: at,
            }
        })
        .collect();
    // A removed user is "player {id}" here too, as on every public page.
    let ids: Vec<i64> = rows.iter().map(|r| r.account_id).collect();
    let hidden = crate::anonymise::anonymised_among(conn, &ids).await?;
    for r in rows.iter_mut().filter(|r| hidden.contains(&r.account_id)) {
        r.name = format!("player {}", r.account_id);
        r.card = false;
    }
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

/// Newton steps for the square root in [`RANK_SQL`] (SQLite here is built without `sqrt`).
/// From `max(x, 1)`, which is never below the root, twelve steps reach full precision for
/// every `x` an idle rating can produce (about 0.003 to well past 1000).
const NEWTON_STEPS: usize = 12;

/// [`rank`]'s query. `c0` puts each rating's idle variance `x = φ² + periods·σ²` beside its row
/// (`glicko::idle`, in the same order of operations); `c1..` refine `y` to `√x`; the last step
/// gives the conservative value `v = rating − 2·rd'`, where `rd' = min(√x·SCALE, max_rd)` for
/// an idle rating and the stored `rd` otherwise. Then it counts the players ahead.
/// Binds: provisional sets, now, SCALE, seconds per period, max_rd, season, account.
static RANK_SQL: LazyLock<String> = LazyLock::new(|| {
    let mut sql = String::from(
        "WITH c0 AS (
             SELECT account_id, sets < ?1 AS p, rating, rd, ?2 - rated_at > 0 AS idle,
                    (rd / ?3) * (rd / ?3) + (CAST(?2 - rated_at AS REAL) / ?4) * vol * vol AS x,
                    max((rd / ?3) * (rd / ?3) + (CAST(?2 - rated_at AS REAL) / ?4) * vol * vol, 1.0) AS y
             FROM ladder_ratings WHERE season_id = ?6)",
    );
    for i in 1..=NEWTON_STEPS {
        sql.push_str(&format!(
            ", c{i} AS (SELECT account_id, p, rating, rd, idle, x, (y + x / y) / 2.0 AS y FROM c{})",
            i - 1
        ));
    }
    sql.push_str(&format!(
        ", c AS (SELECT account_id, p,
                 rating - 2.0 * (CASE WHEN idle THEN min(y * ?3, ?5) ELSE rd END) AS v FROM c{NEWTON_STEPS})
         SELECT 1 + (SELECT COUNT(*) FROM c o
                     WHERE o.p < m.p
                        OR (o.p = m.p AND (o.v > m.v OR (o.v = m.v AND o.account_id < m.account_id))))
         FROM c m WHERE m.account_id = ?7"
    ));
    sql
});

/// `account`'s place on the season's board, if rated: one query that counts the players ahead
/// in SQLite, no rows loaded. It orders as [`ranked`] does: established before provisional,
/// then conservative rating (`rating − 2·rd`, idle periods applied) descending, then account
/// id. Players with the same rating row tie exactly, as on the board.
pub async fn rank(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    season: i64,
    now: i64,
    account: i64,
) -> Result<Option<usize>, sqlx::Error> {
    let rank: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(RANK_SQL.as_str()))
        .bind(cfg.provisional_sets)
        .bind(now)
        .bind(bracket::glicko::SCALE)
        .bind(cfg.period_days * 86_400.0)
        .bind(cfg.glicko().max_rd)
        .bind(season)
        .bind(account)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(rank.map(|r| r as usize))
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
        r.form = sets.iter().rev().map(|s| if s.2 == Some(r.account_id) { 'W' } else { 'L' }).collect();
        r.trend = sets.iter().rev().map(|s| s.1).collect();
        if let Some(oldest) = sets.last() {
            r.trend.insert(0, oldest.0);
        }
        r.delta = sets.first().map(|s| s.1 - s.0);
    }
    Ok(Board { total, rows })
}
