//! The automatic picker (spec "Picking automatic moments", now on the shared moment library of
//! `docs/superpowers/specs/2026-12-12-connected-moments-design.md`): the best moments of a
//! counted set. Each counted game's stored replay goes through [`moments::find`] (with the
//! approved site models and the stored win% series when there are), each moment is ranked
//! within its own kind against the approved table (`[models] dir`/`moments_cdf.json`,
//! [`crate::models::ModelStore::moments`]), and [`moments::pick`] keeps the best with variety:
//! at its kind's p90 or above, at most 3 per set and 2 per game, one per span. A set with
//! nothing at the floor gets no highlight. [`pick_sets`] runs on the highlights loop
//! ([`super::start`]) and writes them as highlights with queued renders.

use replay::FrameState;
use stats_engine::moments::{self, Caps, Cdf, GameInfo, Ranked};
use stats_engine::Models;
use winprob::Series;

use crate::clips::FIRST_FRAME;
use crate::db::begin_write;
use crate::state::AppState;

/// The longest clip, in frames (8 s).
pub const CAP: i32 = crate::clips::CAP;

/// One counted game, with what the picker needs beyond its replay.
#[derive(Clone, Debug)]
pub struct SetGame {
    pub game_id: i64,
    pub game_no: i64,
    /// The ports of the set's side a and side b.
    pub port_a: u8,
    pub port_b: u8,
    pub last_frame: i32,
    /// The stored win% series (`game_winprob.series_json`), when it reads.
    pub series: Option<Series>,
}

impl SetGame {
    /// 0 for side a, 1 for side b; `None` for a port outside the set.
    pub fn side_of(&self, port: u8) -> Option<u8> {
        if port == self.port_a {
            Some(0)
        } else if port == self.port_b {
            Some(1)
        } else {
            None
        }
    }
}

/// The moments of game `g` by the set's ports, ranked against `cdf`. `info` comes from the
/// replay ([`game_info`]). Four stocks are left out: a whole game is a card, not a clip.
pub fn ranked(frames: &[FrameState], g: &SetGame, info: &GameInfo, models: &Models, cdf: &Cdf) -> Vec<Ranked> {
    moments::find(frames, models, g.series.as_ref(), info)
        .into_iter()
        .filter(|m| g.side_of(m.by_port).is_some() && m.kind != moments::Kind::FourStock)
        .map(|m| Ranked { game: g.game_id, pct: moments::rank(&m, cdf), moment: m })
        .collect()
}

/// The kept moments of a set, best first ([`Caps::SET`]).
pub fn top(all: Vec<Ranked>) -> Vec<Ranked> {
    moments::pick(all, Caps::SET)
}

/// The clip frames of a moment of a game ending at `last_frame`: its kind's window, within the
/// game, at most [`CAP`] frames keeping the end.
pub fn window(r: &Ranked, last_frame: i32) -> (i32, i32) {
    r.moment.clip(FIRST_FRAME, last_frame, CAP)
}

/// The highlight `kind` of a moment: `auto_kill` for the kill kinds, `auto_swing` otherwise.
pub fn highlight_kind(r: &Ranked) -> &'static str {
    if r.moment.kind.is_kill() {
        "auto_kill"
    } else {
        "auto_swing"
    }
}

/// What the detectors need from the replay's Game Start and end: the starting stocks and the
/// winner (none for an LRAS, a tie or a file that does not parse).
pub fn game_info(bytes: &[u8]) -> GameInfo {
    match replay::parse(bytes) {
        Ok(f) => GameInfo {
            start_stocks: f.players.first().map_or(4, |p| p.start_stocks),
            winner_port: replay::winner_port(&f),
        },
        Err(_) => GameInfo { start_stocks: 4, winner_port: None },
    }
}

/// Sets [`pick_sets`] takes per call.
pub const SETS_PER_PASS: i64 = 20;

