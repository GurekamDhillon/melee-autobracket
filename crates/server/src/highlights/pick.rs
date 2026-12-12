//! The automatic picker (spec "Picking automatic moments" and "Builder-check resolutions"): the
//! best punishes of a counted set. A moment is a punish (conversion) by one of the set's two
//! ports, found in the stored replay with `stats_engine::conversions` (the detector the recap
//! and live stats use); the win% swings the recap worker stored per game
//! (`game_winprob.swings_json`) only add to its score.
//!
//! Each punish is a [`Punish`] with a [`score`] and a [`window`]; [`top`] keeps those at or above
//! [`MIN_SCORE`], at most [`KEEP_PER_SET`], at most [`KEEP_PER_GAME`] from one game, none
//! overlapping a better one. A set with nothing above the floor gets no highlight. [`pick_sets`]
//! runs on the highlights loop ([`super::start`]) and writes them as highlights with queued
//! renders.

use replay::FrameState;
use winprob::Swing;

use crate::clips::FIRST_FRAME;
use crate::db::begin_write;
use crate::state::AppState;

/// Frames of lead-in before a punish's first hit.
pub const LEAD: i32 = 45;
/// Frames after the punish's last (or killing) hit, so the KO animation is only the tail.
pub const TAIL: i32 = 40;
/// The longest clip, in frames (8 s).
pub const CAP: i32 = crate::clips::CAP;
/// Automatic clips kept per set.
pub const KEEP_PER_SET: usize = 3;
/// Automatic clips kept from one game.
pub const KEEP_PER_GAME: usize = 2;
/// The lowest score of an automatic highlight: the top 7.4% of the punishes of the Lunar
/// sample (see `examples/hl_score_dist.rs`).
pub const MIN_SCORE: f32 = 0.90;
/// A punish of fewer hits never qualifies, whatever its score.
pub const MIN_HITS: u32 = 2;
/// Score per hit (up to [`MAX_HITS`]).
pub const HIT_W: f32 = 0.03;
pub const MAX_HITS: u32 = 8;
/// Score per percent of damage dealt (up to [`MAX_DAMAGE`]).
pub const DAMAGE_W: f32 = 0.010;
pub const MAX_DAMAGE: f32 = 100.0;
/// A kill's base bonus, scaled by how much led to it ([`led`]).
pub const KILL_BONUS: f32 = 0.20;
/// A combo (3+ hits) ending in a kill.
pub const COMBO_KILL_BONUS: f32 = 0.15;
/// A kill at the victim's percent under 50 / 80 / 110 (scaled by [`led`]).
pub const EARLY_KILL: [(f32, f32); 3] = [(50.0, 0.25), (80.0, 0.15), (110.0, 0.05)];
/// A kill whose last hit landed off the stage (scaled by [`led`]).
pub const OFFSTAGE_KILL: f32 = 0.10;
/// Score per unit of the largest win% swing of the punish (its stored swings).
pub const SWING_W: f32 = 0.5;
/// Added to the set-deciding kill (scaled by [`led`]).
pub const DECIDER_BONUS: f32 = 0.10;
/// A kill of the set's last game ending this close to the game's end takes the set.
pub const DECIDER_TAIL: i32 = 120;

/// One counted game, with what the picker needs to read its replay.
#[derive(Clone, Debug)]
pub struct GameSwings {
    pub game_id: i64,
    pub game_no: i64,
    /// The ports of the set's side a and side b.
    pub port_a: u8,
    pub port_b: u8,
    pub last_frame: i32,
    /// The set's last game (its last stock decides the set).
    pub last_game: bool,
    pub swings: Vec<Swing>,
}

/// One punish by one of the set's ports.
#[derive(Clone, Debug, PartialEq)]
pub struct Punish {
    pub game_id: i64,
    pub game_no: i64,
    /// 0 for side a, 1 for side b: who did it.
    pub side: u8,
    /// The punish's first frame (the first hit).
    pub start: i32,
    /// The last hit's frame (the killing hit when `kill`).
    pub last_hit: i32,
    pub hits: u32,
    pub damage: f32,
    pub kill: bool,
    /// The victim's percent at the kill (0 without one).
    pub kill_percent: f32,
    /// The last hit landed off the stage.
    pub offstage: bool,
    /// The largest |win% change| of the attacker's stored swings within the punish.
    pub swing: f32,
    /// The kill takes the set.
    pub decider: bool,
}

/// A moment that may become an automatic highlight.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub game_id: i64,
    pub game_no: i64,
    /// 0 for side a, 1 for side b: whose moment it is.
    pub side: u8,
    /// Slippi frames, inclusive.
    pub from: i32,
    pub to: i32,
    pub score: f32,
    /// It holds a kill.
    pub kill: bool,
}

