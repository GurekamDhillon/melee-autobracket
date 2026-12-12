//! Ladder highlights (spec `docs/superpowers/specs/2026-12-11-ladder-highlights-design.md`, with
//! its "Builder-check resolutions" and "Privacy (owner, Dec 11)"; operator notes in
//! `docs/ladder.md` "Highlights"). A `highlights` row is a clip-worthy moment of a ladder game;
//! its render is a `highlight` job of [`crate::clips`] (`clip_jobs.ref_id` = the highlight).
//!
//! - [`admin`]: the organiser's Highlights section (feature, rank, hide).
//! - [`pick`]: the automatic picker.
//! - [`player`]: "Clip this" for the set's two players.
//! - [`routes`]: the files by share link and for the lists, and the JSON ([`clip_json`], [`list`]).
//! - **Curation.** [`hide`] and [`unhide`]; [`purge_hidden`] deletes a clip's files
//!   [`PURGE_AFTER_SECS`] after it was hidden.
//! - **Visibility.** A clip is shown for a [`Use`] only when [`visible`]: the job is `ready`, the
//!   clip is not hidden, its set is a `done` ladder set (not a bracket set) and not test data, and
//!   both players allow that use ([`Prefs`], one account setting per use, default On).
//!   [`BASE_SQL`] and [`use_sql`] are the same rule in SQL, for lists.

pub mod admin;
pub mod pick;
pub mod player;
pub mod routes;

use rand::RngCore;
use serde_json::{json, Value};
use sqlx::{Row, SqliteConnection};

use crate::db::begin_write;
use crate::routes::ApiError;
use crate::state::AppState;

/// One use of a player's games, each with its own account setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// The Highlights page and the player pages (`hl_list`).
    List,
    /// A clip's share page and file (`hl_share`).
    Share,
    /// Featured by an admin, around the site (`hl_feature`).
    Feature,
    /// The Twitch idle loop (`hl_twitch`).
    Twitch,
}

/// A player's settings (`accounts` columns of the same names, `hl_` dropped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub list: bool,
    pub share: bool,
    pub feature: bool,
    pub twitch: bool,
    pub opp_clip: bool,
    pub live_onair: bool,
}

impl Prefs {
    /// Every setting On: a new account's.
    pub const ALL_ON: Prefs =
        Prefs { list: true, share: true, feature: true, twitch: true, opp_clip: true, live_onair: true };
    /// Every setting Off (an account that is gone).
    const ALL_OFF: Prefs =
        Prefs { list: false, share: false, feature: false, twitch: false, opp_clip: false, live_onair: false };

    pub fn allows(&self, u: Use) -> bool {
        match u {
            Use::List => self.list,
            Use::Share => self.share,
            Use::Feature => self.feature,
            Use::Twitch => self.twitch,
        }
    }

    /// Whether this player's clips are worth rendering: some use is On. (`opp_clip` and
    /// `live_onair` are not uses of a finished clip.)
    pub fn renders(&self) -> bool {
        self.list || self.share || self.feature || self.twitch
    }
}

/// What decides a clip's base visibility, whoever asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    /// The render job is `ready` with a file.
    pub ready: bool,
    pub hidden: bool,
    /// `ladder_sets.state`.
    pub set_state: String,
    /// A bracket set (`event_id` set), not a ladder set.
    pub bracket: bool,
    /// Test data ([`crate::testdata`]).
    pub test: bool,
    pub featured: bool,
}

fn base(f: &Facts) -> bool {
    f.ready && !f.hidden && f.set_state == "done" && !f.bracket && !f.test
}

/// Whether a clip with facts `f` may be shown for use `u` when its players' settings are `a`
/// and `b`: base visibility, then both players allow `u`. [`Use::Feature`] also needs the clip
/// featured.
pub fn visible(f: &Facts, u: Use, a: &Prefs, b: &Prefs) -> bool {
    base(f) && a.allows(u) && b.allows(u) && (u != Use::Feature || f.featured)
}

const PREFS_COLS: &str = "hl_list, hl_share, hl_feature, hl_twitch, hl_opp_clip, live_onair";

