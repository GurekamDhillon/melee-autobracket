//! Staging test data: "seed test data" fills a site with clearly marked fake rows an organiser
//! can click through (events in every state, series of each cadence, players, ladder disputes,
//! review items, reports, a disabled account), and "remove test data" deletes exactly them.
//!
//! Every row made here is recorded in `test_data` (kind, id). Rows that hang off them are found
//! from those: an event's entrants, sets and games; a test series' later events; a ladder set
//! between test accounts and its games, uploads and reports; a test account's links, keys and
//! ratings. Nothing else is touched: no real account, no real season. The ladder sets go in a
//! "Test season" that is already over, so the open season's standings never see them, and no
//! Discord post is queued for a test event or a test ladder set.

use proto::Ruleset;
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use crate::audit::{self, Actor};
use crate::db::begin_write;
use crate::routes::ApiError;
use crate::series::{self, NewEvent};
use crate::state::AppState;
use bracket::Format;

/// The tags of the test players: "Test 01" and on. 01 to 12 have accounts (01 to 10 a
/// connect code, 01 to 08 an install key, 12 disabled); 13 and 14 are game-client players
/// without an account.
const ACCOUNTS: u32 = 12;
const CLIENT_ONLY: [u32; 2] = [13, 14];

/// The test accounts, as a subquery.
const TEST_ACCOUNTS: &str = "SELECT id FROM test_data WHERE kind = 'account'";

fn tag(n: u32) -> String {
    format!("Test {n:02}")
}

fn random_hex() -> String {
    let mut b = [0u8; 32];
    OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

async fn mark(conn: &mut SqliteConnection, kind: &str, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT OR IGNORE INTO test_data (kind, id) VALUES (?, ?)")
        .bind(kind)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Whether any test data is on the site.
pub async fn present(conn: &mut SqliteConnection) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM test_data").fetch_one(conn).await? > 0)
}

/// Whether event `id` is test data (made by the seed, or by a test series).
pub async fn is_test_event(conn: &mut SqliteConnection, id: i64) -> Result<bool, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM events e WHERE e.id = ?1 AND (
             e.id IN (SELECT id FROM test_data WHERE kind = 'event')
             OR e.series_id IN (SELECT id FROM test_data WHERE kind = 'series'))",
    )
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(n > 0)
}

/// The SQL test of a ladder set (alias `s`) being test data: made by the seed, or between test
/// accounts. A macro, so other modules can `concat!` it into constant SQL.
macro_rules! test_set_sql {
    () => {
        "(s.id IN (SELECT id FROM test_data WHERE kind = 'ladder_set')
          OR s.a IN (SELECT id FROM test_data WHERE kind = 'account')
          OR s.b IN (SELECT id FROM test_data WHERE kind = 'account'))"
    };
}
pub(crate) use test_set_sql;

/// [`test_set_sql!`] as a constant.
pub(crate) const TEST_SET_SQL: &str = test_set_sql!();

/// Whether ladder set `id` is test data (made by the seed, or between test accounts).
pub async fn is_test_ladder_set(conn: &mut SqliteConnection, id: i64) -> Result<bool, sqlx::Error> {
    let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM ladder_sets s WHERE s.id = ?1 AND {TEST_SET_SQL}"
    )))
    .bind(id)
    .fetch_one(conn)
    .await?;
    Ok(n > 0)
}

/// What a seed or a removal did, by kind.
fn counts(accounts: i64, players: i64, events: i64, series: i64, ladder_sets: i64) -> Value {
    json!({
        "accounts": accounts, "players": players, "events": events,
        "series": series, "ladder_sets": ladder_sets,
    })
}

/// A ruleset for a test event: the site's with best of `best_of`.
fn with_best_of(mut r: Ruleset, best_of: u8) -> Ruleset {
    r.best_of = best_of;
    r.best_of_finals = r.best_of_finals.max(best_of);
    r
}

