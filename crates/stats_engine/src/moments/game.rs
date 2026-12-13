//! The game-shape detectors: comeback, clutch, four stock (these need a winner), survival and
//! recovery.

use replay::FrameState;

use super::{offstage, stage_edge, GameInfo, Kind, Moment, COMEBACK_CAP};
use crate::analyse::{danger_points, Models, DANGER_LINE};
use crate::conversions::Conversion;
use crate::winprob::Series;

/// A comeback by win%: the winner's chance fell below this (the recap's floor).
pub const COMEBACK_FLOOR: f32 = 0.35;
/// A comeback by stocks: the winner trailed by at least this many.
pub const COMEBACK_STOCKS: i32 = 2;
/// Survival: danger at or over [`DANGER_LINE`] for at least this many frames...
pub const SURVIVAL_RUN: i32 = 60;
/// ...and the stock is still there this many frames after (3 s).
pub const SURVIVAL_AFTER: i32 = 180;
/// Survival by escape: a conversion the punish model gave at least this P(kill) at its start,
/// which ended without a kill.
pub const SURVIVAL_ESCAPE: f32 = 0.5;

pub(super) fn all(
    frames: &[FrameState],
    convs: &[Conversion],
    models: &Models,
    series: Option<&Series>,
    info: &GameInfo,
) -> Vec<Moment> {
    let mut out = Vec::new();
    if let Some(w) = winner_side(frames, info) {
        out.extend(comeback(frames, w, series));
        out.extend(clutch(frames, convs, w));
        out.extend(four_stock(frames, w, info));
    }
    for side in 0..2 {
        out.extend(survival(frames, convs, models, side));
        out.extend(recovery(frames, side));
    }
    out
}

/// The recap's turning point (the old `winprob::decisive_moment` shape), from the library's
/// comeback: the winner's low point, its win% there and the stocks it trailed by.
pub fn turning_point(frames: &[FrameState], series: &Series, info: &GameInfo) -> Option<crate::winprob::Moment> {
    let w = winner_side(frames, info)?;
    let c = comeback(frames, w, Some(series))?;
    let winner_is_lower = port(frames, w) == series.lower_port;
    let i = series.points.partition_point(|&(f, _)| f <= c.focus).checked_sub(1)?;
    let p = series.points[i].1;
    let p_winner = if winner_is_lower { p } else { 1.0 - p };
    let at = &frames[frames.partition_point(|f| f.frame < c.focus).min(frames.len() - 1)];
    let behind = (i16::from(at.p[1 - w].stocks) - i16::from(at.p[w].stocks)).clamp(0, i16::from(i8::MAX)) as i8;
    Some(crate::winprob::Moment { frame: c.focus, p_winner, stocks_behind: behind })
}

/// The winner's port from the last frame: the one side left with stocks when the other has
/// none. `None` otherwise (LRAS, a timeout, a file cut short).
pub fn winner_from_frames(frames: &[FrameState]) -> Option<u8> {
    let last = frames.last()?;
    match (last.p[0].stocks, last.p[1].stocks) {
        (0, b) if b > 0 => Some(last.p[1].port),
        (a, 0) if a > 0 => Some(last.p[0].port),
        _ => None,
    }
}

/// The winner's side (0 or 1), when the game has a winner.
fn winner_side(frames: &[FrameState], info: &GameInfo) -> Option<usize> {
    let port = info.winner_port?;
    frames.first()?.p.iter().position(|p| p.port == port)
}

fn port(frames: &[FrameState], side: usize) -> u8 {
    frames[0].p[side].port
}