fn prefs_of(row: &sqlx::sqlite::SqliteRow, prefix: &str) -> Result<Prefs, sqlx::Error> {
    let on = |c: &str| row.try_get::<i64, _>(format!("{prefix}{c}").as_str()).map(|v| v != 0);
    Ok(Prefs {
        list: on("hl_list")?,
        share: on("hl_share")?,
        feature: on("hl_feature")?,
        twitch: on("hl_twitch")?,
        opp_clip: on("hl_opp_clip")?,
        live_onair: on("live_onair")?,
    })
}

/// Account `account`'s settings; every one Off for an account that does not exist.
pub async fn prefs(conn: &mut SqliteConnection, account: i64) -> Result<Prefs, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("SELECT {PREFS_COLS} FROM accounts WHERE id = ?")))
        .bind(account)
        .fetch_optional(conn)
        .await?;
    match row {
        Some(r) => prefs_of(&r, ""),
        None => Ok(Prefs::ALL_OFF),
    }
}

/// One highlight as [`load`] reads it.
#[derive(Clone, Debug)]
pub struct Clip {
    pub id: i64,
    pub share_id: String,
    pub set_id: i64,
    pub game_id: i64,
    /// The set's players: side 0 and side 1.
    pub a: i64,
    pub b: i64,
    pub kind: String,
    pub subject_side: i64,
    pub job_id: Option<i64>,
    /// The clip file (bare name), while the job is `ready`.
    pub file: Option<String>,
    pub sha256: Option<String>,
    pub poster: Option<String>,
    pub from_frame: i64,
    pub to_frame: i64,
    pub created_at: i64,
    pub facts: Facts,
    /// `a`'s and `b`'s settings.
    pub prefs: (Prefs, Prefs),
}

/// The WHERE fragment of base visibility, over `h` (highlights), `j` (its `clip_jobs` row),
/// `s` (ladder_sets), `xa`/`xb` (the set's accounts). The same rule as [`visible`] without
/// the use.
pub(crate) const BASE_SQL: &str = concat!(
    "j.state = 'ready' AND j.file IS NOT NULL AND h.hidden_at IS NULL AND s.state = 'done'
     AND s.event_id IS NULL AND NOT ",
    crate::testdata::test_set_sql!()
);

/// The FROM clause [`BASE_SQL`] and [`use_sql`] read.
pub(crate) const FROM_SQL: &str = "highlights h
     JOIN ladder_sets s ON s.id = h.set_id
     JOIN accounts xa ON xa.id = s.a
     JOIN accounts xb ON xb.id = s.b
     LEFT JOIN clip_jobs j ON j.job_kind = 'highlight' AND j.ref_id = h.id";

/// Both players allow use `u` (and, for [`Use::Feature`], the clip is featured), in SQL.
pub(crate) fn use_sql(u: Use) -> &'static str {
    match u {
        Use::List => "xa.hl_list = 1 AND xb.hl_list = 1",
        Use::Share => "xa.hl_share = 1 AND xb.hl_share = 1",
        Use::Feature => "xa.hl_feature = 1 AND xb.hl_feature = 1 AND h.featured_at IS NOT NULL",
        Use::Twitch => "xa.hl_twitch = 1 AND xb.hl_twitch = 1",
    }
}

