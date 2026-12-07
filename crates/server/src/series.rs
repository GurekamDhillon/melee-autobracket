//! Event series and check-in (the organiser page, `/admin/`).
//!
//! A series (`event_series`) is a template. [`tick`] runs every few seconds and:
//!
//! 1. makes the next event of every running (not paused) series that has none open (`signup`
//!    or `running`): right after the previous one ends, with signups open at once. Its start is
//!    the series' next start after now (and after the previous event's, `every` units on);
//! 2. announces "signups open" for each new event with check-in (series or organiser-made),
//!    and "check-in open" once its check-in opens (`checkin_mins` before `starts_at`), on the
//!    ladder's Discord posts when a webhook is configured (otherwise nothing is posted);
//! 3. at `starts_at`, closes check-in: entrants who did not check in are dropped, then the
//!    bracket is drawn; with fewer than two left the event is cancelled (so a series moves on).
//!
//! Events without check-in (`checkin_mins` NULL: the signed API's, and every event made before
//! series existed) are left alone: nothing here acts on them.

use std::time::Duration;

use bracket::Format;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use proto::Ruleset;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqliteConnection;

use crate::audit::{self, Actor};
use crate::db::begin_write;
use crate::lifecycle::{self, format_to_str, LifecycleError};
use crate::state::AppState;

/// How often [`run`] ticks.
pub const TICK: Duration = Duration::from_secs(10);
/// Check-in length when a series or event does not say.
pub const DEFAULT_CHECKIN_MINS: i64 = 30;
/// Longest check-in window, minutes (a day).
pub const MAX_CHECKIN_MINS: i64 = 1440;
/// Largest `every`.
pub const MAX_EVERY: i64 = 12;
/// Longest series name pattern.
pub const MAX_PATTERN_CHARS: usize = 60;

/// How often a series' events start.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Cadence {
    Daily,
    Weekly,
    Monthly,
}

impl Cadence {
    pub fn as_str(self) -> &'static str {
        match self {
            Cadence::Daily => "daily",
            Cadence::Weekly => "weekly",
            Cadence::Monthly => "monthly",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "daily" => Some(Cadence::Daily),
            "weekly" => Some(Cadence::Weekly),
            "monthly" => Some(Cadence::Monthly),
            _ => None,
        }
    }
}

/// When a series' events start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub cadence: Cadence,
    /// Every `every` days, weeks or months (1 to [`MAX_EVERY`]).
    pub every: i64,
    /// Weekly: 0 = Monday … 6 = Sunday.
    pub weekday: Option<i64>,
    /// Monthly: 1 to 28.
    pub monthday: Option<i64>,
    /// Minutes after local midnight, 0 to 1439.
    pub time_mins: i64,
    /// An IANA zone name (`Europe/London`).
    pub tz: String,
}

impl Rule {
    /// The field that is wrong, with what it must be.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=MAX_EVERY).contains(&self.every) {
            return Err(format!("every must be 1 to {MAX_EVERY}"));
        }
        if !(0..1440).contains(&self.time_mins) {
            return Err("time_mins must be 0 to 1439".into());
        }
        match self.cadence {
            Cadence::Weekly if !self.weekday.is_some_and(|d| (0..7).contains(&d)) => {
                return Err("weekday must be 0 (Monday) to 6".into())
            }
            Cadence::Monthly if !self.monthday.is_some_and(|d| (1..=28).contains(&d)) => {
                return Err("monthday must be 1 to 28".into())
            }
            _ => {}
        }
        if self.tz.len() > 64 || TimeZone::get(&self.tz).is_err() {
            return Err("tz must be an IANA time zone".into());
        }
        Ok(())
    }

    /// The first start strictly after `after`, and, when the series has a previous event that
    /// started at `prev`, at least `every - 1` units after it (so every 2 weeks skips one).
    /// `None` for an invalid rule.
    pub fn next_start(&self, after: i64, prev: Option<i64>) -> Option<i64> {
        let tz = TimeZone::get(&self.tz).ok()?;
        let mut from = after;
        if let Some(p) = prev {
            let z = Timestamp::from_second(p).ok()?.to_zoned(tz.clone());
            let n = self.every - 1;
            let span = match self.cadence {
                Cadence::Daily => Span::new().try_days(n).ok()?,
                Cadence::Weekly => Span::new().try_weeks(n).ok()?,
                Cadence::Monthly => Span::new().try_months(n).ok()?,
            };
            from = from.max(z.checked_add(span).ok()?.timestamp().as_second());
        }
        let mut day = Timestamp::from_second(from).ok()?.to_zoned(tz.clone()).date();
        let (h, m) = (i8::try_from(self.time_mins / 60).ok()?, i8::try_from(self.time_mins % 60).ok()?);
        for _ in 0..70 {
            let fits = match self.cadence {
                Cadence::Daily => true,
                Cadence::Weekly => {
                    Some(i64::from(day.weekday().to_monday_zero_offset())) == self.weekday
                }
                Cadence::Monthly => Some(i64::from(day.day())) == self.monthday,
            };
            if fits {
                let t = day.at(h, m, 0, 0).to_zoned(tz.clone()).ok()?.timestamp().as_second();
                if t > from {
                    return Some(t);
                }
            }
            day = day.tomorrow().ok()?;
        }
        None
    }
}