/// The winner trailed by 2+ stocks, or (with a series) its win% fell under the floor. The span
/// runs from its low point to the stock that levels the count (or the loser's next stock
/// lost), at most [`COMEBACK_CAP`] frames, keeping the end.
fn comeback(frames: &[FrameState], w: usize, series: Option<&Series>) -> Option<Moment> {
    let l = 1 - w;
    let deficit = |f: &FrameState| i32::from(f.p[l].stocks) - i32::from(f.p[w].stocks);
    // The first frame of the largest stock deficit.
    let (mut low, mut most) = (0usize, i32::MIN);
    for (i, f) in frames.iter().enumerate() {
        if deficit(f) > most {
            (low, most) = (i, deficit(f));
        }
    }
    let mut raw = most.max(0) as f32;
    let by_stocks = most >= COMEBACK_STOCKS;
    let mut by_series = false;
    if let Some(s) = series {
        let winner_is_lower = port(frames, w) == s.lower_port;
        let p_w = |p: f32| if winner_is_lower { p } else { 1.0 - p };
        if let Some(&(frame, p)) = s.points.iter().min_by(|a, b| p_w(a.1).total_cmp(&p_w(b.1))) {
            let p = p_w(p);
            if p < COMEBACK_FLOOR {
                by_series = true;
                raw += COMEBACK_FLOOR - p;
                if !by_stocks {
                    low = frames.partition_point(|f| f.frame < frame).min(frames.len() - 1);
                }
            }
        }
    }
    if !by_stocks && !by_series {
        return None;
    }
    // The end: the first loser stock drop after the low point that leaves the count level or
    // better for the winner; else the loser's next stock drop; else the last frame.
    let drops: Vec<usize> =
        (low + 1..frames.len()).filter(|&i| frames[i].p[l].stocks < frames[i - 1].p[l].stocks).collect();
    let end = drops
        .iter()
        .copied()
        .find(|&i| deficit(&frames[i]) <= 0)
        .or(drops.first().copied())
        .unwrap_or(frames.len() - 1);
    let to = frames[end].frame;
    let from = frames[low].frame.max(to - COMEBACK_CAP);
    Some(Moment { kind: Kind::Comeback, from, to, focus: frames[low].frame, by_port: port(frames, w), raw })
}

/// Both on their last stock and the winner at the higher percent when that began. The span is
/// the final exchange: the winner's last conversion on the loser to the end.
fn clutch(frames: &[FrameState], convs: &[Conversion], w: usize) -> Option<Moment> {
    let l = 1 - w;
    let start = frames.iter().position(|f| f.p[w].stocks == 1 && f.p[l].stocks == 1)?;
    let gap = frames[start].p[w].percent - frames[start].p[l].percent;
    if gap <= 0.0 {
        return None;
    }
    let last = frames[frames.len() - 1].frame;
    let from = convs
        .iter()
        .filter(|c| c.attacker == w && c.start_frame >= frames[start].frame)
        .map(|c| c.start_frame)
        .next_back()
        .unwrap_or(frames[start].frame);
    Some(Moment { kind: Kind::Clutch, from, to: last, focus: last, by_port: port(frames, w), raw: gap / 100.0 })
}

/// The winner ended with every starting stock. Card-first: the span is the whole game.
fn four_stock(frames: &[FrameState], w: usize, info: &GameInfo) -> Option<Moment> {
    let end = frames.last()?;
    if info.start_stocks == 0 || end.p[w].stocks != info.start_stocks {
        return None;
    }
    let (from, to) = (frames[0].frame.max(0), end.frame);
    Some(Moment { kind: Kind::FourStock, from, to, focus: to, by_port: port(frames, w), raw: 1.0 })
}

