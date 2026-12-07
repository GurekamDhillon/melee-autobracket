//! Frame stats and win% moments: per game from the frames, then the player's year.

use stats_engine::year::play::{analyse, play_year, GameFrames, Side, TAKEN_WINDOW};
use stats_engine::year::stats::{GameFacts, Player};
use replay::{FrameState, PlayerFrame};
use stats_engine::winprob::{Series, Swing, SwingKind, WinProb};

fn pf(port: u8, stocks: u8) -> PlayerFrame {
    PlayerFrame {
        port,
        char_id: 2,
        action: 14,
        facing: 1.0,
        shield: 60.0,
        stocks,
        jumps: 2,
        ..Default::default()
    }
}

/// Frames -123..=last; each player's stocks drop by one at each of its `deaths` frames.
fn frames(last: i32, deaths: [&[i32]; 2]) -> Vec<FrameState> {
    (-123..=last)
        .map(|f| {
            let stocks = |d: &[i32]| 4 - d.iter().filter(|&&x| x <= f).count() as u8;
            FrameState {
                frame: f,
                stage: 31,
                p: [pf(1, stocks(deaths[0])), pf(2, stocks(deaths[1]))],
            }
        })
        .collect()
}

#[test]
fn stock_lifetimes_from_frame_zero() {
    let g = analyse(&frames(1000, [&[300, 700], &[500]]), None);
    assert_eq!(g.sides[0].port, 1);
    assert_eq!(g.sides[0].lost, vec![300, 400]);
    assert_eq!(g.sides[0].last, Some(300));
    assert_eq!(g.sides[1].port, 2);
    assert_eq!(g.sides[1].lost, vec![500]);
    assert_eq!(g.sides[1].last, Some(500));
}

#[test]
fn last_stock_lost_has_no_open_stock() {
    let g = analyse(&frames(900, [&[100, 200, 300, 900], &[]]), None);
    assert_eq!(g.sides[0].lost, vec![100, 100, 100, 600]);
    assert_eq!(g.sides[0].last, None);
    assert_eq!(g.sides[1].last, Some(900));
}

/// A stock counts as taken only when its player took damage in the last [`TAKEN_WINDOW`] frames
/// before losing it; otherwise it was a self-destruct.
#[test]
fn self_destructs_are_marked() {
    let mut fs = frames(2000, [&[], &[300, 1200, 1900]]);
    for f in &mut fs {
        // Port 2 is hit from 200 to 290 (then loses a stock at 300), and from 1000 to 1100, more
        // than the window before its loss at 1900 only if the window is shorter than 800.
        if (200..290).contains(&f.frame) || (1000..1100).contains(&f.frame) {
            f.p[1].percent = (f.frame % 100) as f32;
        }
    }
    let g = analyse(&fs, None);
    assert_eq!(g.sides[1].lost, vec![300, 900, 700]);
    // 300: hit 10 frames before. 1200: hit 100 frames before. 1900: last hit 800 frames before.
    const { assert!(TAKEN_WINDOW < 800 && TAKEN_WINDOW > 100) };
    assert_eq!(g.sides[1].damaged, vec![true, true, false]);
    assert!(g.sides[0].damaged.is_empty());
}

#[test]
fn frames_roundtrip_through_bytes() {
    let wp = WinProb::from_bytes(&stats_engine::testkit::winprob_model_bytes(0)).unwrap();
    let mut fs = frames(1500, [&[300, 900], &[600]]);
    for f in &mut fs {
        f.p[0].percent = (f.frame.max(0) % 300) as f32;
        f.p[1].percent = (f.frame.max(0) % 600) as f32 / 3.0;
    }
    for model in [None, Some(&wp)] {
        let g = analyse(&fs, model);
        let b = g.to_bytes();
        assert_eq!(GameFrames::from_bytes(&b), Some(g.clone()));
        assert_eq!(GameFrames::from_bytes(&b[..b.len() - 1]), None);
    }
    assert_eq!(GameFrames::from_bytes(b""), None);
    assert_eq!(GameFrames::from_bytes(b"junk"), None);
}

#[test]
fn no_model_no_series() {
    let g = analyse(&frames(1000, [&[], &[]]), None);
    assert!(g.series.is_none());
    assert!(g.swings.is_empty());
}

