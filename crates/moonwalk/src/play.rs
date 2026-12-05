//! The frame pass: what a whole replay adds to its facts (stock lifetimes and, with the model,
//! the win% line), and the player's year from it (frame stats and win% moments).
//!
//! The win% maths is the `winprob` crate's, unchanged: [`WinProb::series`] sampled every
//! [`EVERY`] frames and [`winprob::swings`] at [`SWING_MIN_DELTA`], as the ladder recaps use them.

use std::collections::BTreeMap;

use replay::FrameState;
use winprob::{Series, Swing, WinProb};

use crate::stats::{js, list, opt_bool, opt_js, GameFacts, Player};

/// The win% line's sampling, in frames (the ladder's recaps use 10; a year of games in the
/// browser needs fewer evaluations, and half a second still finds each game's low).
pub const EVERY: usize = 30;
/// The smallest swing kept, as on the ladder.
pub const SWING_MIN_DELTA: f32 = 0.08;

/// One player's stocks in one game, in frames from frame 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub port: u8,
    /// How long each stock lost lasted, in order.
    pub lost: Vec<i32>,
    /// The stock still alive at the end, and how long it had lasted.
    pub last: Option<i32>,
}

/// What the frame pass learns from one 1v1 replay.
#[derive(Debug, Clone, PartialEq)]
pub struct GameFrames {
    /// Lower port first.
    pub sides: [Side; 2],
    /// P(lower port wins), when a model is loaded and the game is long enough.
    pub series: Option<Series>,
    /// Every player's swings in that line.
    pub swings: Vec<Swing>,
}

/// Stock lifetimes, and the win% line when `model` is given.
pub fn analyse(frames: &[FrameState], model: Option<&WinProb>) -> GameFrames {
    let side = |i: usize| {
        let mut lost = Vec::new();
        let mut start = 0;
        let mut stocks: Option<u8> = None;
        let mut end = 0;
        for f in frames.iter().filter(|f| f.frame >= 0) {
            let now = f.p[i].stocks;
            if let Some(before) = stocks {
                if now < before {
                    lost.push(f.frame - start);
                    start = f.frame;
                }
            }
            stocks = Some(now);
            end = f.frame;
        }
        let port = frames.first().map_or(0, |f| f.p[i].port);
        let last = stocks.filter(|&s| s > 0).map(|_| end - start);
        Side { port, lost, last }
    };
    let series = model.and_then(|m| m.series(frames, EVERY));
    let swings = series
        .as_ref()
        .map(|s| winprob::swings(s, frames, SWING_MIN_DELTA))
        .unwrap_or_default();
    GameFrames {
        sides: [side(0), side(1)],
        series,
        swings,
    }
}

/// [`analyse`] on a whole replay file; `None` unless it is a 1v1 with per-frame data.
pub fn analyse_file(file: &[u8], model: Option<&WinProb>) -> Option<GameFrames> {
    let frames = replay::frames(file).ok()?;
    if frames.is_empty() {
        return None;
    }
    Some(analyse(&frames, model))
}