/// An event's name from a series pattern: `{n}` becomes `n`.
pub fn event_name(pattern: &str, n: i64) -> String {
    pattern.replace("{n}", &n.to_string())
}

/// Whether the ladder's Discord posts go anywhere (a webhook file is configured).
pub fn channel_configured(state: &AppState) -> bool {
    state.cfg.ladder.as_ref().is_some_and(|c| c.webhook_url_file.is_some())
}

/// Queues one announcement for event `id` when a channel is configured.
async fn announce(
    conn: &mut SqliteConnection,
    state: &AppState,
    id: i64,
    name: &str,
    what: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    let Some(cfg) = state.cfg.ladder.as_ref().filter(|_| channel_configured(state)) else {
        return Ok(());
    };
    // Staging test events never reach Discord.
    if crate::testdata::is_test_event(conn, id).await? {
        return Ok(());
    }
    let site = cfg.site.trim_end_matches('/');
    let name = crate::ladder::posts::escape_name(name);
    crate::ladder::posts::queue(conn, &format!("{name} · {what} · {site}/events/{id}"), now).await
}

/// The values a new event is made from.
pub struct NewEvent {
    pub name: String,
    pub format: Format,
    pub ruleset: Ruleset,
    pub starts_at: Option<i64>,
    pub description: Option<String>,
    pub series_id: Option<i64>,
    pub checkin_mins: Option<i64>,
}

/// Inserts an event open for sign-up and records it in the audit log; returns its id and
/// `created_at`. The caller has validated every field.
pub async fn insert_event(
    conn: &mut SqliteConnection,
    actor: &Actor,
    ev: &NewEvent,
    now: i64,
) -> Result<i64, sqlx::Error> {
    let ruleset_json = serde_json::to_string(&ev.ruleset).map_err(|e| sqlx::Error::Encode(Box::new(e)))?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO events (name, format, ruleset_json, state, created_at, starts_at, description,
                             series_id, checkin_mins)
         VALUES (?, ?, ?, 'signup', ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(&ev.name)
    .bind(format_to_str(ev.format))
    .bind(ruleset_json)
    .bind(now)
    .bind(ev.starts_at)
    .bind(&ev.description)
    .bind(ev.series_id)
    .bind(ev.checkin_mins)
    .fetch_one(&mut *conn)
    .await?;
    audit::record(
        conn,
        actor,
        "event.create",
        Some(&id.to_string()),
        Some(json!({"name": ev.name, "starts_at": ev.starts_at, "series": ev.series_id})),
    )
    .await?;
    Ok(id)
}

/// A series row as read here.
type SeriesRow = (String, String, Option<i64>, String, i64, Option<i64>, Option<i64>, i64, String, i64, Option<String>, i64);

/// Reads series `id`'s rule and template; `None` when there is no such series.
pub(crate) async fn load(conn: &mut SqliteConnection, id: i64) -> Result<Option<(Rule, SeriesTemplate)>, sqlx::Error> {
    let row: Option<SeriesRow> = sqlx::query_as(
        "SELECT name_pattern, format, best_of, cadence, every, weekday, monthday, time_mins, tz,
                checkin_mins, description, next_n
         FROM event_series WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|(pattern, format, best_of, cadence, every, weekday, monthday, time_mins, tz, checkin, description, next_n)| {
        Some((
            Rule { cadence: Cadence::parse(&cadence)?, every, weekday, monthday, time_mins, tz },
            SeriesTemplate {
                pattern,
                format: lifecycle::format_from_str(&format)?,
                best_of: best_of.and_then(|b| u8::try_from(b).ok()),
                checkin_mins: checkin,
                description,
                next_n,
            },
        ))
    }))
}

