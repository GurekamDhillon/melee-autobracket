//! The automatic picker (spec "Picking automatic moments" and "Builder-check resolutions":
//! Kills): the top moments of a counted set, from the win% swings the recap worker already
//! stored per game (`game_winprob.swings_json`). Replays are never parsed here. A swing of kind
//! `Stock` covers each kill, so there are no separate kill candidates.
//!
//! Each swing by one of the set's two ports is a [`Candidate`] with a [`swing_window`] and a
//! [`score`]; overlapping candidates of one game [`merge`]; [`top`] keeps [`KEEP_PER_SET`], at
//! most [`KEEP_PER_GAME`] from one game.
//!
//! The spec's "bonus for kills at high percent" cannot be computed: stored swings carry no
//! percent. A `Stock` swing gets a flat [`STOCK_BONUS`] instead (plan Task 4).

use winprob::{Swing, SwingKind};

use crate::clips::FIRST_FRAME;

/// Frames of padding before a swing starts and after it ends.
pub const PAD: i32 = 90;
/// The longest clip, in frames (8 s).
pub const CAP: i32 = crate::clips::CAP;
/// Automatic clips kept per set.
pub const KEEP_PER_SET: usize = 3;
/// Automatic clips kept from one game.
pub const KEEP_PER_GAME: usize = 2;
/// Added to a `Stock` swing's score (a kill).
pub const STOCK_BONUS: f32 = 0.05;
/// Added to the set-deciding stock's score.
pub const DECIDER_BONUS: f32 = 0.10;
/// A `Stock` swing of the set's last game ending this close to the game's end takes the set.
pub const DECIDER_TAIL: i32 = 120;

/// One counted game's stored swings, with what the picker needs to read them.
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
    /// It holds a kill (a `Stock` swing).
    pub kill: bool,
}

/// `len` frames centred on `centre`.
fn centred(centre: i32, len: i32) -> (i32, i32) {
    let from = centre - len / 2;
    (from, from + len)
}

/// The frames of swing `s`'s clip: [`PAD`] before it starts to [`PAD`] after it ends; when that
/// is longer than [`CAP`], [`CAP`] frames centred on the swing's centre. Clamped to the game
/// (`FIRST_FRAME ..= last_frame`).
pub fn swing_window(s: &Swing, last_frame: i32) -> (i32, i32) {
    let (mut from, mut to) = (s.from_frame.saturating_sub(PAD), s.to_frame.saturating_add(PAD));
    if to - from > CAP {
        (from, to) = centred(s.from_frame + (s.to_frame - s.from_frame) / 2, CAP);
    }
    (from.max(FIRST_FRAME), to.min(last_frame))
}

/// Swing `s`'s score: the size of the win% change, plus [`STOCK_BONUS`] for a kill and
/// [`DECIDER_BONUS`] for the set-deciding stock.
pub fn score(s: &Swing, decider: bool) -> f32 {
    let mut v = s.delta.abs();
    if s.kind == SwingKind::Stock {
        v += STOCK_BONUS;
    }
    if decider {
        v += DECIDER_BONUS;
    }
    v
}

/// One candidate per swing of game `g` made by `port_a` (side 0) or `port_b` (side 1); swings by
/// any other port are skipped.
pub fn candidates(g: &GameSwings) -> Vec<Candidate> {
    g.swings
        .iter()
        .filter_map(|s| {
            let side = if s.by_port == g.port_a {
                0
            } else if s.by_port == g.port_b {
                1
            } else {
                return None;
            };
            let kill = s.kind == SwingKind::Stock;
            let decider = g.last_game && kill && s.to_frame >= g.last_frame - DECIDER_TAIL;
            let (from, to) = swing_window(s, g.last_frame);
            Some(Candidate { game_id: g.game_id, game_no: g.game_no, side, from, to, score: score(s, decider), kill })
        })
        .collect()
}