/// Which game a stat or moment comes from, from the player's side.
#[derive(Debug, Clone, PartialEq)]
pub struct GameRef {
    pub start_at: Option<String>,
    pub stage: u16,
    pub character: u8,
    pub costume: u8,
    pub opp_character: u8,
    pub opp_costume: u8,
    pub opponent: Option<String>,
    pub won: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StockFact {
    pub frames: i32,
    pub game: GameRef,
}

/// A point (or, for a swing, a stretch) of one game's win% line, from the player's side.
#[derive(Debug, Clone, PartialEq)]
pub struct WinMoment {
    /// The player's win% there; for a swing, the win% it gained.
    pub p: f32,
    pub frame: i32,
    /// A swing's last frame.
    pub to_frame: Option<i32>,
    pub game: GameRef,
    /// The game's line, the player's win% by frame.
    pub line: Vec<(i32, f32)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonthLow {
    pub month: String,
    pub games: u32,
    /// The average of the player's lowest win% in each game.
    pub avg_low: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WinYear {
    /// Games with a win% line.
    pub games: u32,
    /// The lowest win% in a game the player won.
    pub comeback: Option<WinMoment>,
    /// The highest win% in a game the player lost.
    pub throw: Option<WinMoment>,
    /// The biggest swing the player made.
    pub swing: Option<WinMoment>,
    pub months: Vec<MonthLow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayYear {
    /// Games read whole.
    pub games: u32,
    pub stocks_lost: u32,
    pub stocks_taken: u32,
    /// The average life of the player's stocks lost, in frames.
    pub avg_stock: Option<f64>,
    /// The shortest stock the opponent lost.
    pub fastest_taken: Option<StockFact>,
    /// The player's longest stock, lost or still alive at the end.
    pub longest_survived: Option<StockFact>,
    /// `None` when no game has a win% line.
    pub win: Option<WinYear>,
}

fn game_ref(g: &GameFacts, me: &Player) -> GameRef {
    let opp = match g
        .players
        .iter()
        .filter(|p| p.port != me.port)
        .collect::<Vec<_>>()[..]
    {
        [o] => Some(o),
        _ => None,
    };
    GameRef {
        start_at: g.start_at.clone(),
        stage: g.stage,
        character: me.character,
        costume: me.costume,
        opp_character: opp.map_or(0, |o| o.character),
        opp_costume: opp.map_or(0, |o| o.costume),
        opponent: opp.and_then(|o| o.code.clone()),
        won: g.winner.map(|w| w == me.port),
    }
}

/// The year (or all time) of `code` from the games the frame pass has read.
pub fn play_year(games: &[(&GameFacts, &GameFrames)], code: &str, year: Option<i32>) -> PlayYear {
    let mut out = PlayYear {
        games: 0,
        stocks_lost: 0,
        stocks_taken: 0,
        avg_stock: None,
        fastest_taken: None,
        longest_survived: None,
        win: None,
    };
    let mut lost_sum = 0i64;
    let mut win = WinYear {
        games: 0,
        comeback: None,
        throw: None,
        swing: None,
        months: Vec::new(),
    };
    let mut lows: BTreeMap<String, (u32, f32)> = BTreeMap::new();
    for &(g, f) in games {
        if year.is_some() && g.year() != year {
            continue;
        }
        let Some(me) = g.player_with(code) else {
            continue;
        };
        let Some(mine) = f.sides.iter().position(|s| s.port == me.port) else {
            continue;
        };
        let (my, their) = (&f.sides[mine], &f.sides[1 - mine]);
        out.games += 1;
        out.stocks_lost += my.lost.len() as u32;
        out.stocks_taken += their.lost.len() as u32;
        lost_sum += my.lost.iter().map(|&x| i64::from(x)).sum::<i64>();
        let gref = || game_ref(g, me);
        if let Some(&fast) = their.lost.iter().min() {
            if out.fastest_taken.as_ref().is_none_or(|s| fast < s.frames) {
                out.fastest_taken = Some(StockFact {
                    frames: fast,
                    game: gref(),
                });
            }
        }
        if let Some(long) = my.lost.iter().copied().chain(my.last).max() {
            if out
                .longest_survived
                .as_ref()
                .is_none_or(|s| long > s.frames)
            {
                out.longest_survived = Some(StockFact {
                    frames: long,
                    game: gref(),
                });
            }
        }

        let Some(series) = &f.series else {
            continue;
        };
        if series.points.is_empty() {
            continue;
        }
        win.games += 1;
        let lower = series.lower_port == me.port;
        let line: Vec<(i32, f32)> = series
            .points
            .iter()
            .map(|&(fr, p)| (fr, if lower { p } else { 1.0 - p }))
            .collect();
        // The first lowest and highest points.
        let low = line
            .iter()
            .copied()
            .fold(None::<(i32, f32)>, |a, x| match a {
                Some(a) if a.1 <= x.1 => Some(a),
                _ => Some(x),
            })
            .expect("non-empty");
        let high = line
            .iter()
            .copied()
            .fold(None::<(i32, f32)>, |a, x| match a {
                Some(a) if a.1 >= x.1 => Some(a),
                _ => Some(x),
            })
            .expect("non-empty");
        if let Some(m) = g.month() {
            let e = lows.entry(m.to_string()).or_default();
            e.0 += 1;
            e.1 += low.1;
        }
        let at = |p: f32, frame: i32, to_frame: Option<i32>| WinMoment {
            p,
            frame,
            to_frame,
            game: gref(),
            line: line.clone(),
        };
        let won = g.winner.map(|w| w == me.port);
        if won == Some(true) && win.comeback.as_ref().is_none_or(|c| low.1 < c.p) {
            win.comeback = Some(at(low.1, low.0, None));
        }
        if won == Some(false) && win.throw.as_ref().is_none_or(|c| high.1 > c.p) {
            win.throw = Some(at(high.1, high.0, None));
        }
        let best = f
            .swings
            .iter()
            .filter(|s| s.by_port == me.port)
            .fold(None::<&Swing>, |a, s| match a {
                Some(a) if a.delta >= s.delta => Some(a),
                _ => Some(s),
            });
        if let Some(s) = best {
            if win.swing.as_ref().is_none_or(|c| s.delta > c.p) {
                win.swing = Some(at(s.delta, s.from_frame, Some(s.to_frame)));
            }
        }
    }
    if out.stocks_lost > 0 {
        out.avg_stock = Some(lost_sum as f64 / f64::from(out.stocks_lost));
    }
    if win.games > 0 {
        win.months = lows
            .into_iter()
            .map(|(month, (n, sum))| MonthLow {
                month,
                games: n,
                avg_low: sum / n as f32,
            })
            .collect();
        out.win = Some(win);
    }
    out
}

// ---- JSON -----------------------------------------------------------------------------------

/// A probability with three decimals (`0.2`, `0.031`).
fn p3(p: f32) -> String {
    let r = (f64::from(p) * 1000.0).round() / 1000.0;
    format!("{r}")
}

fn game_js(g: &GameRef) -> String {
    format!(
        "{{\"startAt\":{},\"stage\":{},\"character\":{},\"costume\":{},\"oppCharacter\":{},\"oppCostume\":{},\"opponent\":{},\"won\":{}}}",
        opt_js(g.start_at.as_deref()),
        g.stage,
        g.character,
        g.costume,
        g.opp_character,
        g.opp_costume,
        opt_js(g.opponent.as_deref()),
        opt_bool(g.won)
    )
}

fn stock_js(s: Option<&StockFact>) -> String {
    s.map_or("null".to_string(), |s| {
        format!("{{\"frames\":{},\"game\":{}}}", s.frames, game_js(&s.game))
    })
}

fn moment_js(m: Option<&WinMoment>) -> String {
    m.map_or("null".to_string(), |m| {
        format!(
            "{{\"p\":{},\"frame\":{},\"toFrame\":{},\"game\":{},\"line\":{}}}",
            p3(m.p),
            m.frame,
            m.to_frame.map_or("null".to_string(), |f| f.to_string()),
            game_js(&m.game),
            list(&m.line, |(f, p)| format!("[{f},{}]", p3(*p)))
        )
    })
}

impl PlayYear {
    pub fn to_json(&self) -> String {
        let win = self.win.as_ref().map_or("null".to_string(), |w| {
            format!(
                "{{\"games\":{},\"comeback\":{},\"throw\":{},\"swing\":{},\"months\":{}}}",
                w.games,
                moment_js(w.comeback.as_ref()),
                moment_js(w.throw.as_ref()),
                moment_js(w.swing.as_ref()),
                list(&w.months, |m| format!(
                    "{{\"month\":{},\"games\":{},\"avgLow\":{}}}",
                    js(&m.month),
                    m.games,
                    p3(m.avg_low)
                ))
            )
        });
        format!(
            "{{\"games\":{},\"stocksLost\":{},\"stocksTaken\":{},\"avgStock\":{},\"fastestTaken\":{},\"longestSurvived\":{},\"win\":{}}}",
            self.games,
            self.stocks_lost,
            self.stocks_taken,
            self.avg_stock
                .map_or("null".to_string(), |a| format!("{}", a.round())),
            stock_js(self.fastest_taken.as_ref()),
            stock_js(self.longest_survived.as_ref()),
            win
        )
    }
}