/// The highlight with share id `share_id`, with everything [`may`] needs.
pub async fn load(conn: &mut SqliteConnection, share_id: &str) -> Result<Option<Clip>, sqlx::Error> {
    if !is_share_id(share_id) {
        return Ok(None);
    }
    let sql = format!(
        "SELECT h.id, h.share_id, h.set_id, h.game_id, s.a, s.b, h.kind, h.subject_side, h.from_frame,
             h.to_frame, h.created_at, h.hidden_at, h.featured_at, s.state AS set_state, s.event_id,
             j.id AS job_id, j.state AS job_state, j.file, j.sha256, j.poster,
             {test} AS test,
             xa.hl_list AS a_hl_list, xa.hl_share AS a_hl_share, xa.hl_feature AS a_hl_feature,
             xa.hl_twitch AS a_hl_twitch, xa.hl_opp_clip AS a_hl_opp_clip, xa.live_onair AS a_live_onair,
             xb.hl_list AS b_hl_list, xb.hl_share AS b_hl_share, xb.hl_feature AS b_hl_feature,
             xb.hl_twitch AS b_hl_twitch, xb.hl_opp_clip AS b_hl_opp_clip, xb.live_onair AS b_live_onair
         FROM {FROM_SQL} WHERE h.share_id = ?",
        test = crate::testdata::TEST_SET_SQL,
    );
    let Some(r) = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(share_id).fetch_optional(conn).await? else {
        return Ok(None);
    };
    let job_state: Option<String> = r.try_get("job_state")?;
    let file: Option<String> = r.try_get("file")?;
    let ready = job_state.as_deref() == Some("ready") && file.is_some();
    let facts = Facts {
        ready,
        hidden: r.try_get::<Option<i64>, _>("hidden_at")?.is_some(),
        set_state: r.try_get("set_state")?,
        bracket: r.try_get::<Option<i64>, _>("event_id")?.is_some(),
        test: r.try_get::<i64, _>("test")? != 0,
        featured: r.try_get::<Option<i64>, _>("featured_at")?.is_some(),
    };
    Ok(Some(Clip {
        id: r.try_get("id")?,
        share_id: r.try_get("share_id")?,
        set_id: r.try_get("set_id")?,
        game_id: r.try_get("game_id")?,
        a: r.try_get("a")?,
        b: r.try_get("b")?,
        kind: r.try_get("kind")?,
        subject_side: r.try_get("subject_side")?,
        job_id: r.try_get("job_id")?,
        file: if ready { file } else { None },
        sha256: r.try_get("sha256")?,
        poster: if ready { r.try_get("poster")? } else { None },
        from_frame: r.try_get("from_frame")?,
        to_frame: r.try_get("to_frame")?,
        created_at: r.try_get("created_at")?,
        facts,
        prefs: (prefs_of(&r, "a_")?, prefs_of(&r, "b_")?),
    }))
}

/// Whether `viewer` may see clip `c` for use `u` ([`visible`]). For [`Use::Share`] only, the
/// set's two players pass the use check (their own clip, whatever the settings), never the base
/// check: a hidden clip is 404 to everyone.
pub fn may(c: &Clip, u: Use, viewer: Option<i64>) -> bool {
    if u == Use::Share && viewer.is_some_and(|v| v == c.a || v == c.b) {
        return base(&c.facts);
    }
    visible(&c.facts, u, &c.prefs.0, &c.prefs.1)
}

/// Inserts a highlight of game `game` of set `set` (`kind` `auto_swing`, `auto_kill` or
/// `player`; `by` the clipper of a player clip; `side` whose moment; Slippi frames `from ..= to`;
/// `score` the picker's) and queues its render ([`crate::clips::queue_highlight`]) →
/// `(highlight id, share id)`.
#[allow(clippy::too_many_arguments)]
pub async fn create(
    conn: &mut SqliteConnection,
    set: i64,
    game: i64,
    kind: &str,
    by: Option<i64>,
    side: u8,
    from: i32,
    to: i32,
    score: Option<f32>,
    now: i64,
) -> Result<(i64, String), sqlx::Error> {
    let share = new_share_id();
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO highlights (share_id, set_id, game_id, kind, by_account, subject_side, from_frame, to_frame,
             score, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
    )
    .bind(&share)
    .bind(set)
    .bind(game)
    .bind(kind)
    .bind(by)
    .bind(i64::from(side))
    .bind(from)
    .bind(to)
    .bind(score.map(f64::from))
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    crate::clips::queue_highlight(conn, id, now).await?;
    Ok((id, share))
}