/// Merges overlapping candidates of the same game: the score is the sum, `kill` any, the side
/// the best-scoring member's, the window the union, cut to [`CAP`] frames around the
/// best-scoring member's centre (kept inside the union).
pub fn merge(mut c: Vec<Candidate>) -> Vec<Candidate> {
    c.sort_by(|x, y| (x.game_no, x.game_id, x.from, x.to).cmp(&(y.game_no, y.game_id, y.from, y.to)));
    let mut out: Vec<Candidate> = Vec::new();
    // The best member of the last group in `out`.
    let mut best: Option<Candidate> = None;
    for k in c {
        match (out.last_mut(), best.as_mut()) {
            (Some(cur), Some(b)) if cur.game_id == k.game_id && k.from <= cur.to => {
                cur.to = cur.to.max(k.to);
                cur.score += k.score;
                cur.kill |= k.kill;
                if k.score > b.score {
                    *b = k;
                }
                cur.side = b.side;
            }
            _ => {
                if let (Some(cur), Some(b)) = (out.last_mut(), best.as_ref()) {
                    recap(cur, b);
                }
                best = Some(k.clone());
                out.push(k);
            }
        }
    }
    if let (Some(cur), Some(b)) = (out.last_mut(), best.as_ref()) {
        recap(cur, b);
    }
    out
}

/// Cuts a merged window longer than [`CAP`] to [`CAP`] frames around `best`'s centre, inside the
/// union.
fn recap(cur: &mut Candidate, best: &Candidate) {
    if cur.to - cur.from <= CAP {
        return;
    }
    let (mut from, mut to) = centred(best.from + (best.to - best.from) / 2, CAP);
    if from < cur.from {
        (from, to) = (cur.from, cur.from + CAP);
    } else if to > cur.to {
        (from, to) = (cur.to - CAP, cur.to);
    }
    (cur.from, cur.to) = (from, to);
}

