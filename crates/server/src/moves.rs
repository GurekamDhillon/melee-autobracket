//! Move stats from ladder replays: a worker stores each counted game's move events
//! (`stats_engine::moves`) per side and move in `game_moves`, and [`season`] sums them per
//! account, character and move into the numbers the move badges and cards show.
//!
//! The worker runs on its own task, once a minute, a few games at a time; a game is settled
//! once (`game_moves_state`: `done`, or `unusable` when its replay cannot be read).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use sqlx::SqliteConnection;
use stats_engine::moves::{move_events, MoveEvent};

use crate::db::{begin_write, now_unix};
use crate::state::AppState;

/// Hits of a move that earn its badge.
pub const MIN_HITS: u32 = 10;
/// Games settled per tick.
pub const BATCH: i64 = 4;
/// The most values kept per list (`vals`, `whiff_vals`).
pub const LAST: usize = 40;
/// How long a season's stats are kept before they are summed again.
const CACHE_FOR: Duration = Duration::from_secs(60);

/// Catalog character names by external character id.
pub const CHARACTERS: [&str; 26] = [
    "falcon",
    "dk",
    "fox",
    "gw",
    "kirby",
    "bowser",
    "link",
    "luigi",
    "mario",
    "marth",
    "mewtwo",
    "ness",
    "peach",
    "pikachu",
    "ics",
    "jigglypuff",
    "samus",
    "yoshi",
    "zelda",
    "sheik",
    "falco",
    "younglink",
    "drmario",
    "roy",
    "pichu",
    "ganon",
];

/// The catalog name of external character id `ext`.
pub fn character_name(ext: i64) -> Option<&'static str> {
    usize::try_from(ext).ok().and_then(|i| CHARACTERS.get(i)).copied()
}

/// One account's season with one character and move.
#[derive(Clone, Debug, Serialize)]
pub struct PlayerMove {
    pub account: i64,
    pub season: i64,
    pub character: String,
    #[serde(rename = "move")]
    pub mv: String,
    pub hits: u32,
    pub whiffs: u32,
    pub kills: u32,
    /// The hit values in order (the last [`LAST`]).
    pub vals: Vec<f32>,
    /// Indexes into `vals` of the hits that killed.
    pub kill_idx: Vec<u32>,
    /// The whiff values in order (the last [`LAST`]).
    pub whiff_vals: Vec<f32>,
    /// The longest run of whiffs in a row.
    pub whiff_streak: u32,
    /// The median launch angle of the hits (0 when none has one).
    pub angle: f32,
    /// The highest hit value (ledgedash: the lowest); 0 without hits.
    pub best: f32,
    /// A badge: `hits >= MIN_HITS`.
    pub holds: bool,
    /// % of this season's players of the character who hold it.
    pub share: f32,
    /// 1..=5 from `share`: >=25 I, 10-25 II, 3-10 III, 1-3 IV, <1 V.
    pub tier: u8,
    /// The season's #1 holder of this character and move by hits.
    pub shine: bool,
}

/// The tier of a badge held by `share` % of the character's players.
pub fn tier(share: f32) -> u8 {
    match share {
        s if s >= 25.0 => 1,
        s if s >= 10.0 => 2,
        s if s >= 3.0 => 3,
        s if s >= 1.0 => 4,
        _ => 5,
    }
}

// ---- the worker ------------------------------------------------------------------------------

/// Starts the worker when the ladder is on: the first tick a minute after the start, then one a
/// minute.
pub fn start(state: &AppState) {
    if state.cfg.ladder.is_none() {
        return;
    }
    let st = state.clone();
    let job = tokio::spawn(async move {
        let minute = Duration::from_secs(60);
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + minute, minute);
        loop {
            every.tick().await;
            match tick(&st, now_unix()).await {
                Ok(0) => {}
                Ok(n) => tracing::debug!(games = n, "move stats stored"),
                Err(e) => tracing::warn!(error = %e, "move stats failed"),
            }
            // the settled games' moment cards (design part 5)
            crate::moments::after_tick(&st).await;
        }
    });
    state.tasks.add(job.abort_handle());
}

