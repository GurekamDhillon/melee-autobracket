//! The frame pass: what a whole replay adds to its facts (stock lifetimes and, with the model,
//! the win% line), and the player's year from it (frame stats and win% moments).
//!
//! The win% maths is the engine's ([`crate::winprob`]), unchanged: [`WinProb::series`] sampled every
//! [`EVERY`] frames and [`crate::winprob::swings`] at [`SWING_MIN_DELTA`], as the ladder recaps use them.

use std::collections::BTreeMap;

use replay::FrameState;
use crate::winprob::{self, Series, Swing, SwingKind, WinProb};

use crate::year::stats::{js, list, opt_bool, opt_js, GameFacts, Player};

/// The win% line's sampling, in frames: every 10, as the ladder's recaps.
pub const EVERY: usize = 10;
/// The smallest swing kept, as on the ladder.
pub const SWING_MIN_DELTA: f32 = 0.08;
/// A stock lost counts as taken by the opponent only if its player took damage in the last
/// this many frames (8 s) before losing it; otherwise it was a self-destruct.
///
/// A heuristic: the replay crate does not read who dealt the damage (Post-Frame's last-hit-by),
/// so any damage counts. In a 1v1 on the legal stages that is nearly always the opponent's.
pub const TAKEN_WINDOW: i32 = 480;

/// One player's stocks in one game, in frames from frame 0.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub port: u8,
    /// How long each stock lost lasted, in order.
    pub lost: Vec<i32>,
    /// For each stock lost: whether its player took damage in the [`TAKEN_WINDOW`] before (if
    /// not, a self-destruct: not counted as taken).
    pub damaged: Vec<bool>,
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
        let mut damaged = Vec::new();
        let mut start = 0;
        let mut stocks: Option<u8> = None;
        let mut percent = 0.0f32;
        let mut hurt: Option<i32> = None;
        let mut end = 0;
        for f in frames.iter().filter(|f| f.frame >= 0) {
            let now = f.p[i].stocks;
            if let Some(before) = stocks {
                if now < before {
                    lost.push(f.frame - start);
                    damaged.push(hurt.is_some_and(|h| f.frame - h <= TAKEN_WINDOW));
                    start = f.frame;
                    hurt = None;
                } else if f.p[i].percent > percent {
                    hurt = Some(f.frame);
                }
            }
            stocks = Some(now);
            percent = f.p[i].percent;
            end = f.frame;
        }
        let port = frames.first().map_or(0, |f| f.p[i].port);
        let last = stocks.filter(|&s| s > 0).map(|_| end - start);
        Side {
            port,
            lost,
            damaged,
            last,
        }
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

/// [`analyse`] on a whole replay file; `None` unless it is a 1v1 with per-frame data. A file
/// holding more than one game is read up to its first Game End ([`replay::frames_lenient`]).
pub fn analyse_file(file: &[u8], model: Option<&WinProb>) -> Option<GameFrames> {
    let frames = replay::frames_lenient(file).ok()?;
    if frames.is_empty() {
        return None;
    }
    Some(analyse(&frames, model))
}

// ---- bytes, for a worker to hand a game's frames to the page's instance ---------------------

const FRAMES_V1: u8 = 1;

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    /// A count, bounded by the bytes left (each item at least `min` bytes).
    fn count(&mut self, min: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n.checked_mul(min)? <= self.0.len()).then_some(n)
    }
}