/// Picks the automatic highlights of up to [`SETS_PER_PASS`] sets, newest `ended_at` first, and
/// queues their renders. Nothing is picked until an approved moments table is loaded (the sets
/// wait). A set is taken once (`highlight_picks`), when it is `done`, a ladder set (no
/// `event_id`), not test data, neither account has `hl_auto_off`, it has no game `pending` or
/// `disputed`, and every counted game has its `game_winprob` row. Moments come only from
/// counted games whose row is `done`, whose ports are known and whose replay is on disk and
/// parses (`<replay_dir>/ladder/<set>/<sha>.slp`). A set with no moment at the floor is taken
/// with none made. Each set's highlights and its `highlight_picks` row are written in one write
/// transaction. Returns how many sets it picked.
pub async fn pick_sets(state: &AppState, now: i64) -> Result<usize, sqlx::Error> {
    let Some(cdf) = state.models.moments().cloned() else { return Ok(0) };
    let models = state.models.analysis().clone();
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
        let mut by_id = std::collections::HashMap::new();
        for (g, path) in games {
            let Ok(bytes) = tokio::fs::read(&path).await else { continue };
            by_id.insert(g.game_id, g.clone());
            let (cdf, models) = (cdf.clone(), models.clone());
            let found = tokio::task::spawn_blocking(move || {
                let frames = replay::frames(&bytes).ok()?;
                Some(ranked(&frames, &g, &game_info(&bytes), &models, &cdf))
            })
            .await;
            if let Ok(Some(r)) = found {
                all.extend(r);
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
            let Some(g) = by_id.get(&k.game) else { continue };
            let Some(side) = g.side_of(k.moment.by_port) else { continue };
            let (from, to) = window(k, g.last_frame);
            let (id, _) =
                super::create(&mut tx, set, k.game, highlight_kind(k), None, side, from, to, Some(k.pct), now).await?;
            sqlx::query("UPDATE highlights SET moment_kind = ? WHERE id = ?")
                .bind(k.moment.kind.key())
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        picked += 1;
    }
    Ok(picked)
}

/// The counted games of `set` that can give moments, with their replay's path: `game_winprob`
/// `done`, ports known, the replay on disk.
async fn set_games(state: &AppState, set: i64) -> Result<Vec<(SetGame, std::path::PathBuf)>, sqlx::Error> {
    type Row = (i64, Option<i64>, Option<i64>, Option<i64>, i64, String, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.game_no, g.port_a, g.port_b, g.last_frame, g.replay_sha256, w.series_json
         FROM ladder_games g JOIN game_winprob w ON w.game_id = g.id
         WHERE g.set_id = ? AND g.state = 'counted' AND w.state = 'done'
         ORDER BY g.game_no, g.id",
    )
    .bind(set)
    .fetch_all(&state.db)
    .await?;
    let mut out = Vec::new();
    for (id, no, pa, pb, last_frame, sha, series) in rows {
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
        // The series only refines comebacks: a game without a readable one still gives moments.
        let series = series.and_then(|j| serde_json::from_str::<Series>(&j).ok());
        let g = SetGame {
            game_id: id,
            game_no: no.unwrap_or(0),
            port_a: pa,
            port_b: pb,
            last_frame: i32::try_from(last_frame).unwrap_or(i32::MAX),
            series,
        };
        out.push((g, path));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::{punish_game, ScriptedPunish};
    use stats_engine::moments::Kind;

    fn game(id: i64) -> SetGame {
        SetGame { game_id: id, game_no: id, port_a: 1, port_b: 2, last_frame: 4500, series: None }
    }

    fn script(attacker: u8, start: i32, hits: u32, damage: f32, kill: bool, offstage: bool) -> ScriptedPunish {
        ScriptedPunish { attacker, start, hits, damage, kill, offstage }
    }

    /// A table with every kind's points at 0: every moment ranks 1.0.
    fn flat() -> Cdf {
        let mut c = Cdf::default();
        for k in Kind::ALL {
            c.kinds.insert(k.key().into(), vec![0.0; moments::MIN_POINTS]);
        }
        c
    }

    fn found(file: &[u8], g: &SetGame) -> Vec<Ranked> {
        let frames = replay::frames(file).unwrap();
        ranked(&frames, g, &game_info(file), &Models::default(), &flat())
    }

    #[test]
    fn the_offstage_combo_kill_is_an_edgeguard_with_its_window() {
        let file = punish_game(
            &[
                script(1, 500, 1, 20.0, true, false),
                script(2, 1500, 4, 11.0, true, true),
                script(1, 3000, 4, 12.0, false, false),
            ],
            4500,
        );
        let all = found(&file, &game(7));
        let edge: Vec<&Ranked> = all.iter().filter(|r| r.moment.kind == Kind::Edgeguard).collect();
        assert_eq!(edge.len(), 1, "{all:?}");
        let e = edge[0];
        assert_eq!(e.moment.by_port, 2);
        assert_eq!(e.moment.from, 1500);
        // Lead 60 before the first hit, tail 40 after the stock drop.
        assert_eq!(window(e, 4500), (1500 - 60, e.moment.to + 40));
        assert_eq!(highlight_kind(e), "auto_kill");
        // With no data for a kind, every moment ranks 1.0 and passes the floor.
        assert_eq!(e.pct, 1.0);
        let kept = top(all);
        assert!(kept.iter().any(|r| r.moment.kind == Kind::Edgeguard));
        // One clip per span: the edgeguard's conversion gives no second clip.
        let spans: Vec<(i64, i32)> = kept.iter().map(|r| (r.game, r.moment.from)).collect();
        let mut dedup = spans.clone();
        dedup.dedup();
        assert_eq!(spans.len(), dedup.len());
    }

    #[test]
    fn a_set_keeps_three_at_most_and_two_per_game() {
        let file = punish_game(
            &[
                script(1, 500, 4, 30.0, true, true),
                script(2, 1500, 4, 30.0, true, true),
                script(1, 2500, 4, 30.0, true, true),
                script(2, 3500, 4, 30.0, true, true),
            ],
            4500,
        );
        let mut all = found(&file, &game(1));
        all.extend(found(&file, &game(2)));
        let kept = top(all);
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept.iter().filter(|r| r.game == 1).count() <= 2);
        assert!(kept.iter().filter(|r| r.game == 2).count() <= 2);
    }

    #[test]
    fn the_floor_is_the_kinds_p90() {
        let file = punish_game(&[script(2, 1500, 4, 11.0, true, true)], 4500);
        // A table where every edgeguard of the sample was better: this one ranks 0.
        let mut cdf = Cdf::default();
        cdf.kinds.insert("edgeguard".into(), vec![2.0; 10]);
        cdf.kinds.insert("zero_to_death".into(), vec![2.0; 10]);
        cdf.kinds.insert("spike".into(), vec![2.0; 10]);
        cdf.kinds.insert("signature".into(), vec![2.0; 10]);
        let frames = replay::frames(&file).unwrap();
        let all = ranked(&frames, &game(1), &game_info(&file), &Models::default(), &cdf);
        assert!(!all.is_empty());
        assert!(all.iter().filter(|r| r.moment.kind == Kind::Edgeguard).all(|r| r.pct == 0.0));
        assert!(top(all).iter().all(|r| r.moment.kind != Kind::Edgeguard));
    }

    #[test]
    fn moments_by_ports_outside_the_set_are_skipped() {
        let file = punish_game(&[script(1, 500, 4, 15.0, true, true)], 2000);
        let mut g = game(1);
        g.port_a = 3;
        g.port_b = 4;
        assert!(found(&file, &g).is_empty());
        g.port_b = 1;
        assert!(!found(&file, &g).is_empty());
        assert_eq!(g.side_of(1), Some(1));
    }
}