/// A new share id: 32 lowercase hex digits (128 random bits).
pub fn new_share_id() -> String {
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

/// Whether `s` is a share id as [`new_share_id`] makes them.
pub fn is_share_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Hidden highlights' files are deleted this long after hiding (spec: 30 days).
pub const PURGE_AFTER_SECS: i64 = 30 * 86_400;

/// Hides highlight `id` (by admin `by`): it is gone from every use at once. False when there is
/// no such highlight or it is already hidden.
pub async fn hide(conn: &mut SqliteConnection, id: i64, by: i64, now: i64) -> Result<bool, sqlx::Error> {
    let r = sqlx::query("UPDATE highlights SET hidden_at = ?, hidden_by = ? WHERE id = ? AND hidden_at IS NULL")
        .bind(now)
        .bind(by)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(r.rows_affected() == 1)
}

/// Unhides highlight `id`. Its render comes back with it; when [`purge_hidden`] already deleted
/// the files (`none`/`purged`), the job is queued again from scratch. False when there is no such
/// highlight or it is not hidden.
pub async fn unhide(conn: &mut SqliteConnection, id: i64, now: i64) -> Result<bool, sqlx::Error> {
    let r = sqlx::query("UPDATE highlights SET hidden_at = NULL, hidden_by = NULL WHERE id = ? AND hidden_at IS NOT NULL")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    if r.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE clip_jobs SET state = 'queued', reason = NULL, attempts = 0, engine = NULL, claimed_by = NULL,
             claimed_at = NULL, file = NULL, sha256 = NULL, bytes = NULL, poster = NULL, updated_at = ?
         WHERE job_kind = 'highlight' AND ref_id = ? AND state = 'none' AND reason = 'purged'",
    )
    .bind(now)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM clip_job_engines WHERE job_id IN (SELECT id FROM clip_jobs
             WHERE job_kind = 'highlight' AND ref_id = ? AND state = 'queued' AND attempts = 0)",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(true)
}

/// Deletes the clip and poster files of highlights hidden for [`PURGE_AFTER_SECS`] or more; their
/// jobs become `none`/`purged` with no file. Returns how many jobs it purged. A file that cannot
/// be deleted is logged and its job left for the next pass.
pub async fn purge_hidden(state: &AppState, now: i64) -> Result<usize, ApiError> {
    let jobs: Vec<i64> = sqlx::query_scalar(
        "SELECT j.id FROM highlights h
             JOIN clip_jobs j ON j.job_kind = 'highlight' AND j.ref_id = h.id
         WHERE h.hidden_at IS NOT NULL AND h.hidden_at <= ? AND NOT (j.state = 'none' AND j.reason = 'purged')",
    )
    .bind(now - PURGE_AFTER_SECS)
    .fetch_all(&state.db)
    .await?;
    let dir = state.cfg.replay_dir.join(crate::clips::CLIP_DIR);
    let mut purged = 0;
    for job in jobs {
        // One write transaction per job: it re-checks that the clip is still hidden, deletes the files it names
        // and marks it purged, so an unhide or an upload (which renames inside its own write transaction) can
        // never land between the delete and the update.
        let mut tx = begin_write(&state.db).await?;
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT j.file, j.poster FROM clip_jobs j JOIN highlights h ON h.id = j.ref_id
             WHERE j.id = ? AND j.job_kind = 'highlight' AND h.hidden_at IS NOT NULL AND h.hidden_at <= ?
               AND NOT (j.state = 'none' AND j.reason = 'purged')",
        )
        .bind(job)
        .bind(now - PURGE_AFTER_SECS)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((file, poster)) = row else { continue };
        let mut ok = true;
        for name in [file, poster].into_iter().flatten() {
            // Bare names the upload wrote; never a path.
            if name.starts_with('.') || name.contains(['/', '\\']) || !name.starts_with(&format!("{job}-")) {
                continue;
            }
            match tokio::fs::remove_file(dir.join(&name)).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!(job, file = %name, error = %e, "hidden highlight file not purged");
                    ok = false;
                }
            }
        }
        if !ok {
            continue; // rolled back; the next pass tries again
        }
        let r = sqlx::query(
            "UPDATE clip_jobs SET state = 'none', reason = 'purged', file = NULL, sha256 = NULL, bytes = NULL,
                 poster = NULL, claimed_by = NULL, claimed_at = NULL, updated_at = ?
             WHERE id = ?",
        )
        .bind(now)
        .bind(job)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        purged += r.rows_affected() as usize;
    }
    if purged > 0 {
        tracing::info!(purged, "hidden highlights purged");
    }
    Ok(purged)
}