impl GameFrames {
    /// A compact little-endian form (see [`GameFrames::from_bytes`]).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = vec![FRAMES_V1];
        let n = |b: &mut Vec<u8>, n: usize| b.extend_from_slice(&(n as u32).to_le_bytes());
        for s in &self.sides {
            b.push(s.port);
            n(&mut b, s.lost.len());
            for (l, d) in s.lost.iter().zip(&s.damaged) {
                b.extend_from_slice(&l.to_le_bytes());
                b.push(u8::from(*d));
            }
            match s.last {
                Some(l) => {
                    b.push(1);
                    b.extend_from_slice(&l.to_le_bytes());
                }
                None => b.push(0),
            }
        }
        match &self.series {
            Some(s) => {
                b.push(1);
                b.push(s.lower_port);
                n(&mut b, s.points.len());
                for (f, p) in &s.points {
                    b.extend_from_slice(&f.to_le_bytes());
                    b.extend_from_slice(&p.to_le_bytes());
                }
            }
            None => b.push(0),
        }
        n(&mut b, self.swings.len());
        for w in &self.swings {
            b.extend_from_slice(&w.from_frame.to_le_bytes());
            b.extend_from_slice(&w.to_frame.to_le_bytes());
            b.push(w.by_port);
            b.push(u8::from(w.kind == SwingKind::Stock));
            b.extend_from_slice(&w.delta.to_le_bytes());
        }
        b
    }

    /// [`GameFrames::to_bytes`] read back; `None` unless the bytes are exactly one.
    pub fn from_bytes(b: &[u8]) -> Option<GameFrames> {
        let mut r = Reader(b);
        if r.u8()? != FRAMES_V1 {
            return None;
        }
        let mut side = || -> Option<Side> {
            let port = r.u8()?;
            let n = r.count(5)?;
            let (mut lost, mut damaged) = (Vec::with_capacity(n), Vec::with_capacity(n));
            for _ in 0..n {
                lost.push(r.i32()?);
                damaged.push(r.u8()? != 0);
            }
            let last = match r.u8()? {
                0 => None,
                1 => Some(r.i32()?),
                _ => return None,
            };
            Some(Side {
                port,
                lost,
                damaged,
                last,
            })
        };
        let sides = [side()?, side()?];
        let series = match r.u8()? {
            0 => None,
            1 => {
                let lower_port = r.u8()?;
                let n = r.count(8)?;
                let mut points = Vec::with_capacity(n);
                for _ in 0..n {
                    points.push((r.i32()?, r.f32()?));
                }
                Some(Series { lower_port, points })
            }
            _ => return None,
        };
        let n = r.count(14)?;
        let mut swings = Vec::with_capacity(n);
        for _ in 0..n {
            swings.push(Swing {
                from_frame: r.i32()?,
                to_frame: r.i32()?,
                by_port: r.u8()?,
                kind: match r.u8()? {
                    0 => SwingKind::Hit,
                    1 => SwingKind::Stock,
                    _ => return None,
                },
                delta: r.f32()?,
            });
        }
        r.0.is_empty().then_some(GameFrames {
            sides,
            series,
            swings,
        })
    }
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
    /// The average of the player's lowest win% in each decided game.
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
    /// The opponent's stocks lost after taking damage (self-destructs left out).
    pub stocks_taken: u32,
    /// The average life of the player's stocks: those lost, and the one still alive at the end
    /// of a game they won (up to the end), in frames.
    pub avg_stock: Option<f64>,
    /// The shortest stock the opponent lost after taking damage (self-destructs left out).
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
    let mut life_sum = 0i64;
    let mut lives = 0u32;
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
        let won = g.winner.map(|w| w == me.port);
        let survived = my.last.filter(|_| won == Some(true));
        for l in my.lost.iter().copied().chain(survived) {
            life_sum += i64::from(l);
            lives += 1;
        }
        let gref = || game_ref(g, me);
        // Taken: the opponent's stocks lost after damage (the same rule for the count and the
        // fastest).
        let taken: Vec<i32> = their
            .lost
            .iter()
            .zip(&their.damaged)
            .filter(|(_, &hit)| hit)
            .map(|(&l, _)| l)
            .collect();
        out.stocks_taken += taken.len() as u32;
        if let Some(fast) = taken.iter().copied().min() {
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
        // Decided games only, like the comeback and the throw.
        if let (Some(m), Some(_)) = (g.month(), won) {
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
    if lives > 0 {
        out.avg_stock = Some(life_sum as f64 / f64::from(lives));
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