/// What each event of a series is made from, besides its start.
pub(crate) struct SeriesTemplate {
    pub pattern: String,
    pub format: Format,
    pub best_of: Option<u8>,
    pub checkin_mins: i64,
    pub description: Option<String>,
    pub next_n: i64,
}

/// Makes series `id`'s next event, inside `conn`'s write transaction, unless the series is
/// paused or already has an open event. Returns the new event's id.
pub(crate) async fn make_next(
    conn: &mut SqliteConnection,
    state: &AppState,
    id: i64,
    now: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM event_series s WHERE s.id = ? AND (s.paused_at IS NOT NULL OR EXISTS
            (SELECT 1 FROM events e WHERE e.series_id = s.id AND e.state IN ('signup', 'running')))",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    if open.is_some() {
        return Ok(None);
    }
    let Some((rule, t)) = load(conn, id).await? else { return Ok(None) };
    let prev: Option<i64> = sqlx::query_scalar("SELECT MAX(starts_at) FROM events WHERE series_id = ?")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    let Some(starts_at) = rule.next_start(now, prev) else {
        tracing::warn!(series = id, "series has no next start");
        return Ok(None);
    };
    let mut ruleset = crate::rules::current(conn, &state.cfg).await?;
    if let Some(b) = t.best_of {
        ruleset.best_of = b;
        if ruleset.validate().is_err() {
            ruleset = crate::rules::current(conn, &state.cfg).await?;
        }
    }
    let ev = NewEvent {
        name: event_name(&t.pattern, t.next_n),
        format: t.format,
        ruleset,
        starts_at: Some(starts_at),
        description: t.description,
        series_id: Some(id),
        checkin_mins: Some(t.checkin_mins),
    };
    let event = insert_event(conn, &Actor::System, &ev, now).await?;
    sqlx::query("UPDATE event_series SET next_n = next_n + 1 WHERE id = ?")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    tracing::info!(series = id, event, starts_at, "series event made");
    Ok(Some(event))
}

/// When check-in opens for an event starting at `starts_at` with a window of `mins`.
pub fn checkin_opens_at(starts_at: i64, mins: i64) -> i64 {
    starts_at.saturating_sub(mins.saturating_mul(60))
}