/// How much led to a kill: nothing for a lone hit, half for two, all for three or more.
pub fn led(hits: u32) -> f32 {
    match hits {
        0 | 1 => 0.0,
        2 => 0.5,
        _ => 1.0,
    }
}

/// Punish `p`'s score: hits and damage dealt; a kill adds only what led to it (a bonus for a
/// combo into it, an early kill, an off-stage finish, the set-deciding kill); the largest stored
/// win% swing adds a little. A lone hit is worth next to nothing, kill or not.
pub fn score(p: &Punish) -> f32 {
    let mut v = HIT_W * p.hits.min(MAX_HITS) as f32 + DAMAGE_W * p.damage.clamp(0.0, MAX_DAMAGE);
    if p.kill {
        let lead = led(p.hits);
        let mut kill = KILL_BONUS;
        if p.hits >= 3 {
            kill += COMBO_KILL_BONUS;
        }
        if let Some((_, w)) = EARLY_KILL.iter().find(|(under, _)| p.kill_percent < *under) {
            kill += w;
        }
        if p.offstage {
            kill += OFFSTAGE_KILL;
        }
        if p.decider {
            kill += DECIDER_BONUS;
        }
        v += lead * kill;
    }
    v + SWING_W * p.swing
}

/// The frames of punish `p`'s clip: [`LEAD`] before its first hit to [`TAIL`] after its last (or
/// killing) hit, within the game (`FIRST_FRAME ..= last_frame`); when that is longer than [`CAP`],
/// the last [`CAP`] frames of it (the kill is kept, the start is cut).
pub fn window(p: &Punish, last_frame: i32) -> (i32, i32) {
    let to = p.last_hit.saturating_add(TAIL).min(last_frame);
    let mut from = p.start.saturating_sub(LEAD).max(FIRST_FRAME);
    if to - from > CAP {
        from = to - CAP;
    }
    (from, to)
}

/// The candidate of punish `p`: [`MIN_HITS`] hits at least, else `None`.
pub fn candidate(p: &Punish, last_frame: i32) -> Option<Candidate> {
    if p.hits < MIN_HITS {
        return None;
    }
    let (from, to) = window(p, last_frame);
    Some(Candidate { game_id: p.game_id, game_no: p.game_no, side: p.side, from, to, score: score(p), kill: p.kill })
}

/// The stage's edge (`|x|` of the main platform's ledge) for the legal stages; a rough 85 else.
fn stage_edge(stage: u16) -> f32 {
    match stage {
        2 => 63.4,  // Fountain of Dreams
        3 => 87.8,  // Pokemon Stadium
        8 => 56.0,  // Yoshi's Story
        28 => 77.3, // Dream Land
        31 => 71.3, // Battlefield
        32 => 85.6, // Final Destination
        _ => 85.0,
    }
}

/// The punishes of game `g` from its `frames`: one per conversion by `g.port_a` or `g.port_b`.
pub fn punishes(frames: &[FrameState], g: &GameSwings) -> Vec<Punish> {
    let Some(first) = frames.first() else { return Vec::new() };
    let ports = [first.p[0].port, first.p[1].port];
    let mut out = Vec::new();
    for c in stats_engine::conversions(frames) {
        let side = if ports[c.attacker] == g.port_a {
            0
        } else if ports[c.attacker] == g.port_b {
            1
        } else {
            continue;
        };
        let port = ports[c.attacker];
        let end = c.end_frame.unwrap_or(i32::MAX);
        // The victim's percent steps within the punish are its hits.
        let lo = frames.partition_point(|f| f.frame < c.start_frame);
        let (mut hits, mut last) = (0u32, None::<&FrameState>);
        let mut first_hit = None;
        for w in frames[lo.saturating_sub(1)..].windows(2) {
            let (prev, f) = (&w[0], &w[1]);
            if f.frame > end {
                break;
            }
            if f.frame < c.start_frame || f.frame != prev.frame + 1 {
                continue;
            }
            if f.p[c.victim].percent > prev.p[c.victim].percent {
                hits += 1;
                first_hit.get_or_insert(f.frame);
                last = Some(f);
            }
        }
        let Some(last) = last else { continue };
        let victim = &last.p[c.victim];
        let edge = stage_edge(last.stage);
        let offstage = victim.x.abs() > edge + 5.0 || victim.y < -5.0;
        let decider = g.last_game && c.did_kill && c.end_frame.is_some_and(|e| e >= g.last_frame - DECIDER_TAIL);
        let start = first_hit.unwrap_or(c.start_frame);
        let swing = g
            .swings
            .iter()
            .filter(|s| s.by_port == port && s.to_frame >= start && s.from_frame <= last.frame)
            .map(|s| s.delta.abs())
            .fold(0.0, f32::max);
        out.push(Punish {
            game_id: g.game_id,
            game_no: g.game_no,
            side,
            start,
            last_hit: last.frame,
            hits,
            damage: c.damage(),
            kill: c.did_kill,
            kill_percent: if c.did_kill { c.end_percent } else { 0.0 },
            offstage,
            swing,
            decider,
        });
    }
    out
}