/// How often [`start`]'s loop runs.
const LOOP_SECS: u64 = 30;

/// One pass of the highlights loop: picks newly counted sets ([`pick::pick_sets`]) and purges
/// hidden clips' files ([`purge_hidden`]). Errors are logged; the loop goes on.
pub async fn tick(state: &AppState, now: i64) {
    match pick::pick_sets(state, now).await {
        Ok(0) => {}
        Ok(picked) => tracing::info!(picked, "highlights picked"),
        Err(e) => tracing::warn!(error = %e, "highlights: picking failed"),
    }
    if let Err(e) = purge_hidden(state, now).await {
        tracing::warn!(error = ?e, "highlights: purge failed");
    }
}

/// Spawns the highlights loop: [`tick`] at once, then every 30 s. It runs on every server with
/// `[ladder]`, win% model or not: the 30-day purge of hidden clips is a privacy promise.
pub fn start(state: &AppState) {
    let st = state.clone();
    let task = tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(LOOP_SECS));
        loop {
            every.tick().await;
            tick(&st, crate::db::now_unix()).await;
        }
    });
    state.tasks.add(task.abort_handle());
}

/// Clips per page of [`list`].
pub const PAGE: i64 = 30;

/// One page of the highlights visible for [`Use::List`], newest first: clips of `player` (either
/// side) and of `character` (either side's external id) when given, older than highlight
/// `before` when given → `(clips, the next page's before)`.
pub async fn list(
    conn: &mut SqliteConnection,
    player: Option<i64>,
    character: Option<i64>,
    before: Option<i64>,
) -> Result<(Vec<Value>, Option<i64>), sqlx::Error> {
    let sql = format!(
        "SELECT h.share_id FROM {FROM_SQL} JOIN ladder_games g ON g.id = h.game_id
         WHERE {BASE_SQL} AND {u}
           AND (?1 IS NULL OR s.a = ?1 OR s.b = ?1)
           AND (?2 IS NULL OR g.char_a = ?2 OR g.char_b = ?2)
           AND (?3 IS NULL OR h.id < ?3)
         ORDER BY h.id DESC LIMIT ?4",
        u = use_sql(Use::List),
    );
    let ids: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(player)
        .bind(character)
        .bind(before)
        .bind(PAGE + 1)
        .fetch_all(&mut *conn)
        .await?;
    let more = ids.len() as i64 > PAGE;
    let mut out = Vec::new();
    let mut last = None;
    for s in ids.into_iter().take(PAGE as usize) {
        if let Some(c) = load(conn, &s).await? {
            last = Some(c.id);
            out.push(clip_json(conn, &c, Media::List).await?);
        }
    }
    Ok((out, if more { last } else { None }))
}

/// Clips on a featured strip.
pub const FEATURED: i64 = 12;

/// The featured strip: up to [`FEATURED`] clips visible for [`Use::Feature`], in rank order. With
/// `player`, only that player's clips, and [`Use::List`] must allow them too (a player whose
/// Highlights page setting is Off has no clips on the player pages).
pub async fn featured(conn: &mut SqliteConnection, player: Option<i64>) -> Result<Vec<Value>, sqlx::Error> {
    let sql = format!(
        "SELECT h.share_id FROM {FROM_SQL}
         WHERE {BASE_SQL} AND {feature}
           AND (?1 IS NULL OR ((s.a = ?1 OR s.b = ?1) AND {list}))
         ORDER BY h.feature_rank, h.featured_at, h.id LIMIT ?2",
        feature = use_sql(Use::Feature),
        list = use_sql(Use::List),
    );
    let ids: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(player).bind(FEATURED).fetch_all(&mut *conn).await?;
    let mut out = Vec::new();
    for s in ids {
        if let Some(c) = load(conn, &s).await? {
            out.push(clip_json(conn, &c, Media::List).await?);
        }
    }
    Ok(out)
}

/// Clips in the Twitch idle loop.
pub const PLAYLIST: usize = 20;

