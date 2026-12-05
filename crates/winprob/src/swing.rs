use replay::FrameState;
use serde::{Deserialize, Serialize};

use crate::Series;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwingKind {
    Hit,
    Stock,
}

/// A stretch of a game in which one player's actions moved the win% line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Swing {
    pub from_frame: i32,
    pub to_frame: i32,
    /// Replay port of the player who made the play.
    pub by_port: u8,
    pub kind: SwingKind,
    /// Change in that player's win%; positive when they gained.
    pub delta: f32,
}

/// Who made the play in one window: `(attacker index into FrameState::p, kind)`.
fn credit(a: &FrameState, b: &FrameState) -> Option<(usize, SwingKind)> {
    // What each player took: (lost a stock, percent gained).
    let took = |i: usize| {
        let (x, y) = (&a.p[i], &b.p[i]);
        (y.stocks < x.stocks, (y.percent - x.percent).max(0.0))
    };
    let (t0, t1) = (took(0), took(1));
    let hurt = |t: (bool, f32)| t.0 || t.1 > 0.0;
    // The attacker is the one who was not hurt, or who dealt more (a stock beats equal damage).
    let attacker = match (hurt(t0), hurt(t1)) {
        (false, false) => return None,
        (true, false) => 1,
        (false, true) => 0,
        (true, true) => match t1.1.total_cmp(&t0.1) {
            std::cmp::Ordering::Greater => 0,
            std::cmp::Ordering::Less => 1,
            std::cmp::Ordering::Equal => match (t1.0, t0.0) {
                (true, false) => 0,
                (false, true) => 1,
                _ => return None,
            },
        },
    };
    let victim = took(1 - attacker);
    Some((attacker, if victim.0 { SwingKind::Stock } else { SwingKind::Hit }))
}

/// Splits the win% line into plays and credits each to the player who made it: a stock taken, or
/// else a hit landed, in the window between two samples. Windows with no damage are not credited.
/// Consecutive windows credited to one player merge into a single swing whose delta is the sum
/// of theirs (a credited window can lower it). Only swings with `delta >= min_delta` are kept.
pub fn swings(series: &Series, frames: &[FrameState], min_delta: f32) -> Vec<Swing> {
    let at = |frame: i32| {
        frames
            .binary_search_by_key(&frame, |f| f.frame)
            .ok()
            .or_else(|| frames.iter().position(|f| f.frame == frame))
            .map(|i| &frames[i])
    };
    let mut out: Vec<Swing> = Vec::new();
    // Whether the last window was credited, so an uncredited one breaks a merge.
    let mut open = false;
    for w in series.points.windows(2) {
        let ((f0, p0), (f1, p1)) = (w[0], w[1]);
        let credited = match (at(f0), at(f1)) {
            (Some(a), Some(b)) => credit(a, b).map(|(i, kind)| (a.p[i].port, kind)),
            _ => None,
        };
        let Some((port, kind)) = credited else {
            open = false;
            continue;
        };
        let lower = series.lower_port == port;
        let d = if lower { p1 - p0 } else { p0 - p1 };
        match out.last_mut() {
            Some(s) if open && s.by_port == port => {
                s.to_frame = f1;
                s.delta += d;
                if kind == SwingKind::Stock {
                    s.kind = SwingKind::Stock;
                }
            }
            _ => out.push(Swing { from_frame: f0, to_frame: f1, by_port: port, kind, delta: d }),
        }
        open = true;
    }
    out.retain(|s| s.delta >= min_delta);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::pf;

    /// Frames at the given numbers; each entry is (frame, [stocks, percent] for p[0], same for p[1]).
    fn fs(rows: &[(i32, (u8, f32), (u8, f32))]) -> Vec<FrameState> {
        rows.iter()
            .map(|&(frame, a, b)| FrameState {
                frame,
                stage: 31,
                p: [pf(1, a.0, a.1), pf(2, b.0, b.1)],
            })
            .collect()
    }

    fn series(points: &[(i32, f32)]) -> Series {
        Series { lower_port: 1, points: points.to_vec() }
    }

    #[test]
    fn swing_credits_hit_to_attacker() {
        // Port 1 hits port 2 across two windows; port 1's win% goes 0.5 -> 0.6.
        let f = fs(&[(0, (4, 0.0), (4, 0.0)), (60, (4, 0.0), (4, 20.0)), (120, (4, 0.0), (4, 40.0))]);
        let s = series(&[(0, 0.5), (60, 0.55), (120, 0.60)]);
        let out = swings(&s, &f, 0.08);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!((out[0].from_frame, out[0].to_frame, out[0].by_port), (0, 120, 1));
        assert_eq!(out[0].kind, SwingKind::Hit);
        assert!((out[0].delta - 0.10).abs() < 1e-5, "{}", out[0].delta);
    }

    #[test]
    fn swing_credits_higher_port_with_flipped_sign() {
        // Port 2 hits port 1; P(lower) falls 0.5 -> 0.3, so port 2 gains 0.2.
        let f = fs(&[(0, (4, 0.0), (4, 0.0)), (60, (4, 30.0), (4, 0.0))]);
        let out = swings(&series(&[(0, 0.5), (60, 0.3)]), &f, 0.08);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].by_port, 2);
        assert!((out[0].delta - 0.2).abs() < 1e-5);
    }

    #[test]
    fn swing_stock_beats_hit() {
        let f = fs(&[(0, (4, 90.0), (4, 80.0)), (60, (4, 90.0), (3, 0.0))]);
        let out = swings(&series(&[(0, 0.5), (60, 0.7)]), &f, 0.08);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].kind, out[0].by_port), (SwingKind::Stock, 1));
    }

    #[test]
    fn swing_ignores_uncredited_drift() {
        let f = fs(&[(0, (4, 10.0), (4, 10.0)), (60, (4, 10.0), (4, 10.0))]);
        assert!(swings(&series(&[(0, 0.5), (60, 0.9)]), &f, 0.08).is_empty());
    }

    #[test]
    fn swing_below_threshold_dropped() {
        let f = fs(&[(0, (4, 0.0), (4, 0.0)), (60, (4, 0.0), (4, 10.0))]);
        assert!(swings(&series(&[(0, 0.5), (60, 0.55)]), &f, 0.08).is_empty());
    }

    #[test]
    fn swing_trade_credits_bigger_damage() {
        // Both take damage; port 2 took 35, port 1 took 10, so port 1 dealt more.
        let f = fs(&[(0, (4, 0.0), (4, 0.0)), (60, (4, 10.0), (4, 35.0))]);
        let out = swings(&series(&[(0, 0.5), (60, 0.65)]), &f, 0.08);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].by_port, 1);
    }

    #[test]
    fn swing_alternating_players_do_not_merge() {
        let f = fs(&[(0, (4, 0.0), (4, 0.0)), (60, (4, 0.0), (4, 20.0)), (120, (4, 20.0), (4, 20.0))]);
        let out = swings(&series(&[(0, 0.5), (60, 0.7), (120, 0.5)]), &f, 0.08);
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].by_port, out[1].by_port), (1, 2));
    }
}