#[test]
fn model_gives_series_and_swings_from_winprob() {
    let wp = WinProb::from_bytes(&stats_engine::testkit::winprob_model_bytes(0)).unwrap();
    let fs = frames(1000, [&[300], &[600]]);
    let g = analyse(&fs, Some(&wp));
    let s = g.series.as_ref().expect("series");
    // The winprob crate's own series at Moonwalk's sampling, unchanged.
    assert_eq!(*s, wp.series(&fs, stats_engine::year::play::EVERY).unwrap());
    assert_eq!(
        g.swings,
        stats_engine::winprob::swings(s, &fs, stats_engine::year::play::SWING_MIN_DELTA)
    );
    // Too short for a series: frame stats still come.
    let short = analyse(&frames(200, [&[100], &[]]), Some(&wp));
    assert!(short.series.is_none());
    assert_eq!(short.sides[0].lost, vec![100]);
}

fn player(port: u8, character: u8, code: &str) -> Player {
    Player {
        port,
        character,
        costume: port - 1,
        code: Some(code.to_string()),
        name: String::new(),
    }
}

fn facts(at: &str, me_port: u8, winner: u8) -> GameFacts {
    let them = 3 - me_port;
    let mut players = vec![player(me_port, 2, "ME#1"), player(them, 20, "OP#2")];
    players.sort_by_key(|p| p.port);
    GameFacts {
        start_at: Some(at.to_string()),
        stage: 31,
        last_frame: 1000,
        players,
        winner: Some(winner),
    }
}

fn side(port: u8, lost: &[i32], last: Option<i32>) -> Side {
    Side {
        port,
        lost: lost.to_vec(),
        damaged: vec![true; lost.len()],
        last,
    }
}

fn line(points: &[(i32, f32)]) -> Option<Series> {
    Some(Series {
        lower_port: 1,
        points: points.to_vec(),
    })
}

fn swing(by_port: u8, delta: f32) -> Swing {
    Swing {
        from_frame: 0,
        to_frame: 60,
        by_port,
        kind: SwingKind::Hit,
        delta,
    }
}

/// Game A: ME on port 1, won from 20%. Game B: ME on port 2, lost from 90% (its line is P(port
/// 1), so ME's side is 1 - p). Game C: another year. Game D: no win% line.
fn year() -> Vec<(GameFacts, GameFrames)> {
    vec![
        (
            facts("2026-03-01T10:00:00", 1, 1),
            GameFrames {
                sides: [
                    side(1, &[600], Some(900)),
                    // The 50-frame stock was a self-destruct: not counted as taken fastest.
                    Side {
                        damaged: vec![true, false, true, true],
                        ..side(2, &[100, 50, 200, 300], None)
                    },
                ],
                series: line(&[(-123, 0.5), (60, 0.2), (120, 0.9)]),
                swings: vec![swing(1, 0.3)],
                models: None,
            },
        ),
        (
            facts("2026-03-02T10:00:00", 2, 1),
            GameFrames {
                sides: [side(1, &[700], Some(100)), side(2, &[400, 800], None)],
                series: line(&[(-123, 0.5), (60, 0.1), (120, 0.8)]),
                swings: vec![swing(1, 0.5), swing(2, 0.2)],
                models: None,
            },
        ),
        (
            facts("2025-05-01T10:00:00", 1, 1),
            GameFrames {
                sides: [side(1, &[5], Some(5000)), side(2, &[1], None)],
                series: line(&[(-123, 0.5), (60, 0.01), (120, 0.99)]),
                swings: vec![swing(1, 0.9)],
                models: None,
            },
        ),
        (
            facts("2026-04-01T10:00:00", 1, 2),
            GameFrames {
                sides: [side(1, &[200], None), side(2, &[], Some(50))],
                series: None,
                swings: vec![],
                models: None,
            },
        ),
    ]
}

fn run(y: Option<i32>) -> stats_engine::year::play::PlayYear {
    let data = year();
    let refs: Vec<(&GameFacts, &GameFrames)> = data.iter().map(|(a, b)| (a, b)).collect();
    play_year(&refs, "ME#1", y)
}

#[test]
fn frame_stats_for_the_year() {
    let p = run(Some(2026));
    assert_eq!(p.games, 3);
    // Mine: A [600], B [400, 800], D [200].
    assert_eq!(p.stocks_lost, 4);
    // Theirs: A [100, 50 (a self-destruct, not counted), 200, 300], B [700], D [].
    assert_eq!(p.stocks_taken, 4);
    // Mine lost, plus the stock still alive at the end of a won game (A's 900):
    // (600 + 900 + 400 + 800 + 200) / 5.
    assert_eq!(p.avg_stock, Some(580.0));
    let fastest = p.fastest_taken.unwrap();
    assert_eq!(fastest.frames, 100);
    assert_eq!(
        fastest.game.start_at.as_deref(),
        Some("2026-03-01T10:00:00")
    );
    // Mine, open stocks included: A 600 / 900, B 400 / 800, D 200.
    let longest = p.longest_survived.unwrap();
    assert_eq!(longest.frames, 900);
    assert_eq!(longest.game.character, 2);
    assert_eq!(longest.game.opp_character, 20);
    assert_eq!(longest.game.opponent.as_deref(), Some("OP#2"));
}

