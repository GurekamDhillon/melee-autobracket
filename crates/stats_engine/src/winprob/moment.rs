use replay::FrameState;
use serde::{Deserialize, Serialize};

use super::Series;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub frame: i32,
    /// The eventual winner's win probability at that frame.
    pub p_winner: f32,
    /// Stocks the winner trailed by then (0 when level or ahead).
    pub stocks_behind: i8,
}

/// The eventual winner's lowest point of the game. `None` unless it fell below 0.35, so a
/// wire-to-wire win has no comeback.
pub fn decisive_moment(series: &Series, frames: &[FrameState], winner_port: u8) -> Option<Moment> {
    let winner_is_lower = winner_port == series.lower_port;
    let (frame, p_winner) = series
        .points
        .iter()
        .map(|&(f, p)| (f, if winner_is_lower { p } else { 1.0 - p }))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    // Written this way so a NaN low point also gives no moment.
    #[allow(clippy::neg_cmp_op_on_partial_ord)]
    if !(p_winner < 0.35) {
        return None;
    }
    let at = frames.iter().find(|f| f.frame == frame)?;
    let (w, l) = if winner_is_lower { (&at.p[0], &at.p[1]) } else { (&at.p[1], &at.p[0]) };
    let behind = (l.stocks as i16 - w.stocks as i16).clamp(0, i8::MAX as i16) as i8;
    Some(Moment { frame, p_winner, stocks_behind: behind })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::game;

    fn series(lower_port: u8, ps: &[f32]) -> Series {
        Series { lower_port, points: ps.iter().enumerate().map(|(i, &p)| (i as i32 * 10 - 123, p)).collect() }
    }

    #[test]
    fn moment_none_for_wire_to_wire() {
        let frames = game(700, (1, 2));
        assert!(decisive_moment(&series(1, &[0.5, 0.6, 0.7, 0.9]), &frames, 1).is_none());
        // Winner is the higher port: its lows are 1 - p.
        assert!(decisive_moment(&series(1, &[0.5, 0.4, 0.3, 0.1]), &frames, 2).is_none());
    }

    #[test]
    fn moment_finds_lowest_point_and_stocks_behind() {
        let mut frames = game(700, (1, 2));
        for f in &mut frames {
            f.p[0].stocks = 1;
            f.p[1].stocks = 3;
        }
        let s = series(1, &[0.5, 0.2, 0.04, 0.3, 0.9]);
        let m = decisive_moment(&s, &frames, 1).unwrap();
        assert_eq!(m.frame, 20 - 123);
        assert!((m.p_winner - 0.04).abs() < 1e-6);
        assert_eq!(m.stocks_behind, 2);
        // The higher port's lowest point is the final 0.9 for the lower port: 1 - 0.9.
        let m2 = decisive_moment(&s, &frames, 2).unwrap();
        assert_eq!(m2.frame, 40 - 123);
        assert!((m2.p_winner - 0.1).abs() < 1e-6);
        assert_eq!(m2.stocks_behind, 0);
    }
}