/// Lived through danger at or over the line for [`SURVIVAL_RUN`]+ frames (the stock still there
/// [`SURVIVAL_AFTER`] frames later; raw = the peak), or escaped a conversion the punish model
/// gave P(kill) >= [`SURVIVAL_ESCAPE`] at its start (raw = that P).
fn survival(frames: &[FrameState], convs: &[Conversion], models: &Models, side: usize) -> Vec<Moment> {
    let mut out = Vec::new();
    let by_port = port(frames, side);
    let stocks_at = |frame: i32| {
        let i = frames.partition_point(|f| f.frame < frame).min(frames.len() - 1);
        frames[i].p[side].stocks
    };
    let last = frames[frames.len() - 1].frame;
    if let Some(m) = &models.danger {
        let series = m.series(frames, side, &danger_points(frames));
        let mut i = 0;
        while i < series.len() {
            if series[i].1 < DANGER_LINE {
                i += 1;
                continue;
            }
            let mut j = i;
            while j + 1 < series.len() && series[j + 1].1 >= DANGER_LINE {
                j += 1;
            }
            let (from, to) = (series[i].0, series[j].0);
            let peak = series[i..=j].iter().copied().fold((from, f32::MIN), |b, p| if p.1 > b.1 { p } else { b });
            let kept = stocks_at((to + SURVIVAL_AFTER).min(last)) == stocks_at(from);
            if to - from >= SURVIVAL_RUN && kept {
                out.push(Moment { kind: Kind::Survival, from, to, focus: peak.0, by_port, raw: peak.1 });
            }
            i = j + 1;
        }
    }
    if let Some(m) = &models.punish {
        for c in convs.iter().filter(|c| c.victim == side && !c.did_kill) {
            let Some(end) = c.end_frame else { continue };
            let i = frames.partition_point(|f| f.frame < c.start_frame).saturating_sub(1);
            let p = m.predict(&frames[i], c.attacker).1;
            let kept = stocks_at((end + SURVIVAL_AFTER).min(last)) == stocks_at(c.start_frame);
            let covered = out.iter().any(|o| o.from <= end && c.start_frame <= o.to);
            if p >= SURVIVAL_ESCAPE && kept && !covered {
                out.push(Moment { kind: Kind::Survival, from: c.start_frame, to: end, focus: c.start_frame, by_port, raw: p });
            }
        }
    }
    out
}