/// Drops every entrant of event `id` who has not checked in, and closes the gaps in the seeds
/// (sign-up order kept). The caller has checked the event is open for sign-up, in the same
/// transaction. Returns how many were dropped.
pub async fn drop_unchecked(conn: &mut SqliteConnection, id: i64) -> Result<u64, sqlx::Error> {
    let dropped = sqlx::query("DELETE FROM entrants WHERE event_id = ? AND checked_in_at IS NULL")
        .bind(id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if dropped > 0 {
        sqlx::query(
            "UPDATE entrants SET seed = (SELECT COUNT(*) FROM entrants o
                                         WHERE o.event_id = entrants.event_id AND o.seed < entrants.seed)
             WHERE event_id = ?",
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(dropped)
}

/// Closes check-in of event `id` when it has opened (the event has check-in and its window has
/// begun): the entrants who did not check in are dropped. Returns how many, `None` when there is
/// nothing to close (no check-in, not open yet, or not open for sign-up).
pub async fn close_checkin(state: &AppState, id: i64, actor: &Actor, now: i64) -> Result<Option<u64>, sqlx::Error> {
    let mut tx = begin_write(&state.db).await?;
    let row: Option<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT state, starts_at, checkin_mins FROM events WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(("signup", Some(starts_at), Some(mins))) = row.as_ref().map(|(s, a, m)| (s.as_str(), *a, *m)) else {
        return Ok(None);
    };
    if now < checkin_opens_at(starts_at, mins) {
        return Ok(None);
    }
    let dropped = drop_unchecked(&mut tx, id).await?;
    audit::record(&mut tx, actor, "event.checkin_close", Some(&id.to_string()), Some(json!({"dropped": dropped}))).await?;
    tx.commit().await?;
    tracing::info!(event = id, dropped, "check-in closed");
    Ok(Some(dropped))
}

/// Cancels event `id` while it is open for sign-up. Returns whether it was.
pub async fn cancel_on(conn: &mut SqliteConnection, actor: &Actor, id: i64) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("UPDATE events SET state = 'cancelled' WHERE id = ? AND state = 'signup'")
        .bind(id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if done > 0 {
        audit::record(conn, actor, "event.cancel", Some(&id.to_string()), None).await?;
    }
    Ok(done > 0)
}

/// Closes check-in and draws the bracket of an event whose start has come; cancels it when
/// fewer than two entrants are left.
async fn start_due(state: &AppState, id: i64, now: i64) -> Result<(), LifecycleError> {
    close_checkin(state, id, &Actor::System, now).await?;
    match lifecycle::start_event(state, id).await {
        Ok(()) => {
            let mut conn = state.db.acquire().await?;
            audit::record(&mut conn, &Actor::System, "event.start", Some(&id.to_string()), None).await?;
            Ok(())
        }
        Err(LifecycleError::TooFewEntrants) => {
            let mut tx = begin_write(&state.db).await?;
            cancel_on(&mut tx, &Actor::System, id).await?;
            tx.commit().await?;
            tracing::info!(event = id, "too few checked in: event cancelled");
            Ok(())
        }
        Err(LifecycleError::AlreadyStarted) => Ok(()),
        Err(e) => Err(e),
    }
}

/// One pass of the series and check-in work (module docs), as of `now`.
pub async fn tick(state: &AppState, now: i64) -> Result<(), LifecycleError> {
    // 1. the next event of every series without an open one
    let due: Vec<i64> = sqlx::query_scalar(
        "SELECT s.id FROM event_series s WHERE s.paused_at IS NULL AND NOT EXISTS
            (SELECT 1 FROM events e WHERE e.series_id = s.id AND e.state IN ('signup', 'running'))
         ORDER BY s.id",
    )
    .fetch_all(&state.db)
    .await?;
    for id in due {
        let mut tx = begin_write(&state.db).await?;
        make_next(&mut tx, state, id, now).await?;
        tx.commit().await?;
    }

    // 2. announcements: signups open, then check-in open
    let fresh: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, name FROM events
         WHERE checkin_mins IS NOT NULL AND state = 'signup' AND signup_posted_at IS NULL ORDER BY id",
    )
    .fetch_all(&state.db)
    .await?;
    for (id, name) in fresh {
        let mut tx = begin_write(&state.db).await?;
        let mine = sqlx::query("UPDATE events SET signup_posted_at = ? WHERE id = ? AND signup_posted_at IS NULL")
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if mine > 0 {
            announce(&mut tx, state, id, &name, "Signups open", now).await?;
        }
        tx.commit().await?;
    }
    let opening: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT id, name, starts_at FROM events
         WHERE checkin_mins IS NOT NULL AND state = 'signup' AND checkin_posted_at IS NULL
           AND starts_at IS NOT NULL AND starts_at - checkin_mins * 60 <= ? ORDER BY id",
    )
    .bind(now)
    .fetch_all(&state.db)
    .await?;
    for (id, name, starts_at) in opening {
        let mut tx = begin_write(&state.db).await?;
        let mine = sqlx::query("UPDATE events SET checkin_posted_at = ? WHERE id = ? AND checkin_posted_at IS NULL")
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        // A start already past: check-in is over, so nothing to announce.
        if mine > 0 && starts_at > now {
            announce(&mut tx, state, id, &name, "Check-in open", now).await?;
        }
        tx.commit().await?;
    }

    // 3. starts that have come
    let starting: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM events WHERE checkin_mins IS NOT NULL AND state = 'signup'
           AND starts_at IS NOT NULL AND starts_at <= ? ORDER BY id",
    )
    .bind(now)
    .fetch_all(&state.db)
    .await?;
    for id in starting {
        start_due(state, id, now).await?;
    }
    Ok(())
}