/// The kept candidates: those at or above [`MIN_SCORE`], by score (highest first), then game
/// number, then start; at most [`KEEP_PER_GAME`] from one game and [`KEEP_PER_SET`] in all; one
/// that overlaps a better one of its game is dropped.
pub fn top(mut c: Vec<Candidate>) -> Vec<Candidate> {
    c.retain(|k| k.score >= MIN_SCORE);
    c.sort_by(|x, y| {
        y.score.total_cmp(&x.score).then(x.game_no.cmp(&y.game_no)).then(x.from.cmp(&y.from))
    });
    let mut out: Vec<Candidate> = Vec::new();
    for k in c {
        if out.len() == KEEP_PER_SET {
            break;
        }
        let mine = out.iter().filter(|o| o.game_id == k.game_id);
        if mine.clone().count() < KEEP_PER_GAME && !mine.into_iter().any(|o| k.from <= o.to && o.from <= k.to) {
            out.push(k);
        }
    }
    out
}

/// Sets [`pick_sets`] takes per call.
pub const SETS_PER_PASS: i64 = 20;

/// Picks the automatic highlights of up to [`SETS_PER_PASS`] sets, newest `ended_at` first, and
/// queues their renders. A set is taken once (`highlight_picks`), when it is `done`, a ladder set
/// (no `event_id`), not test data, neither account has `hl_auto_off`, it has no game `pending`
/// or `disputed`, and every counted game has its `game_winprob` row. Punishes come only from
/// counted games whose row is `done`, whose ports are known and whose replay is on disk and
/// parses (`<replay_dir>/ladder/<set>/<sha>.slp`). A set with no punish at or above
/// [`MIN_SCORE`] is taken with none made. Each set's highlights and its `highlight_picks` row
/// are written in one write transaction. Returns how many sets it picked.
pub async fn pick_sets(state: &AppState, now: i64) -> Result<usize, sqlx::Error> {
    let sql = format!(
        "SELECT s.id FROM ladder_sets s
         WHERE s.state = 'done' AND s.event_id IS NULL AND NOT {test}
           AND NOT EXISTS (SELECT 1 FROM highlight_picks p WHERE p.set_id = s.id)
           AND NOT EXISTS (SELECT 1 FROM accounts x WHERE x.id IN (s.a, s.b) AND x.hl_auto_off = 1)
           AND NOT EXISTS (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id AND g.state IN ('pending', 'disputed'))
           AND NOT EXISTS (SELECT 1 FROM ladder_games g WHERE g.set_id = s.id AND g.state = 'counted'
                           AND NOT EXISTS (SELECT 1 FROM game_winprob w WHERE w.game_id = g.id))
         ORDER BY s.ended_at DESC, s.id DESC
         LIMIT ?",
        test = crate::testdata::TEST_SET_SQL,
    );
    let sets: Vec<i64> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(SETS_PER_PASS).fetch_all(&state.db).await?;
    let mut picked = 0;
    for set in sets {
        let games = set_games(state, set).await?;
        let mut all = Vec::new();
        for (g, path) in games {
            let Ok(bytes) = tokio::fs::read(&path).await else { continue };
            let found = tokio::task::spawn_blocking(move || {
                let frames = replay::frames(&bytes).ok()?;
                let ps = punishes(&frames, &g);
                Some(ps.iter().filter_map(|p| candidate(p, g.last_frame)).collect::<Vec<_>>())
            })
            .await;
            if let Ok(Some(c)) = found {
                all.extend(c);
            }
        }
        let keep = top(all);
        let mut tx = begin_write(&state.db).await?;
        let first = sqlx::query(
            "INSERT INTO highlight_picks (set_id, picked_at, made) VALUES (?, ?, ?) ON CONFLICT (set_id) DO NOTHING",
        )
        .bind(set)
        .bind(now)
        .bind(keep.len() as i64)
        .execute(&mut *tx)
        .await?;
        if first.rows_affected() == 0 {
            // Another pass took it meanwhile.
            continue;
        }
        for k in &keep {
            let kind = if k.kill { "auto_kill" } else { "auto_swing" };
            super::create(&mut tx, set, k.game_id, kind, None, k.side, k.from, k.to, Some(k.score), now).await?;
        }
        tx.commit().await?;
        picked += 1;
    }
    Ok(picked)
}

