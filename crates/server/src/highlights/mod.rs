//! Ladder highlights (spec `docs/superpowers/specs/2026-12-11-ladder-highlights-design.md`, with
//! its "Builder-check resolutions" and "Privacy (owner, Dec 11)"; operator notes in
//! `docs/ladder.md` "Highlights"). A `highlights` row is a clip-worthy moment of a ladder game;
//! its render is a `highlight` job of [`crate::clips`] (`clip_jobs.ref_id` = the highlight).
//!
//! - [`pick`]: the automatic picker.
//! - **Visibility.** A clip is shown for a [`Use`] only when [`visible`]: the job is `ready`, the
//!   clip is not hidden, its set is a `done` ladder set (not a bracket set) and not test data, and
//!   both players allow that use ([`Prefs`], one account setting per use, default On).
//!   [`BASE_SQL`] and [`use_sql`] are the same rule in SQL, for lists.

pub mod pick;

use rand::RngCore;
use sqlx::{Row, SqliteConnection};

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