/// Runs [`tick`] every [`TICK`].
pub async fn run(state: AppState) {
    let mut every = tokio::time::interval(TICK);
    loop {
        every.tick().await;
        if let Err(e) = tick(&state, crate::db::now_unix()).await {
            tracing::warn!(error = %crate::logging::detail(&e), "series tick failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(cadence: Cadence, every: i64, weekday: Option<i64>, monthday: Option<i64>, time: i64, tz: &str) -> Rule {
        Rule { cadence, every, weekday, monthday, time_mins: time, tz: tz.into() }
    }

    fn at(s: &str) -> i64 {
        s.parse::<jiff::Zoned>().unwrap().timestamp().as_second()
    }

    #[test]
    fn weekly_in_a_zone_follows_daylight_saving() {
        // Thursdays 19:30 in London.
        let r = rule(Cadence::Weekly, 1, Some(3), None, 19 * 60 + 30, "Europe/London");
        r.validate().unwrap();
        // Monday 2026-03-23 (GMT) → Thursday 26th 19:30 GMT.
        let a = r.next_start(at("2026-03-23T12:00[Europe/London]"), None).unwrap();
        assert_eq!(a, at("2026-03-26T19:30[Europe/London]"));
        // The next one is after the clocks change: 19:30 BST, 18:30 UTC.
        let b = r.next_start(a, Some(a)).unwrap();
        assert_eq!(b, at("2026-04-02T19:30[Europe/London]"));
        assert_eq!(b - a, 7 * 86_400 - 3600);
    }

    #[test]
    fn every_two_weeks_skips_one() {
        let r = rule(Cadence::Weekly, 2, Some(0), None, 20 * 60, "UTC");
        let first = at("2026-01-05T20:00[UTC]"); // a Monday
        // The previous event ended the same night: the next is two weeks on.
        let next = r.next_start(first + 3 * 3600, Some(first)).unwrap();
        assert_eq!(next, at("2026-01-19T20:00[UTC]"));
    }

    #[test]
    fn daily_and_monthly() {
        let d = rule(Cadence::Daily, 1, None, None, 18 * 60, "UTC");
        assert_eq!(d.next_start(at("2026-01-05T18:00[UTC]"), None), Some(at("2026-01-06T18:00[UTC]")));
        assert_eq!(d.next_start(at("2026-01-05T17:59[UTC]"), None), Some(at("2026-01-05T18:00[UTC]")));
        let m = rule(Cadence::Monthly, 1, None, Some(15), 12 * 60, "America/New_York");
        assert_eq!(
            m.next_start(at("2026-01-20T00:00[UTC]"), None),
            Some(at("2026-02-15T12:00[America/New_York]"))
        );
        let m2 = rule(Cadence::Monthly, 2, None, Some(15), 12 * 60, "UTC");
        let jan = at("2026-01-15T12:00[UTC]");
        assert_eq!(m2.next_start(jan + 3600, Some(jan)), Some(at("2026-03-15T12:00[UTC]")));
    }

    #[test]
    fn validate_names_the_field() {
        let ok = rule(Cadence::Weekly, 1, Some(6), None, 0, "Asia/Tokyo");
        assert!(ok.validate().is_ok());
        let bad = [
            (rule(Cadence::Weekly, 1, None, None, 0, "UTC"), "weekday"),
            (rule(Cadence::Weekly, 1, Some(7), None, 0, "UTC"), "weekday"),
            (rule(Cadence::Monthly, 1, None, Some(29), 0, "UTC"), "monthday"),
            (rule(Cadence::Daily, 0, None, None, 0, "UTC"), "every"),
            (rule(Cadence::Daily, 1, None, None, 1440, "UTC"), "time_mins"),
            (rule(Cadence::Daily, 1, None, None, 0, "Mars/Olympus"), "tz"),
        ];
        for (r, field) in bad {
            let e = r.validate().unwrap_err();
            assert!(e.starts_with(field), "{e}");
        }
    }

    #[test]
    fn names_count_up() {
        assert_eq!(event_name("Weekly #{n}", 12), "Weekly #12");
        assert_eq!(event_name("Friday", 3), "Friday");
    }
}