/// Offstage, below ledge height with no jumps left, hit at least once while offstage, and back
/// on a grounded onstage frame on the same stock. raw = the depth below the ledge / 100.
fn recovery(frames: &[FrameState], side: usize) -> Vec<Moment> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < frames.len() {
        if !offstage(&frames[i].p[side], frames[i].stage) {
            i += 1;
            continue;
        }
        let start = i;
        let stocks = frames[i].p[side].stocks;
        // A stretch that begins on the frame a stock was lost is the old stock's end.
        let fresh = start > 0 && frames[start - 1].p[side].stocks != stocks;
        let (mut hit, mut low, mut deepest) = (false, start, f32::MAX);
        let mut landed = None;
        while i < frames.len() && frames[i].p[side].stocks == stocks {
            let f = &frames[i];
            let p = &f.p[side];
            if offstage(p, f.stage) {
                hit |= p.hitstun > 0.0;
                if p.jumps == 0 && p.y < 0.0 && p.y < deepest {
                    (low, deepest) = (i, p.y);
                }
            } else if !p.airborne && p.x.abs() <= stage_edge(f.stage) {
                landed = Some(i);
                break;
            }
            i += 1;
        }
        if let (Some(end), true, true, false) = (landed, hit, deepest < 0.0, fresh) {
            out.push(Moment {
                kind: Kind::Recovery,
                from: frames[start].frame,
                to: frames[end].frame,
                focus: frames[low].frame,
                by_port: port(frames, side),
                raw: -deepest / 100.0,
            });
        }
        // A stock lost offstage: move past the drop. A landing: carry on after it.
        i = i.max(start + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::test_util::G;
    use super::super::{find, GameInfo, Kind, Moment};
    use crate::analyse::Models;
    use crate::winprob::Series;

    fn found(g: &G, models: &Models, series: Option<&Series>, winner: Option<u8>) -> Vec<Moment> {
        find(g.frames(), models, series, &GameInfo { start_stocks: 4, winner_port: winner })
    }

    fn of(ms: &[Moment], k: Kind) -> Vec<Moment> {
        ms.iter().filter(|m| m.kind == k).cloned().collect()
    }

    /// Port 1 loses two stocks (frames 100, 300), then port 2 loses four (500..1100); port 1 wins.
    fn two_down_win() -> G {
        let mut g = G::new(1200).kill(0, 100).kill(0, 300);
        for at in [500, 700, 900, 1100] {
            g = g.kill(1, at);
        }
        g
    }

    #[test]
    fn comeback_from_two_stocks_down() {
        let ms = found(&two_down_win(), &Models::default(), None, Some(1));
        let c = of(&ms, Kind::Comeback);
        assert_eq!(c.len(), 1, "{ms:?}");
        let c = &c[0];
        assert_eq!(c.by_port, 1);
        // Low point: the second stock lost (frame 300); the count is level again at 700.
        assert_eq!((c.focus, c.from, c.to), (300, 300, 700));
        assert_eq!(c.raw, 2.0);
        // A win from the front: no comeback.
        let ahead = G::new(600).kill(1, 100).kill(1, 300);
        assert!(of(&found(&ahead, &Models::default(), None, Some(1)), Kind::Comeback).is_empty());
    }

    #[test]
    fn comeback_span_is_capped_keeping_the_end() {
        let mut g = G::new(2000).kill(0, 100).kill(0, 200);
        for at in [500, 1500] {
            g = g.kill(1, at);
        }
        let c = of(&found(&g, &Models::default(), None, Some(1)), Kind::Comeback);
        assert_eq!((c[0].from, c[0].to), (1500 - 480, 1500));
    }

    #[test]
    fn comeback_by_winprob_floor() {
        // Port 2 wins on even stocks after its win% (1 - p of the lower port) fell to 0.2.
        let g = G::new(600).kill(0, 400);
        let series = Series { lower_port: 1, points: vec![(0, 0.5), (100, 0.8), (200, 0.6), (300, 0.3)] };
        let ms = found(&g, &Models::default(), Some(&series), Some(2));
        let c = of(&ms, Kind::Comeback);
        assert_eq!(c.len(), 1, "{ms:?}");
        assert_eq!((c[0].focus, c[0].to, c[0].by_port), (100, 400, 2));
        assert!((c[0].raw - 0.15).abs() < 1e-6);
        // No series, no stock deficit: none.
        assert!(of(&found(&g, &Models::default(), None, Some(2)), Kind::Comeback).is_empty());
    }

    #[test]
    fn turning_point_keeps_the_recap_shape() {
        let g = two_down_win();
        // Port 1 (lower) wins; its win% bottoms at 0.1 on frame 300.
        let series = Series { lower_port: 1, points: vec![(0, 0.5), (200, 0.3), (300, 0.1), (800, 0.9)] };
        let info = GameInfo { start_stocks: 4, winner_port: Some(1) };
        let t = super::turning_point(g.frames(), &series, &info).unwrap();
        assert_eq!((t.frame, t.stocks_behind), (300, 2));
        assert!((t.p_winner - 0.1).abs() < 1e-6);
        // A wire-to-wire win has none.
        let ahead = G::new(600).kill(1, 100);
        let flat = Series { lower_port: 1, points: vec![(0, 0.5), (300, 0.8)] };
        assert!(super::turning_point(ahead.frames(), &flat, &info).is_none());
        assert_eq!(super::winner_from_frames(g.frames()), Some(1));
        assert_eq!(super::winner_from_frames(G::new(10).frames()), None);
    }

    #[test]
    fn clutch_last_stock_higher_percent() {
        // Both reach their last stock at frame 300; port 1 is then at 120%, port 2 at 40%.
        let mut g = G::new(800);
        for at in [100, 200, 300] {
            g = g.kill(0, at).kill(1, at);
        }
        let g = g.set(0, 300, 799, |p, _| p.percent = 120.0).set(1, 300, 799, |p, _| p.percent = 40.0);
        let g = g.hits(1, 600, 3, 30.0, 0x41).kill(1, 700);
        let c = of(&found(&g, &Models::default(), None, Some(1)), Kind::Clutch);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].from, c[0].to, c[0].by_port), (600, 799, 1));
        assert!((c[0].raw - 0.8).abs() < 1e-6);
        // The lower-percent player winning is no clutch.
        assert!(of(&found(&g, &Models::default(), None, Some(2)), Kind::Clutch).is_empty());
    }

    #[test]
    fn four_stock_whole_game() {
        let mut g = G::new(1000);
        for at in [100, 300, 500, 700] {
            g = g.kill(1, at);
        }
        let ms = found(&g, &Models::default(), None, Some(1));
        let f = of(&ms, Kind::FourStock);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].from, f[0].to, f[0].by_port), (0, 999, 1));
        assert!(of(&found(&g.kill(0, 800), &Models::default(), None, Some(1)), Kind::FourStock).is_empty());
    }

    #[test]
    fn survival_with_constant_danger() {
        let mut models = Models::default();
        models.set("danger", &crate::testkit::constant_danger(5.0)).unwrap();
        // Port 1 keeps its stock through the danger; port 2 loses one at frame 400.
        let g = G::new(600).kill(1, 400);
        let s = of(&found(&g, &models, None, None), Kind::Survival);
        assert_eq!(s.iter().map(|m| m.by_port).collect::<Vec<_>>(), [1], "{s:?}");
        assert!(s[0].raw > 0.99);
        // Danger under the line: nothing.
        let mut calm = Models::default();
        calm.set("danger", &crate::testkit::constant_danger(-5.0)).unwrap();
        assert!(of(&found(&g, &calm, None, None), Kind::Survival).is_empty());
    }

    #[test]
    fn recovery_without_jumps_under_attack() {
        // Port 2 is knocked offstage (hit at 100), sinks to y = -40 with no jumps, lands at 200.
        let base = G::new(400)
            .set(1, 100, 199, |p, f| {
                p.x = 110.0;
                p.y = -((f - 100) as f32).min(40.0);
                p.airborne = true;
                p.jumps = 0;
            })
            .set(1, 100, 110, |p, _| p.hitstun = 10.0)
            .set(1, 200, 399, |p, _| p.x = 70.0);
        let r = of(&found(&base, &Models::default(), None, None), Kind::Recovery);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!((r[0].from, r[0].to, r[0].by_port), (100, 200, 2));
        assert!((r[0].raw - 0.4).abs() < 1e-6);
        // Not hit while offstage: no recovery moment.
        let calm = base.set(1, 100, 110, |p, _| p.hitstun = 0.0);
        assert!(of(&found(&calm, &Models::default(), None, None), Kind::Recovery).is_empty());
        // Lost the stock offstage: none.
        let lost = G::new(400)
            .set(1, 100, 199, |p, _| {
                p.x = 110.0;
                p.y = -30.0;
                p.airborne = true;
                p.jumps = 0;
                p.hitstun = 5.0;
            })
            .kill(1, 199);
        assert!(of(&found(&lost, &Models::default(), None, None), Kind::Recovery).is_empty());
    }

    #[test]
    fn no_winner_no_result_moments() {
        // Two stocks down and the opponent loses four, but no winner (LRAS): no result moments.
        let ms = found(&two_down_win(), &Models::default(), None, None);
        for k in [Kind::Comeback, Kind::Clutch, Kind::FourStock] {
            assert!(of(&ms, k).is_empty(), "{k:?}");
        }
        // A game with no kill at all and no winner: nothing of those kinds either.
        let ms = found(&G::new(600), &Models::default(), None, None);
        assert!(ms.iter().all(|m| !matches!(m.kind, Kind::Comeback | Kind::Clutch | Kind::FourStock)));
    }
}