/// Seeds the test data (module docs). 409 when some is already there (remove it first).
/// Returns the counts made.
pub async fn seed(state: &AppState, actor: &Actor, now: i64) -> Result<Value, ApiError> {
    if !state.cfg.allow_test_data {
        return Err(ApiError::coded(axum::http::StatusCode::FORBIDDEN, "test_data_off", "test data is off on this server"));
    }
    let mut tx = begin_write(&state.db).await?;
    if present(&mut tx).await? {
        return Err(ApiError::new(axum::http::StatusCode::CONFLICT, "test data is already seeded"));
    }

    // Accounts and their players.
    let mut account = Vec::new();
    let mut key_of = Vec::new();
    for n in 1..=ACCOUNTS {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO accounts (sub, created_at, last_seen_at, disabled_at) VALUES (?, ?, ?, ?) RETURNING id",
        )
        .bind(format!("test:{}:{n}", random_hex()))
        .bind(now)
        .bind(now - i64::from(n) * 3600)
        .bind((n == ACCOUNTS).then_some(now))
        .fetch_one(&mut *tx)
        .await?;
        mark(&mut tx, "account", id).await?;
        let key = random_hex();
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, ?, ?)")
            .bind(&key)
            .bind(tag(n))
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        account.push(id);
        key_of.push(key);
    }
    let mut players = 0;
    for n in CLIENT_ONLY {
        let key = random_hex();
        let rowid: i64 = sqlx::query_scalar(
            "INSERT INTO players (key, tag, created_at) VALUES (?, ?, ?) RETURNING rowid",
        )
        .bind(&key)
        .bind(tag(n))
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        mark(&mut tx, "player", rowid).await?;
        key_of.push(key);
        players += 1;
    }
    let key = |n: u32| key_of[n as usize - 1].clone();

    // Series, one of each cadence and a paused one; the series tick makes their events.
    let series_rows: [(&str, &str, &str, Option<u8>, Option<i64>, Option<i64>, i64, &str, i64, bool); 4] = [
        ("Test Daily #{n}", "single_elim", "daily", None, None, None, 20 * 60, "UTC", 15, false),
        ("Test Weekly #{n}", "double_elim", "weekly", Some(3), Some(2), None, 19 * 60, "Europe/London", 30, false),
        ("Test Monthly #{n}", "double_elim", "monthly", Some(5), None, Some(15), 18 * 60, "America/New_York", 45, false),
        ("Test Paused #{n}", "single_elim", "weekly", Some(3), Some(6), None, 17 * 60, "UTC", 30, true),
    ];
    for (pattern, format, cadence, best_of, weekday, monthday, time, tz, checkin, paused) in series_rows {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO event_series (name_pattern, format, best_of, cadence, weekday, monthday,
                 time_mins, tz, checkin_mins, paused_at, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(pattern)
        .bind(format)
        .bind(best_of)
        .bind(cadence)
        .bind(weekday)
        .bind(monthday)
        .bind(time)
        .bind(tz)
        .bind(checkin)
        .bind(paused.then_some(now))
        .bind(now)
        .fetch_one(&mut *tx)
        .await?;
        mark(&mut tx, "series", id).await?;
    }

    // One-off events: (name, format, best of, starts in, check-in, entrants, checked in, state).
    let base = crate::rules::current(&mut tx, &state.cfg).await?;
    let events: [(&str, Format, u8, i64, Option<i64>, &[u32], &[u32], &str); 8] = [
        ("Test Signups", Format::SingleElim, 3, 3 * 86_400, None, &[1, 2, 3, 4, 5, 6, 13], &[], "signup"),
        ("Test Check-in", Format::DoubleElim, 5, 25 * 60, Some(30), &[1, 2, 3, 4, 5, 6, 7, 8, 14], &[1, 2, 3, 4], "signup"),
        ("Test Later", Format::SingleElim, 5, 2 * 86_400, Some(60), &[1, 2, 3], &[], "signup"),
        ("Test Live", Format::SingleElim, 3, -3600, None, &[1, 2, 3, 4], &[], "live"),
        ("Test Live Double", Format::DoubleElim, 5, -1800, None, &[5, 6, 7, 8, 9, 10], &[], "live"),
        ("Test Done", Format::SingleElim, 3, -86_400, None, &[1, 2, 3, 4], &[], "complete"),
        ("Test Done Double", Format::DoubleElim, 5, -2 * 86_400, Some(30), &[5, 6, 7, 8], &[5, 6, 7, 8], "complete"),
        ("Test Cancelled", Format::SingleElim, 3, -7200, Some(30), &[9, 10, 11], &[], "cancelled"),
    ];
    let mut live = Vec::new();
    for (name, format, best_of, start, checkin, entrants, checked, st) in events {
        let ev = NewEvent {
            name: name.into(),
            format,
            ruleset: with_best_of(base.clone(), best_of),
            starts_at: Some(now + start),
            description: None,
            series_id: None,
            checkin_mins: checkin,
        };
        let id = series::insert_event(&mut tx, actor, &ev, now - 86_400 * 3).await?;
        mark(&mut tx, "event", id).await?;
        sqlx::query("UPDATE events SET signup_posted_at = ?1, checkin_posted_at = ?1 WHERE id = ?2")
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        for (seed, n) in entrants.iter().enumerate() {
            sqlx::query(
                "INSERT INTO entrants (event_id, player_key, seed, engine_build, checked_in_at) VALUES (?, ?, ?, 'test', ?)",
            )
            .bind(id)
            .bind(key(*n))
            .bind(seed as i64)
            .bind(checked.contains(n).then_some(now - 300))
            .execute(&mut *tx)
            .await?;
        }
        match st {
            "live" => live.push(id),
            "complete" => {
                let n = u32::try_from(entrants.len()).unwrap_or(2);
                let mut b = bracket::build(format, n).map_err(|e| ApiError::internal(e))?;
                while let Some(&set) = b.ready_sets().first() {
                    // The better seed (the lower entrant id) wins.
                    let slot = |i: usize| match b.sets[set as usize].slots[i] {
                        bracket::Slot::Entrant(e) => e,
                        _ => u32::MAX,
                    };
                    let winner = u8::from(slot(1) < slot(0));
                    b.report(set, winner).map_err(|e| ApiError::internal(e))?;
                }
                let json = serde_json::to_string(&b).map_err(|e| ApiError::internal(e))?;
                sqlx::query("UPDATE events SET state = 'complete', bracket_json = ? WHERE id = ?")
                    .bind(json)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            "cancelled" => {
                sqlx::query("UPDATE events SET state = 'cancelled' WHERE id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            _ => {}
        }
    }

    // The ladder: install keys, connect codes (Test 04's uid not proven yet), and four sets in
    // a test season that is already over.
    let mut ladder_sets = 0;
    if state.cfg.ladder.is_some() {
        let mut key_id = Vec::new();
        for (i, &acc) in account.iter().enumerate().take(8) {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO ladder_client_keys (account_id, public_key, label, created_at, last_used_at)
                 VALUES (?, ?, 'Test PC', ?, ?) RETURNING id",
            )
            .bind(acc)
            .bind(random_hex())
            .bind(now - 86_400)
            .bind(now - 600 * i as i64)
            .fetch_one(&mut *tx)
            .await?;
            key_id.push(id);
        }
        for (i, &acc) in account.iter().enumerate().take(10) {
            let n = i + 1;
            let proven = n != 4;
            sqlx::query(
                "INSERT INTO ladder_links (account_id, code, slippi_uid, linked_at, verified_at) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(acc)
            .bind(format!("TEST#9{n:02}"))
            .bind(proven.then(|| format!("test-uid-{}", random_hex())))
            .bind(now - 86_400)
            .bind(proven.then_some(now - 86_400))
            .execute(&mut *tx)
            .await?;
        }
        let season: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_seasons (name, started_at, ended_at) VALUES ('Test season', ?, ?) RETURNING id",
        )
        .bind(now - 7 * 86_400)
        .bind(now - 3600)
        .fetch_one(&mut *tx)
        .await?;
        mark(&mut tx, "season", season).await?;

        let mut l = Ladder { tx: &mut tx, season, now, account: &account, key_id: &key_id };
        // A disputed set: the two uploads of game 2 disagree on the winner.
        let s = l.set(1, 2, "disputed", (1, 0), Some("the two uploads disagree; an organiser decides")).await?;
        l.game(s, 1, "counted", None, Some(0), (true, true), "game", false, true).await?;
        l.game(s, 2, "disputed", Some("uploads disagree on the winner"), None, (true, true), "game", false, false).await?;
        // A held set: Test 04's uid is not proven, so its lone copy waits.
        let s = l.set(3, 4, "active", (0, 0), None).await?;
        l.game(s, 1, "pending", Some("uploader's uid not proven"), Some(1), (false, true), "game", true, true).await?;
        // A lone upload awaiting the opponent's confirm.
        let s = l.set(5, 6, "active", (0, 0), None).await?;
        l.game(s, 1, "pending", Some("one copy; awaiting confirm"), Some(0), (true, false), "game", false, true).await?;
        // A desync: game 1 ended in a hard desync (not counted), game 2 is disputed.
        let s = l.set(7, 8, "disputed", (0, 0), Some("desync, then a disputed game; an organiser decides")).await?;
        l.game(s, 1, "excluded", Some("hard desync; replay it"), None, (true, true), "desync", false, true).await?;
        l.game(s, 2, "disputed", Some("uploads disagree on the winner"), None, (true, true), "game", false, false).await?;
        // A finished set, with a report on its first game.
        let s = l.set(9, 10, "done", (2, 0), Some("best of 3 won")).await?;
        let g = l.game(s, 1, "counted", None, Some(0), (false, false), "game", false, true).await?;
        l.game(s, 2, "counted", None, Some(0), (false, false), "game", false, true).await?;
        sqlx::query("UPDATE ladder_sets SET winner = ?, ended_at = ? WHERE id = ?")
            .bind(account[8])
            .bind(now - 1800)
            .bind(s)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO game_reports (game_id, account_id, created_at) VALUES (?, ?, ?)")
            .bind(g)
            .bind(account[9])
            .bind(now - 900)
            .execute(&mut *tx)
            .await?;
        ladder_sets = 5;
    }
    audit::record(&mut tx, actor, "testdata.seed", None, None).await?;
    tx.commit().await?;

    // The live brackets, drawn the way a start draws them, and two review items on the first.
    for (i, id) in live.iter().enumerate() {
        crate::lifecycle::start_event(state, *id).await?;
        if i == 0 {
            let mut tx = begin_write(&state.db).await?;
            for (set, reason, slot) in [(0, crate::review::NO_SHOW, Some(0)), (1, crate::review::STALLED, None)] {
                sqlx::query(
                    "INSERT INTO queue (event_id, set_id, game_id, reason, state, created_at, detail, reporter_slot)
                     VALUES (?, ?, NULL, ?, 'open', ?, ?, ?)",
                )
                .bind(id)
                .bind(set)
                .bind(reason)
                .bind(now - 600)
                .bind((slot.is_some()).then_some("Test"))
                .bind(slot)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
        }
    }
    Ok(counts(i64::from(ACCOUNTS), players, events.len() as i64, series_rows.len() as i64, ladder_sets))
}

/// Inserts the test ladder sets and games.
struct Ladder<'a, 'c> {
    tx: &'a mut sqlx::Transaction<'c, sqlx::Sqlite>,
    season: i64,
    now: i64,
    account: &'a [i64],
    key_id: &'a [i64],
}

impl Ladder<'_, '_> {
    /// A set between test players `a` and `b` (1-based).
    async fn set(&mut self, a: usize, b: usize, st: &str, wins: (i64, i64), reason: Option<&str>) -> Result<i64, sqlx::Error> {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_sets (season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b,
                 reason, created_at, last_activity_at)
             VALUES (?, ?, ?, ?, ?, 3, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(self.season)
        .bind(self.account[a - 1])
        .bind(self.account[b - 1])
        .bind(format!("TEST#9{a:02}"))
        .bind(format!("TEST#9{b:02}"))
        .bind(st)
        .bind(wins.0)
        .bind(wins.1)
        .bind(reason)
        .bind(self.now - 3600)
        .bind(self.now - 600)
        .fetch_one(&mut **self.tx)
        .await?;
        mark(self.tx, "ladder_set", id).await?;
        Ok(id)
    }

    /// Game `no` of `set`, uploaded by side a and/or b; `agree` false gives the two uploads
    /// different replays and winners.
    #[allow(clippy::too_many_arguments)]
    async fn game(
        &mut self,
        set: i64,
        no: i64,
        st: &str,
        reason: Option<&str>,
        winner: Option<i64>,
        uploaded: (bool, bool),
        end: &str,
        held: bool,
        agree: bool,
    ) -> Result<i64, sqlx::Error> {
        let (a, b): (i64, i64) = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
            .bind(set)
            .fetch_one(&mut **self.tx)
            .await?;
        let sha = random_hex();
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ladder_games (set_id, game_key, game_no, state, reason, first_seen_at, stage,
                 char_a, char_b, winner_side, stocks_a, stocks_b, last_frame, client, replay_sha256,
                 uploaded_a, uploaded_b, end_kind, held)
             VALUES (?, ?, ?, ?, ?, ?, 31, 2, 20, ?, ?, ?, 9000, 'test', ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(set)
        .bind(format!("test:{set}:{no}"))
        .bind(no)
        .bind(st)
        .bind(reason)
        .bind(self.now - 1200 + no * 300)
        .bind(winner)
        .bind(winner.map(|w| if w == 0 { 2 } else { 0 }))
        .bind(winner.map(|w| if w == 1 { 2 } else { 0 }))
        .bind(&sha)
        .bind(uploaded.0)
        .bind(uploaded.1)
        .bind(end)
        .bind(held)
        .fetch_one(&mut **self.tx)
        .await?;
        for (side, up, acc, opp) in [(0, uploaded.0, a, b), (1, uploaded.1, b, a)] {
            if !up {
                continue;
            }
            let key = self.account.iter().position(|x| *x == acc).and_then(|i| self.key_id.get(i).copied());
            let Some(key) = key else { continue };
            let copy = if agree || side == 0 { sha.clone() } else { random_hex() };
            let opp_code: String = sqlx::query_scalar("SELECT code FROM ladder_links WHERE account_id = ?")
                .bind(opp)
                .fetch_one(&mut **self.tx)
                .await?;
            sqlx::query(
                "INSERT INTO ladder_uploads (game_id, set_id, side, account_id, key_id, client_game_no,
                     replay_sha256, own_uid, opp_uid, opp_code, end_kind, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(set)
            .bind(side)
            .bind(acc)
            .bind(key)
            .bind(no)
            .bind(copy)
            .bind(format!("test-own-{acc}"))
            .bind(format!("test-opp-{opp}"))
            .bind(opp_code)
            .bind(end)
            .bind(self.now - 900 + no * 300)
            .execute(&mut **self.tx)
            .await?;
        }
        Ok(id)
    }
}

/// Deletes every test row (module docs) and the marks. Returns the counts removed.
pub async fn remove(state: &AppState, actor: &Actor) -> Result<Value, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let n = |kind: &'static str| format!("SELECT COUNT(*) FROM test_data WHERE kind = '{kind}'");
    let mut c = Vec::new();
    for kind in ["account", "player", "event", "series", "ladder_set"] {
        let v: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(n(kind))).fetch_one(&mut *tx).await?;
        c.push(v);
    }
    // The sets of ids, as subqueries.
    let accounts = TEST_ACCOUNTS.to_owned();
    let events = "SELECT id FROM events WHERE id IN (SELECT id FROM test_data WHERE kind = 'event')
                  OR series_id IN (SELECT id FROM test_data WHERE kind = 'series')"
        .to_owned();
    let player_keys = format!(
        "SELECT key FROM players WHERE account_id IN ({accounts})
         OR rowid IN (SELECT id FROM test_data WHERE kind = 'player')"
    );
    let lsets = format!(
        "SELECT id FROM ladder_sets WHERE id IN (SELECT id FROM test_data WHERE kind = 'ladder_set')
         OR a IN ({accounts}) OR b IN ({accounts})"
    );
    let lgames = format!("SELECT id FROM ladder_games WHERE set_id IN ({lsets})");
    let games = format!("SELECT id FROM games WHERE event_id IN ({events})");
    let keys = format!("SELECT id FROM ladder_client_keys WHERE account_id IN ({accounts})");
    let seasons = "SELECT id FROM test_data WHERE kind = 'season'".to_owned();
    let statements = [
        // bracket events
        format!("DELETE FROM uploads WHERE game_id IN ({games})"),
        format!("DELETE FROM quarantine WHERE game_id IN ({games})"),
        format!("DELETE FROM resim_jobs WHERE game_id IN ({games})"),
        format!("DELETE FROM games WHERE event_id IN ({events})"),
        format!("DELETE FROM sets WHERE event_id IN ({events})"),
        format!("DELETE FROM queue WHERE event_id IN ({events})"),
        format!("DELETE FROM stage_moves WHERE event_id IN ({events})"),
        format!("DELETE FROM pack_grants WHERE kind = 'event' AND source_id IN ({events})"),
        format!("DELETE FROM entrants WHERE event_id IN ({events}) OR player_key IN ({player_keys})"),
        format!("DELETE FROM events WHERE id IN ({events})"),
        "DELETE FROM event_series WHERE id IN (SELECT id FROM test_data WHERE kind = 'series')".to_owned(),
        // ladder
        format!("DELETE FROM game_reports WHERE game_id IN ({lgames}) OR account_id IN ({accounts})"),
        format!("DELETE FROM game_winprob WHERE game_id IN ({lgames})"),
        format!("DELETE FROM game_moves WHERE game_id IN ({lgames})"),
        format!("DELETE FROM game_moves_state WHERE game_id IN ({lgames})"),
        format!(
            "DELETE FROM recaps WHERE (scope = 'game' AND subject_id IN ({lgames}))
             OR (scope = 'set' AND subject_id IN ({lsets})) OR account_id IN ({accounts})"
        ),
        format!("DELETE FROM ladder_uploads WHERE set_id IN ({lsets}) OR account_id IN ({accounts})"),
        format!("DELETE FROM ladder_rating_history WHERE set_id IN ({lsets}) OR account_id IN ({accounts}) OR season_id IN ({seasons})"),
        // A highlight's render job goes with it (trigger highlights_gone).
        format!("DELETE FROM highlights WHERE set_id IN ({lsets})"),
        format!("DELETE FROM highlight_picks WHERE set_id IN ({lsets})"),
        format!("DELETE FROM ladder_games WHERE set_id IN ({lsets})"),
        format!("DELETE FROM ladder_sets WHERE id IN ({lsets})"),
        format!("DELETE FROM ladder_ratings WHERE account_id IN ({accounts}) OR season_id IN ({seasons})"),
        format!("DELETE FROM ladder_seasons WHERE id IN ({seasons})"),
        // accounts and players
        format!("DELETE FROM ladder_upload_nonces WHERE key_id IN ({keys})"),
        format!("DELETE FROM ladder_client_keys WHERE account_id IN ({accounts})"),
        format!("DELETE FROM ladder_links WHERE account_id IN ({accounts})"),
        format!("DELETE FROM ladder_queue WHERE account_id IN ({accounts})"),
        format!("DELETE FROM ladder_cooldowns WHERE account_id IN ({accounts})"),
        format!("DELETE FROM overlay_keys WHERE account_id IN ({accounts})"),
        format!("DELETE FROM link_codes WHERE account_id IN ({accounts})"),
        format!("DELETE FROM pack_grants WHERE account_id IN ({accounts})"),
        format!("DELETE FROM pack_pity WHERE account_id IN ({accounts})"),
        format!("DELETE FROM card_collection WHERE account_id IN ({accounts}) OR card_account IN ({accounts})"),
        format!("DELETE FROM player_keys WHERE player_key IN ({player_keys})"),
        format!("DELETE FROM players WHERE key IN ({player_keys})"),
        format!("DELETE FROM accounts WHERE id IN ({accounts})"),
        "DELETE FROM test_data".to_owned(),
    ];
    for sql in statements {
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut *tx).await?;
    }
    audit::record(&mut tx, actor, "testdata.remove", None, None).await?;
    tx.commit().await?;
    Ok(counts(c[0], c[1], c[2], c[3], c[4]))
}

/// Forgets the mark of a test row deleted some other way (so its id, if reused, is not taken
/// for test data).
pub async fn unmark(conn: &mut SqliteConnection, kind: &str, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM test_data WHERE kind = ? AND id = ?")
        .bind(kind)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_set_sql_uses_the_test_accounts() {
        assert_eq!(TEST_SET_SQL.matches(TEST_ACCOUNTS).count(), 2, "{TEST_SET_SQL}");
        assert!(TEST_SET_SQL.contains("kind = 'ladder_set'"));
    }
}