/// One stored row: a side's move in one game.
#[derive(Debug, Default)]
struct Row {
    hits: u32,
    whiffs: u32,
    kills: u32,
    events: Vec<(i32, u8, u8, f32, Option<f32>)>,
}

/// What one game produced: `(side, move) -> row`, or why it cannot be read.
type Outcome = Result<BTreeMap<(i64, &'static str), Row>, String>;

/// Rounds to a tenth, for the stored JSON.
fn tenth(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn rows(events: [Vec<MoveEvent>; 2], side_of_p: [i64; 2]) -> BTreeMap<(i64, &'static str), Row> {
    let mut out: BTreeMap<(i64, &'static str), Row> = BTreeMap::new();
    for (p, list) in events.into_iter().enumerate() {
        for e in list {
            let r = out.entry((side_of_p[p], e.mv)).or_default();
            if e.hit {
                r.hits += 1;
            } else {
                r.whiffs += 1;
            }
            r.kills += u32::from(e.kill);
            r.events.push((e.frame, u8::from(e.hit), u8::from(e.kill), tenth(e.value), e.angle.map(tenth)));
        }
    }
    out
}

/// The CPU part: the replay's frames and their move events, by side. `a_is_lower`: side a played
/// the lower port (`FrameState.p[0]`).
fn analyse(bytes: &[u8], a_is_lower: bool) -> Outcome {
    let frames = replay::frames(bytes).map_err(|e| format!("replay frames: {e}"))?;
    let side_of_p = if a_is_lower { [0, 1] } else { [1, 0] };
    Ok(rows(move_events(&frames), side_of_p))
}

/// Settles up to [`BATCH`] counted games without move stats, oldest first: reads each stored
/// replay, stores its rows and `done`, or `unusable` when the replay (or the game's ports or
/// characters) cannot be used. Returns how many games it settled.
pub async fn tick(state: &AppState, now: i64) -> Result<usize, sqlx::Error> {
    type Waiting = (i64, i64, String, i64, i64, Option<i64>, Option<i64>);
    let waiting: Vec<Waiting> = sqlx::query_as(
        "SELECT g.id, g.set_id, g.replay_sha256, g.char_a, g.char_b, g.port_a, g.port_b
         FROM ladder_games g LEFT JOIN game_moves_state m ON m.game_id = g.id
         WHERE g.state = 'counted' AND m.game_id IS NULL
         ORDER BY g.id LIMIT ?",
    )
    .bind(BATCH)
    .fetch_all(&state.db)
    .await?;
    for (game_id, set_id, sha, char_a, char_b, port_a, port_b) in &waiting {
        let chars = (character_name(*char_a), character_name(*char_b));
        let outcome: Outcome = match (port_a, port_b, chars) {
            (Some(pa), Some(pb), (Some(_), Some(_))) if pa != pb => {
                let path = state.cfg.replay_dir.join("ladder").join(set_id.to_string()).join(format!("{sha}.slp"));
                match crate::replay_store::read(&path).await {
                    Err(e) => Err(format!("replay file unreadable: {e}")),
                    Ok(bytes) => {
                        let lower = pa < pb;
                        tokio::task::spawn_blocking(move || analyse(&bytes, lower))
                            .await
                            .unwrap_or_else(|e| Err(format!("analysis panicked: {e}")))
                    }
                }
            }
            _ => Err("the game has no ports or an unknown character".into()),
        };
        if let Err(reason) = &outcome {
            tracing::debug!(game = game_id, reason = %reason, "move stats: game unusable");
        }
        let names = [chars.0.unwrap_or(""), chars.1.unwrap_or("")];
        store(state, *game_id, names, outcome, now).await?;
    }
    Ok(waiting.len())
}

async fn store(
    state: &AppState,
    game_id: i64,
    names: [&str; 2],
    outcome: Outcome,
    now: i64,
) -> Result<(), sqlx::Error> {
    let mut tx = begin_write(&state.db).await?;
    sqlx::query("DELETE FROM game_moves WHERE game_id = ?").bind(game_id).execute(&mut *tx).await?;
    let settled = match outcome {
        Ok(rows) => {
            for ((side, mv), r) in rows {
                let events = serde_json::to_string(&r.events).unwrap_or_else(|_| "[]".into());
                sqlx::query(
                    "INSERT INTO game_moves (game_id, side, character, move, hits, whiffs, kills, events_json)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(game_id)
                .bind(side)
                .bind(names[usize::from(side == 1)])
                .bind(mv)
                .bind(r.hits)
                .bind(r.whiffs)
                .bind(r.kills)
                .bind(events)
                .execute(&mut *tx)
                .await?;
            }
            "done"
        }
        Err(_) => "unusable",
    };
    sqlx::query(
        "INSERT INTO game_moves_state (game_id, state, at) VALUES (?, ?, ?)
         ON CONFLICT (game_id) DO UPDATE SET state = excluded.state, at = excluded.at",
    )
    .bind(game_id)
    .bind(settled)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

// ---- season stats ----------------------------------------------------------------------------

/// One account, character and move while summing.
#[derive(Default)]
struct Sum {
    hits: u32,
    whiffs: u32,
    kills: u32,
    /// Every hit value with whether it killed.
    vals: Vec<(f32, bool)>,
    whiff_vals: Vec<f32>,
    run: u32,
    whiff_streak: u32,
    angles: Vec<f32>,
}

fn last<T: Clone>(v: &[T]) -> Vec<T> {
    v[v.len().saturating_sub(LAST)..].to_vec()
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

type Cache = Mutex<HashMap<(String, i64), (Instant, Arc<Vec<PlayerMove>>)>>;

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(Cache::default)
}

/// Every account's moves of season `season_id`: per account (the game side's), character and
/// move, over the season's counted games in game order. Sorted by account, character and move.
/// Kept for a minute per database and season.
pub async fn season(conn: &mut SqliteConnection, season_id: i64) -> Result<Arc<Vec<PlayerMove>>, sqlx::Error> {
    // The database's file names the cache entry, so two databases in one process never share one.
    let file: String = sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE name = 'main'")
        .fetch_optional(&mut *conn)
        .await?
        .unwrap_or_default();
    let key = (file, season_id);
    if let Some((at, v)) = cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if at.elapsed() < CACHE_FOR {
            return Ok(v.clone());
        }
    }
    let v = Arc::new(compute(conn, season_id).await?);
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|_, (at, _)| at.elapsed() < CACHE_FOR);
    c.insert(key, (Instant::now(), v.clone()));
    Ok(v)
}

async fn compute(conn: &mut SqliteConnection, season_id: i64) -> Result<Vec<PlayerMove>, sqlx::Error> {
    // The character's players: accounts with a counted game as it this season.
    let played: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT s.a, g.char_a FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.season_id = ? AND g.state = 'counted'
         UNION
         SELECT DISTINCT s.b, g.char_b FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.season_id = ? AND g.state = 'counted'",
    )
    .bind(season_id)
    .bind(season_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut players: HashMap<&str, HashSet<i64>> = HashMap::new();
    for (account, ch) in played {
        if let Some(name) = character_name(ch) {
            players.entry(name).or_default().insert(account);
        }
    }

    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT CASE m.side WHEN 0 THEN s.a ELSE s.b END, m.character, m.move, m.events_json
         FROM game_moves m JOIN ladder_games g ON g.id = m.game_id JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.season_id = ? AND g.state = 'counted'
         ORDER BY g.id, m.side, m.move",
    )
    .bind(season_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut sums: BTreeMap<(i64, String, String), Sum> = BTreeMap::new();
    for (account, character, mv, events) in rows {
        let events: Vec<(i32, u8, u8, f32, Option<f32>)> = serde_json::from_str(&events).unwrap_or_default();
        let s = sums.entry((account, character, mv)).or_default();
        for (_, hit, kill, value, angle) in events {
            if hit == 1 {
                s.hits += 1;
                s.kills += u32::from(kill == 1);
                s.vals.push((value, kill == 1));
                s.angles.extend(angle);
                s.run = 0;
            } else {
                s.whiffs += 1;
                s.whiff_vals.push(value);
                s.run += 1;
                s.whiff_streak = s.whiff_streak.max(s.run);
            }
        }
    }

    // Holders per character and move, and each one's #1 by hits (then kills, then the lower
    // account id).
    let mut holders: HashMap<(&str, &str), u32> = HashMap::new();
    let mut top: HashMap<(&str, &str), (u32, u32, i64)> = HashMap::new();
    for ((account, character, mv), s) in &sums {
        if s.hits >= MIN_HITS {
            *holders.entry((character, mv)).or_default() += 1;
            let t = top.entry((character, mv)).or_insert((s.hits, s.kills, *account));
            if (s.hits, s.kills, std::cmp::Reverse(*account)) > (t.0, t.1, std::cmp::Reverse(t.2)) {
                *t = (s.hits, s.kills, *account);
            }
        }
    }
    let out = sums
        .iter()
        .map(|((account, character, mv), s)| {
            let n_players = players.get(character.as_str()).map_or(0, HashSet::len);
            let n_holders = holders.get(&(character.as_str(), mv.as_str())).copied().unwrap_or(0);
            let share = if n_players == 0 { 0.0 } else { n_holders as f32 * 100.0 / n_players as f32 };
            let vals = last(&s.vals);
            let hit_vals = s.vals.iter().map(|v| v.0);
            let best = if mv == "ledgedash" { hit_vals.reduce(f32::min) } else { hit_vals.reduce(f32::max) };
            let holds = s.hits >= MIN_HITS;
            PlayerMove {
                account: *account,
                season: season_id,
                character: character.clone(),
                mv: mv.clone(),
                hits: s.hits,
                whiffs: s.whiffs,
                kills: s.kills,
                kill_idx: vals.iter().enumerate().filter(|(_, v)| v.1).map(|(i, _)| i as u32).collect(),
                vals: vals.iter().map(|v| v.0).collect(),
                whiff_vals: last(&s.whiff_vals),
                whiff_streak: s.whiff_streak,
                angle: median(s.angles.clone()),
                best: best.unwrap_or(0.0),
                holds,
                share,
                tier: tier(share),
                shine: holds && top.get(&(character.as_str(), mv.as_str())).is_some_and(|t| t.2 == *account),
            }
        })
        .collect();
    Ok(out)
}

/// `account`'s moves of season `season_id`: the badges they hold first, rarest tier first, then
/// by hits.
pub async fn for_account(
    conn: &mut SqliteConnection,
    account: i64,
    season_id: i64,
) -> Result<Vec<PlayerMove>, sqlx::Error> {
    let all = season(conn, season_id).await?;
    let mut mine: Vec<PlayerMove> = all.iter().filter(|m| m.account == account).cloned().collect();
    mine.sort_by(|a, b| {
        b.holds
            .cmp(&a.holds)
            .then(b.tier.cmp(&a.tier))
            .then(b.hits.cmp(&a.hits))
            .then_with(|| (&a.character, &a.mv).cmp(&(&b.character, &b.mv)))
    });
    Ok(mine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers() {
        assert_eq!([30.0, 25.0, 24.9, 10.0, 5.0, 3.0, 2.0, 1.0, 0.5].map(tier), [1, 1, 2, 2, 3, 3, 4, 4, 5]);
    }

    #[test]
    fn medians() {
        assert_eq!(median(vec![]), 0.0);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn character_names_follow_external_ids() {
        assert_eq!(character_name(0), Some("falcon"));
        assert_eq!(character_name(20), Some("falco"));
        assert_eq!(character_name(25), Some("ganon"));
        assert_eq!(character_name(26), None);
    }
}