#[test]
fn win_moments_from_my_side() {
    let w = run(Some(2026)).win.expect("win%");
    assert_eq!(w.games, 2);
    let c = w.comeback.expect("comeback");
    assert!((c.p - 0.2).abs() < 1e-6, "{}", c.p);
    assert_eq!(c.frame, 60);
    assert_eq!(c.game.won, Some(true));
    assert_eq!(c.line, vec![(-123, 0.5), (60, 0.2), (120, 0.9)]);
    let t = w.throw.expect("throw");
    assert!((t.p - 0.9).abs() < 1e-6, "{}", t.p);
    assert_eq!(t.frame, 60);
    assert_eq!(t.game.won, Some(false));
    // B's line from ME's side (port 2).
    let mine: Vec<f32> = t.line.iter().map(|x| x.1).collect();
    assert!(
        (mine[1] - 0.9).abs() < 1e-6 && (mine[2] - 0.2).abs() < 1e-6,
        "{mine:?}"
    );
    // The biggest swing ME made: A's 0.3 (B's 0.5 was the opponent's).
    let s = w.swing.expect("swing");
    assert!((s.p - 0.3).abs() < 1e-6);
    assert_eq!((s.frame, s.to_frame), (0, Some(60)));
    assert_eq!(s.game.start_at.as_deref(), Some("2026-03-01T10:00:00"));
    // Lows: A 0.2, B 0.2 (1 - 0.8), both March.
    assert_eq!(w.months.len(), 1);
    assert_eq!(w.months[0].month, "2026-03");
    assert_eq!(w.months[0].games, 2);
    assert!((w.months[0].avg_low - 0.2).abs() < 1e-6);
}

/// The month's average low counts decided games only, like the comeback and the throw.
#[test]
fn month_lows_skip_games_without_a_result() {
    let mut data = year();
    let mut undecided = data[0].clone();
    undecided.0.winner = None;
    undecided.1.series = line(&[(-123, 0.5), (60, 0.0), (120, 0.5)]);
    data.push(undecided);
    let refs: Vec<(&GameFacts, &GameFrames)> = data.iter().map(|(a, b)| (a, b)).collect();
    let w = play_year(&refs, "ME#1", Some(2026)).win.unwrap();
    assert_eq!(w.games, 3);
    assert_eq!(w.months.len(), 1);
    assert_eq!(w.months[0].games, 2);
    assert!((w.months[0].avg_low - 0.2).abs() < 1e-6);
}

#[test]
fn all_time_includes_other_years() {
    let p = run(None);
    assert_eq!(p.games, 4);
    let w = p.win.unwrap();
    assert!((w.comeback.unwrap().p - 0.01).abs() < 1e-6);
    assert_eq!(w.months.len(), 2);
    assert_eq!(p.fastest_taken.unwrap().frames, 1);
}

#[test]
fn no_lines_no_win_section() {
    let data = year();
    let refs: Vec<(&GameFacts, &GameFrames)> = data[3..].iter().map(|(a, b)| (a, b)).collect();
    let p = play_year(&refs, "ME#1", Some(2026));
    assert_eq!(p.games, 1);
    assert!(p.win.is_none());
    let j = p.to_json();
    assert!(j.contains("\"win\":null"), "{j}");
}

#[test]
fn json_shape() {
    let j = run(Some(2026)).to_json();
    for key in [
        "\"games\":3",
        "\"stocksLost\":4",
        "\"stocksTaken\":4",
        "\"avgStock\":580",
        "\"fastestTaken\":{\"frames\":100,",
        "\"longestSurvived\":{\"frames\":900,",
        "\"comeback\":{\"p\":0.2",
        "\"throw\":{\"p\":0.9",
        "\"swing\":{\"p\":0.3",
        "\"oppCharacter\":20",
        "\"line\":[[-123,0.5],[60,0.2],[120,0.9]]",
        "\"months\":[{\"month\":\"2026-03\",\"games\":2,\"avgLow\":0.2}]",
    ] {
        assert!(j.contains(key), "{key} not in {j}");
    }
}
