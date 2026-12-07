//! Ratings: Glicko-2 per season, one outcome per set, deviation growing per idle period.

use bracket::glicko::{self, Outcome, Rating};
use sqlx::SqliteConnection;

use super::LadderConfig;

/// An account's rating in a season as of `now` (idle periods applied), with its set count.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Current {
    pub rating: Rating,
    pub sets: i64,
    pub wins: i64,
    pub losses: i64,
}

impl Current {
    pub fn provisional(&self, cfg: &LadderConfig) -> bool {
        self.sets < cfg.provisional_sets
    }
}

pub async fn current(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    account: i64,
    season: i64,
    now: i64,
) -> Result<Current, sqlx::Error> {
    let row: Option<(f64, f64, f64, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT rating, rd, vol, sets, wins, losses, rated_at FROM ladder_ratings
         WHERE account_id = ? AND season_id = ?",
    )
    .bind(account)
    .bind(season)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match row {
        None => Current {
            rating: cfg.glicko().initial(),
            sets: 0,
            wins: 0,
            losses: 0,
        },
        Some(row) => from_row(cfg, row, now),
    })
}

/// A `ladder_ratings` row `(rating, rd, vol, sets, wins, losses, rated_at)` as of `now`, its
/// idle periods applied.
pub fn from_row(cfg: &LadderConfig, row: (f64, f64, f64, i64, i64, i64, i64), now: i64) -> Current {
    let (rating, rd, vol, sets, wins, losses, rated_at) = row;
    let periods = (now - rated_at).max(0) as f64 / (cfg.period_days * 86_400.0);
    Current {
        rating: glicko::idle(Rating { rating, rd, vol }, periods, &cfg.glicko()),
        sets,
        wins,
        losses,
    }
}

/// Ends set `set_id` with side a (`a_won`) or b as the winner, rates both players and queues
/// the result post. Run inside the write transaction that counted the deciding game.
pub(crate) async fn finish_set(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    set_id: i64,
    a_won: bool,
    now: i64,
) -> Result<(), sqlx::Error> {
    let (season, a, b, wa, wb): (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT season_id, a, b, wins_a, wins_b FROM ladder_sets WHERE id = ?",
    )
    .bind(set_id)
    .fetch_one(&mut *conn)
    .await?;
    let (winner, loser) = if a_won { (a, b) } else { (b, a) };
    sqlx::query(
        "UPDATE ladder_sets SET state = 'done', winner = ?, ended_at = ?, reason = 'played'
         WHERE id = ?",
    )
    .bind(winner)
    .bind(now)
    .bind(set_id)
    .execute(&mut *conn)
    .await?;
    let cw = current(conn, cfg, winner, season, now).await?;
    let cl = current(conn, cfg, loser, season, now).await?;
    let params = cfg.glicko();
    let nw = glicko::update(cw.rating, &[Outcome { opponent: cl.rating, score: 1.0 }], &params);
    let nl = glicko::update(cl.rating, &[Outcome { opponent: cw.rating, score: 0.0 }], &params);
    for (acc, before, after, won) in [(winner, cw, nw, 1i64), (loser, cl, nl, 0i64)] {
        sqlx::query(
            "INSERT INTO ladder_ratings
                 (account_id, season_id, rating, rd, vol, sets, wins, losses, rated_at)
             VALUES (?, ?, ?, ?, ?, 1, ?, ?, ?)
             ON CONFLICT (account_id, season_id) DO UPDATE SET
                 rating = excluded.rating, rd = excluded.rd, vol = excluded.vol,
                 sets = sets + 1, wins = wins + excluded.wins, losses = losses + excluded.losses,
                 rated_at = excluded.rated_at",
        )
        .bind(acc)
        .bind(season)
        .bind(after.rating)
        .bind(after.rd)
        .bind(after.vol)
        .bind(won)
        .bind(1 - won)
        .bind(now)
        .execute(&mut *conn)
        .await?;
        sqlx::query(
            "INSERT INTO ladder_rating_history
                 (account_id, season_id, set_id, rating_before, rd_before, rating_after, rd_after, at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(acc)
        .bind(season)
        .bind(set_id)
        .bind(before.rating.rating)
        .bind(before.rating.rd)
        .bind(after.rating)
        .bind(after.rd)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    // Recaps are rebuildable (the win% worker rebuilds them), so a failure here must not undo
    // the rating or the post: run the builder in a savepoint and roll just that back.
    sqlx::query("SAVEPOINT recaps").execute(&mut *conn).await?;
    match crate::recap::build_set_recaps(conn, set_id, now).await {
        Ok(()) => {
            sqlx::query("RELEASE recaps").execute(&mut *conn).await?;
        }
        Err(e) => {
            tracing::warn!(set_id, error = %e, "building set recaps failed; rating continues");
            sqlx::query("ROLLBACK TO recaps").execute(&mut *conn).await?;
            sqlx::query("RELEASE recaps").execute(&mut *conn).await?;
        }
    }
    let wname = super::posts::escape_name(&super::display_name(conn, winner).await?);
    let lname = super::posts::escape_name(&super::display_name(conn, loser).await?);
    let (ws, ls) = if a_won { (wa, wb) } else { (wb, wa) };
    // Copy-rule exception, allow-listed on purpose: this Discord result post is a sentence and
    // awaits the owner's approval (open question in the site-copy ledger). It is outside the
    // page copy guard (tests/common/copy_rule.rs scans served pages only); change it only with
    // the owner's OK.
    let body = format!(
        "{wname} beat {lname} {ws}-{ls} ({:+.0} / {:+.0}). {}/ladder/sets/{set_id}",
        nw.rating - cw.rating.rating,
        nl.rating - cl.rating.rating,
        cfg.site
    );
    super::posts::queue_for_set(conn, set_id, &body, now).await?;
    Ok(())
}