/// The Twitch idle loop: the featured clips [`Use::Twitch`] and [`Use::Feature`] allow, in rank
/// order, then the newest automatic clips [`Use::Twitch`] allows that are not already listed,
/// [`PLAYLIST`] in all. Each is `{"share_id", "media", "players": [{"name", "char", "costume"},
/// …], "featured"}`; `media` is relative to the channel's `highlights.json`
/// (`media/<share_id>.mp4`), so the channel key is never written in it.
pub async fn playlist(conn: &mut SqliteConnection) -> Result<Vec<Value>, sqlx::Error> {
    let featured_sql = format!(
        "SELECT h.share_id FROM {FROM_SQL} WHERE {BASE_SQL} AND {twitch} AND {feature}
         ORDER BY h.feature_rank, h.featured_at, h.id LIMIT ?",
        twitch = use_sql(Use::Twitch),
        feature = use_sql(Use::Feature),
    );
    let mut ids: Vec<(String, bool)> = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(featured_sql))
        .bind(PLAYLIST as i64)
        .fetch_all(&mut *conn)
        .await?
        .into_iter()
        .map(|s| (s, true))
        .collect();
    let auto_sql = format!(
        "SELECT h.share_id FROM {FROM_SQL} WHERE {BASE_SQL} AND {twitch} AND h.kind IN ('auto_swing', 'auto_kill')
         ORDER BY h.created_at DESC, h.id DESC LIMIT ?",
        twitch = use_sql(Use::Twitch),
    );
    let autos: Vec<String> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(auto_sql)).bind(PLAYLIST as i64 * 2).fetch_all(&mut *conn).await?;
    for s in autos {
        if ids.len() >= PLAYLIST {
            break;
        }
        if !ids.iter().any(|(t, _)| *t == s) {
            ids.push((s, false));
        }
    }
    ids.truncate(PLAYLIST);
    let mut out = Vec::new();
    for (s, featured) in ids {
        let Some(c) = load(conn, &s).await? else { continue };
        let v = clip_json(conn, &c, Media::List).await?;
        let players: Vec<Value> = v["players"]
            .as_array()
            .map(|ps| ps.iter().map(|p| json!({"name": p["name"], "char": p["char"], "costume": p["costume"]})).collect())
            .unwrap_or_default();
        out.push(json!({
            "share_id": c.share_id,
            "media": format!("media/{}.mp4", c.share_id),
            "players": players,
            "featured": featured,
        }));
    }
    Ok(out)
}

/// Which addresses a [`clip_json`] points at: the share link's (`/clips/...`) or the list's
/// (`/highlights/media/...`, which follows the list and feature settings, not the share one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Share,
    List,
}