/// The counted games of `set` that can give punishes, with their replay's path: `game_winprob`
/// `done`, ports known, the replay on disk.
async fn set_games(state: &AppState, set: i64) -> Result<Vec<(GameSwings, std::path::PathBuf)>, sqlx::Error> {
    type Row = (i64, Option<i64>, Option<i64>, Option<i64>, i64, String, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.game_no, g.port_a, g.port_b, g.last_frame, g.replay_sha256, w.swings_json
         FROM ladder_games g JOIN game_winprob w ON w.game_id = g.id
         WHERE g.set_id = ? AND g.state = 'counted' AND w.state = 'done'
         ORDER BY g.game_no, g.id",
    )
    .bind(set)
    .fetch_all(&state.db)
    .await?;
    let last_no: Option<i64> =
        sqlx::query_scalar("SELECT MAX(game_no) FROM ladder_games WHERE set_id = ? AND state = 'counted'")
            .bind(set)
            .fetch_one(&state.db)
            .await?;
    let mut out = Vec::new();
    for (id, no, pa, pb, last_frame, sha, swings) in rows {
        let (Some(pa), Some(pb)) = (pa.and_then(|p| u8::try_from(p).ok()), pb.and_then(|p| u8::try_from(p).ok()))
        else {
            continue;
        };
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let path = state.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{sha}.slp"));
        if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
            continue;
        }
        // Swings only add to a score: a game without readable ones still gives punishes.
        let swings = swings.and_then(|j| serde_json::from_str::<Vec<Swing>>(&j).ok()).unwrap_or_default();
        let no = no.unwrap_or(0);
        let g = GameSwings {
            game_id: id,
            game_no: no,
            port_a: pa,
            port_b: pb,
            last_frame: i32::try_from(last_frame).unwrap_or(i32::MAX),
            last_game: last_no == Some(no),
            swings,
        };
        out.push((g, path));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::{punish_game, ScriptedPunish};

    fn pu(game: i64, start: i32, hits: u32, damage: f32, kill: bool, kill_percent: f32) -> Punish {
        Punish {
            game_id: game,
            game_no: game,
            side: 0,
            start,
            last_hit: start + 12 * (hits as i32 - 1).max(0),
            hits,
            damage,
            kill,
            kill_percent,
            offstage: false,
            swing: 0.0,
            decider: false,
        }
    }

    fn game(id: i64) -> GameSwings {
        GameSwings { game_id: id, game_no: id, port_a: 1, port_b: 2, last_frame: 9000, last_game: false, swings: vec![] }
    }

    fn cand(p: &Punish) -> Option<Candidate> {
        candidate(p, 9000)
    }

    #[test]
    fn a_lone_kill_never_qualifies() {
        for (damage, kp) in [(12.0, 40.0), (20.0, 90.0), (35.0, 30.0)] {
            let mut p = pu(1, 1000, 1, damage, true, kp);
            p.offstage = true;
            p.decider = true;
            p.swing = 0.1;
            assert!(cand(&p).is_none(), "{p:?}");
            assert!(score(&p) < MIN_SCORE, "{p:?}");
        }
        // Two hits of little damage do not make one either.
        assert!(score(&pu(1, 1000, 2, 25.0, true, 50.0)) < MIN_SCORE);
        assert!(top(vec![]).is_empty());
    }

    #[test]
    fn a_four_hit_combo_into_a_kill_qualifies_and_outranks_the_same_combo_without_a_kill() {
        let kill = pu(1, 1000, 4, 45.0, true, 70.0);
        let none = pu(1, 3000, 4, 48.0, false, 0.0);
        assert!(score(&kill) >= MIN_SCORE, "{}", score(&kill));
        assert!(score(&none) < MIN_SCORE, "{}", score(&none));
        assert!(score(&kill) > score(&none));
        // A kill at a high percent after the same combo is worth less than an early one.
        assert!(score(&kill) > score(&pu(1, 1000, 4, 45.0, true, 140.0)));
        // Off-stage and decider finishes add.
        let mut off = kill.clone();
        off.offstage = true;
        assert!(score(&off) > score(&kill));
        let kept = top(vec![cand(&none).unwrap(), cand(&kill).unwrap()]);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].kill);
    }

    #[test]
    fn the_window_ends_within_fifty_frames_of_the_killing_hit() {
        let p = pu(1, 1000, 4, 45.0, true, 70.0);
        let (from, to) = window(&p, 9000);
        assert_eq!(from, 1000 - LEAD);
        assert_eq!(to, p.last_hit + TAIL);
        assert!(to - p.last_hit <= 50);
        // The game's end clamps it; the game's start too.
        assert_eq!(window(&p, p.last_hit + 10).1, p.last_hit + 10);
        assert_eq!(window(&pu(1, -120, 2, 20.0, false, 0.0), 9000).0, FIRST_FRAME);
    }

    #[test]
    fn a_punish_longer_than_the_cap_keeps_its_kill() {
        let p = pu(1, 1000, 60, 90.0, true, 90.0);
        let (from, to) = window(&p, 9000);
        assert_eq!(to, p.last_hit + TAIL);
        assert_eq!(to - from, CAP);
        assert!(from > 1000 - LEAD);
    }

    #[test]
    fn top_keeps_three_per_set_two_per_game_and_the_better_of_overlaps() {
        let strong = |game, start, hits| {
            let mut p = pu(game, start, hits, 60.0, true, 40.0);
            p.swing = 0.3;
            cand(&p).unwrap()
        };
        let c = vec![
            strong(1, 1000, 8),
            strong(1, 3000, 7),
            strong(1, 5000, 6),
            strong(2, 1000, 5),
            strong(2, 3000, 4),
        ];
        let t = top(c);
        let key: Vec<(i64, i32)> = t.iter().map(|k| (k.game_id, k.from)).collect();
        assert_eq!(key.len(), KEEP_PER_SET);
        assert_eq!(key.iter().filter(|k| k.0 == 1).count(), KEEP_PER_GAME);
        // Two overlapping punishes of one game: only the better one stays.
        let t = top(vec![strong(1, 1000, 8), strong(1, 1100, 5)]);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].from, 1000 - LEAD);
    }

    #[test]
    fn a_stored_swing_adds_to_the_score() {
        let mut p = pu(1, 1000, 4, 45.0, false, 0.0);
        let base = score(&p);
        p.swing = 0.4;
        assert!((score(&p) - base - SWING_W * 0.4).abs() < 1e-5);
    }

    fn script(attacker: u8, start: i32, hits: u32, damage: f32, kill: bool) -> ScriptedPunish {
        ScriptedPunish { attacker, start, hits, damage, kill, offstage: false }
    }

    #[test]
    fn punishes_are_read_from_a_replay() {
        let file = punish_game(
            &[
                script(1, 500, 1, 20.0, true),
                ScriptedPunish { offstage: true, ..script(2, 1500, 4, 11.0, true) },
                script(1, 3000, 4, 12.0, false),
            ],
            4500,
        );
        let frames = replay::frames(&file).unwrap();
        let ps = punishes(&frames, &game(7));
        assert_eq!(ps.len(), 3, "{ps:?}");
        let (lone, combo, none) = (&ps[0], &ps[1], &ps[2]);
        assert_eq!((lone.side, lone.hits, lone.kill, lone.start), (0, 1, true, 500));
        assert!((lone.damage - 20.0).abs() < 0.01 && (lone.kill_percent - 20.0).abs() < 0.01, "{lone:?}");
        assert_eq!((combo.side, combo.hits, combo.kill, combo.offstage), (1, 4, true, true));
        assert_eq!((combo.start, combo.last_hit), (1500, 1536));
        assert!((combo.damage - 44.0).abs() < 0.01 && (combo.kill_percent - 44.0).abs() < 0.01, "{combo:?}");
        assert_eq!((none.side, none.hits, none.kill), (0, 4, false));
        // Only the combo qualifies; its clip ends 40 frames after the killing hit.
        let all: Vec<Candidate> = ps.iter().filter_map(|p| candidate(p, 4500)).collect();
        assert_eq!(all.len(), 2, "the lone hit is no candidate");
        let kept = top(all);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!((kept[0].side, kept[0].from, kept[0].to, kept[0].kill), (1, 1455, 1576, true));
        assert!(kept[0].to - combo.last_hit <= 50);
    }

    #[test]
    fn punishes_by_ports_outside_the_set_are_skipped() {
        let file = punish_game(&[script(1, 500, 4, 15.0, true)], 2000);
        let frames = replay::frames(&file).unwrap();
        let mut g = game(1);
        g.port_a = 3;
        g.port_b = 4;
        assert!(punishes(&frames, &g).is_empty());
        g.port_b = 1;
        assert_eq!(punishes(&frames, &g)[0].side, 1);
    }
}