/// The kept candidates: by score (highest first), then game number, then start; at most
/// [`KEEP_PER_GAME`] from one game and [`KEEP_PER_SET`] in all.
pub fn top(mut c: Vec<Candidate>) -> Vec<Candidate> {
    c.sort_by(|x, y| {
        y.score.total_cmp(&x.score).then(x.game_no.cmp(&y.game_no)).then(x.from.cmp(&y.from))
    });
    let mut out: Vec<Candidate> = Vec::new();
    for k in c {
        if out.len() == KEEP_PER_SET {
            break;
        }
        if out.iter().filter(|o| o.game_id == k.game_id).count() < KEEP_PER_GAME {
            out.push(k);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sw(from: i32, to: i32, port: u8, kind: SwingKind, delta: f32) -> Swing {
        Swing { from_frame: from, to_frame: to, by_port: port, kind, delta }
    }

    fn game(id: i64, swings: Vec<Swing>) -> GameSwings {
        GameSwings { game_id: id, game_no: id, port_a: 1, port_b: 2, last_frame: 9000, last_game: false, swings }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn windows_pad_ninety_and_cap_around_the_centre() {
        let s = |f, t| sw(f, t, 1, SwingKind::Hit, 0.1);
        assert_eq!(swing_window(&s(1000, 1100), 9000), (910, 1190));
        assert_eq!(swing_window(&s(1000, 1500), 9000), (1010, 1490));
        assert_eq!(swing_window(&s(-120, -100), 9000).0, -123);
        assert_eq!(swing_window(&s(8900, 8990), 9000).1, 9000);
    }

    #[test]
    fn scores_add_the_stock_and_decider_bonuses() {
        assert!(close(score(&sw(0, 1, 1, SwingKind::Hit, 0.2), false), 0.2));
        assert!(close(score(&sw(0, 1, 1, SwingKind::Stock, 0.2), false), 0.25));
        assert!(close(score(&sw(0, 1, 1, SwingKind::Stock, -0.2), true), 0.35));
    }

    #[test]
    fn the_decider_is_the_last_games_last_stock() {
        let mut g = game(3, vec![sw(8850, 8900, 1, SwingKind::Stock, 0.2), sw(100, 200, 1, SwingKind::Stock, 0.2)]);
        g.last_game = true;
        let c = candidates(&g);
        assert!(close(c[0].score, 0.35), "{c:?}");
        assert!(close(c[1].score, 0.25), "{c:?}");
        g.last_game = false;
        assert!(close(candidates(&g)[0].score, 0.25));
    }

    #[test]
    fn overlaps_merge_and_keep_the_best_side() {
        let g = game(
            1,
            vec![
                sw(1000, 1050, 2, SwingKind::Hit, 0.1),
                sw(1100, 1150, 1, SwingKind::Stock, 0.3),
                sw(5000, 5050, 2, SwingKind::Hit, 0.2),
            ],
        );
        let m = merge(candidates(&g));
        assert_eq!(m.len(), 2, "{m:?}");
        assert!(close(m[0].score, 0.45), "{m:?}");
        assert!(m[0].kill);
        assert_eq!(m[0].side, 0);
        assert_eq!((m[0].from, m[0].to), (910, 1240));
        assert_eq!((m[1].from, m[1].to, m[1].side, m[1].kill), (4910, 5140, 1, false));
    }

    #[test]
    fn a_long_merge_is_cut_around_the_best_member() {
        // 910..1190, 1110..1390, 1310..1590 chain into 910..1590 (680 frames); the best is the middle.
        let g = game(
            1,
            vec![
                sw(1000, 1100, 1, SwingKind::Hit, 0.1),
                sw(1200, 1300, 1, SwingKind::Hit, 0.5),
                sw(1400, 1500, 1, SwingKind::Hit, 0.1),
            ],
        );
        let m = merge(candidates(&g));
        assert_eq!(m.len(), 1);
        assert_eq!((m[0].from, m[0].to), (1010, 1490));
        // Near the union's start the cut window stays inside the union.
        let g = game(
            1,
            vec![
                sw(1000, 1100, 1, SwingKind::Hit, 0.9),
                sw(1200, 1300, 1, SwingKind::Hit, 0.1),
                sw(1400, 1500, 1, SwingKind::Hit, 0.1),
            ],
        );
        let m = merge(candidates(&g));
        assert_eq!((m[0].from, m[0].to), (910, 1390));
    }

    #[test]
    fn different_games_never_merge() {
        let mut c = candidates(&game(1, vec![sw(1000, 1050, 1, SwingKind::Hit, 0.1)]));
        c.extend(candidates(&game(2, vec![sw(1000, 1050, 1, SwingKind::Hit, 0.1)])));
        assert_eq!(merge(c).len(), 2);
    }

    #[test]
    fn top_three_per_set_at_most_two_per_game() {
        let mut c = candidates(&game(
            1,
            vec![
                sw(1000, 1010, 1, SwingKind::Hit, 0.9),
                sw(3000, 3010, 1, SwingKind::Hit, 0.8),
                sw(5000, 5010, 1, SwingKind::Hit, 0.7),
            ],
        ));
        c.extend(candidates(&game(2, vec![sw(1000, 1010, 2, SwingKind::Hit, 0.1)])));
        let t = top(merge(c));
        let scores: Vec<f32> = t.iter().map(|k| k.score).collect();
        assert_eq!(scores.len(), 3);
        assert!(close(scores[0], 0.9) && close(scores[1], 0.8) && close(scores[2], 0.1), "{scores:?}");
    }

    #[test]
    fn swings_by_an_unknown_port_are_skipped() {
        let g = game(1, vec![sw(1000, 1010, 3, SwingKind::Stock, 0.9), sw(2000, 2010, 2, SwingKind::Hit, 0.1)]);
        let c = candidates(&g);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].side, 1);
    }
}