/// A clip as the API shows it: `{"share_id", "kind", "created_at", "set_id", "game_no", "stage",
/// "players": [{"id", "name", "char", "costume"}, …] (side a first), "subject", "media", "poster"
/// (null without one), "duration_frames"}`. Never a connect code.
pub async fn clip_json(conn: &mut SqliteConnection, c: &Clip, media: Media) -> Result<Value, sqlx::Error> {
    let g: Option<(Option<i64>, i64, i64, i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT game_no, stage, char_a, char_b, costume_a, costume_b FROM ladder_games WHERE id = ?",
    )
    .bind(c.game_id)
    .fetch_optional(&mut *conn)
    .await?;
    let (game_no, stage, char_a, char_b, costume_a, costume_b) = g.unwrap_or((None, 0, 0, 0, None, None));
    let name_a = crate::ladder::display_name(conn, c.a).await?;
    let name_b = crate::ladder::display_name(conn, c.b).await?;
    let base = match media {
        Media::Share => "/clips",
        Media::List => "/highlights/media",
    };
    Ok(json!({
        "share_id": c.share_id,
        "kind": c.kind,
        "created_at": c.created_at,
        "set_id": c.set_id,
        "game_no": game_no,
        "stage": stage,
        "players": [
            {"id": c.a, "name": name_a, "char": char_a, "costume": costume_a},
            {"id": c.b, "name": name_b, "char": char_b, "costume": costume_b},
        ],
        "subject": c.subject_side,
        "media": format!("{base}/{}.mp4", c.share_id),
        "poster": c.poster.as_ref().map(|_| format!("{base}/{}.jpg", c.share_id)),
        "duration_frames": c.to_frame - c.from_frame + 1,
        // Whether the public share page exists (both players allow Share links): lists link to
        // it only then.
        "shareable": visible(&c.facts, Use::Share, &c.prefs.0, &c.prefs.1),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts_ok() -> Facts {
        Facts { ready: true, hidden: false, set_state: "done".into(), bracket: false, test: false, featured: true }
    }

    #[test]
    fn a_use_needs_both_players() {
        let off = Prefs { list: false, ..Prefs::ALL_ON };
        let f = facts_ok();
        assert!(visible(&f, Use::List, &Prefs::ALL_ON, &Prefs::ALL_ON));
        assert!(!visible(&f, Use::List, &Prefs::ALL_ON, &off));
        assert!(!visible(&f, Use::List, &off, &Prefs::ALL_ON));
        assert!(visible(&f, Use::Share, &off, &off), "another use is unaffected");
    }

    #[test]
    fn base_visibility_blocks_everything() {
        for f in [
            Facts { hidden: true, ..facts_ok() },
            Facts { ready: false, ..facts_ok() },
            Facts { set_state: "void".into(), ..facts_ok() },
            Facts { set_state: "disputed".into(), ..facts_ok() },
            Facts { bracket: true, ..facts_ok() },
            Facts { test: true, ..facts_ok() },
        ] {
            for u in [Use::List, Use::Share, Use::Feature, Use::Twitch] {
                assert!(!visible(&f, u, &Prefs::ALL_ON, &Prefs::ALL_ON), "{f:?} {u:?}");
            }
        }
    }

    #[test]
    fn feature_needs_a_feature() {
        assert!(!visible(&Facts { featured: false, ..facts_ok() }, Use::Feature, &Prefs::ALL_ON, &Prefs::ALL_ON));
        assert!(visible(&facts_ok(), Use::Feature, &Prefs::ALL_ON, &Prefs::ALL_ON));
    }

    #[test]
    fn renders_unless_every_use_is_off() {
        let none = Prefs { list: false, share: false, feature: false, twitch: false, ..Prefs::ALL_ON };
        assert!(!none.renders());
        assert!(Prefs { twitch: true, ..none }.renders());
        assert!(Prefs { opp_clip: false, live_onair: false, ..Prefs::ALL_ON }.renders(), "not uses");
    }

    #[test]
    fn the_set_players_pass_the_share_use_but_not_the_base() {
        let off = Prefs { share: false, ..Prefs::ALL_ON };
        let mut c = Clip {
            id: 1,
            share_id: "0".repeat(32),
            set_id: 1,
            game_id: 1,
            a: 10,
            b: 20,
            kind: "player".into(),
            subject_side: 0,
            job_id: Some(1),
            file: Some("1-abababababab.mp4".into()),
            sha256: None,
            poster: None,
            from_frame: 0,
            to_frame: 300,
            created_at: 1,
            facts: facts_ok(),
            prefs: (Prefs::ALL_ON, off),
        };
        assert!(!may(&c, Use::Share, None));
        assert!(!may(&c, Use::Share, Some(30)));
        assert!(may(&c, Use::Share, Some(10)));
        assert!(may(&c, Use::Share, Some(20)));
        assert!(may(&c, Use::List, None), "list is On for both");
        c.prefs.1.list = false;
        assert!(!may(&c, Use::List, Some(20)), "only Share lets the players through");
        c.facts.hidden = true;
        assert!(!may(&c, Use::Share, Some(10)), "hidden is hidden to everyone");
    }

    #[test]
    fn share_ids_are_32_lowercase_hex() {
        let s = new_share_id();
        assert!(is_share_id(&s), "{s}");
        assert_ne!(s, new_share_id());
        for bad in ["", "ABCDEF0123456789abcdef0123456789", "abc", &"g".repeat(32), &"a".repeat(33)] {
            assert!(!is_share_id(bad), "{bad}");
        }
    }
}
