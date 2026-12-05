//! The frame pass: what a whole replay adds to its facts (stock lifetimes and, with the model,
//! the win% line), and the player's year from it (frame stats and win% moments).
//!
//! The win% maths is the engine's ([`crate::winprob`]), unchanged: [`WinProb::series`] sampled every
//! [`EVERY`] frames and [`crate::winprob::swings`] at [`SWING_MIN_DELTA`], as the ladder recaps use them.
//!
//! With site models loaded ([`Models`]), each game also carries its [`GameModels`] (danger time
//! and peak, openings with their expected damage, habit counts; the danger line itself is left
//! out, as a year never draws it), and the year gains [`YearModels`]: time in danger by month,
//! the openings' sums, and the habit counts with their splits.

use std::collections::BTreeMap;

use replay::FrameState;
use crate::analyse::{analyse_frames, splits, GameModels, Models, Opening, Splits, DANGER_EVERY};
use crate::conversions::{Conversion, OpeningType};
use crate::habits::{HabitCounts, PopTable};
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
    /// The site models' results, when any site model is loaded ([`analyse_with_models`]).
    pub models: Option<GameModels>,
}

/// Stock lifetimes, and the win% line when `model` is given.
pub fn analyse(frames: &[FrameState], model: Option<&WinProb>) -> GameFrames {
    analyse_with_models(frames, model, None)
}

/// [`analyse`], plus the site models' results when `site` holds any model: [`analyse_frames`]
/// without its danger line (its time and peak stay).
pub fn analyse_with_models(frames: &[FrameState], model: Option<&WinProb>, site: Option<&Models>) -> GameFrames {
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
    let models = site.filter(|m| m.any()).map(|m| GameModels {
        danger: None,
        ..analyse_frames(m, frames)
    });
    GameFrames {
        sides: [side(0), side(1)],
        series,
        swings,
        models,
    }
}

/// [`analyse`] on a whole replay file; `None` unless it is a 1v1 with per-frame data. A file
/// holding more than one game is read up to its first Game End ([`replay::frames_lenient`]).
pub fn analyse_file(file: &[u8], model: Option<&WinProb>) -> Option<GameFrames> {
    analyse_file_with_models(file, model, None)
}

/// [`analyse_file`] with the site models ([`analyse_with_models`]).
pub fn analyse_file_with_models(file: &[u8], model: Option<&WinProb>, site: Option<&Models>) -> Option<GameFrames> {
    let frames = replay::frames_lenient(file).ok()?;
    if frames.is_empty() {
        return None;
    }
    Some(analyse_with_models(&frames, model, site))
}

// ---- bytes, for a worker to hand a game's frames to the page's instance ---------------------

/// The bytes' first byte: version 1 has no site models (and is what every game without them
/// still writes, byte for byte); version 2 is version 1's body followed by the [`GameModels`].
const FRAMES_V1: u8 = 1;
const FRAMES_V2: u8 = 2;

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
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    /// A flag byte: 0 none, 1 then the value.
    fn opt<T>(&mut self, f: impl FnOnce(&mut Self) -> Option<T>) -> Option<Option<T>> {
        match self.u8()? {
            0 => Some(None),
            1 => Some(Some(f(self)?)),
            _ => None,
        }
    }
    fn u32s<const N: usize>(&mut self) -> Option<[u32; N]> {
        let mut a = [0; N];
        for x in &mut a {
            *x = self.u32()?;
        }
        Some(a)
    }
    fn text(&mut self) -> Option<String> {
        let n = self.count(1)?;
        String::from_utf8(self.take(n)?.to_vec()).ok()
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
        let mut b = vec![if self.models.is_some() { FRAMES_V2 } else { FRAMES_V1 }];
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
        if let Some(m) = &self.models {
            models_bytes(&mut b, m);
        }
        b
    }

    /// [`GameFrames::to_bytes`] read back; `None` unless the bytes are exactly one.
    pub fn from_bytes(b: &[u8]) -> Option<GameFrames> {
        let mut r = Reader(b);
        let version = r.u8()?;
        if version != FRAMES_V1 && version != FRAMES_V2 {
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
        let models = if version == FRAMES_V2 {
            Some(read_models(&mut r)?)
        } else {
            None
        };
        r.0.is_empty().then_some(GameFrames {
            sides,
            series,
            swings,
            models,
        })
    }
}

fn opening_code(t: OpeningType) -> u8 {
    match t {
        OpeningType::NeutralWin => 0,
        OpeningType::CounterAttack => 1,
        OpeningType::Trade => 2,
    }
}

/// [`GameModels`] after version 1's body (see [`read_models`]).
fn models_bytes(b: &mut Vec<u8>, m: &GameModels) {
    let n = |b: &mut Vec<u8>, n: usize| b.extend_from_slice(&(n as u32).to_le_bytes());
    let pt = |b: &mut Vec<u8>, (f, p): (i32, f32)| {
        b.extend_from_slice(&f.to_le_bytes());
        b.extend_from_slice(&p.to_le_bytes());
    };
    let opt_f32 = |b: &mut Vec<u8>, v: Option<f32>| match v {
        Some(v) => {
            b.push(1);
            b.extend_from_slice(&v.to_le_bytes());
        }
        None => b.push(0),
    };
    b.push(m.lower_port);
    match &m.danger {
        Some(d) => {
            b.push(1);
            for side in d {
                n(b, side.len());
                for &p in side {
                    pt(b, p);
                }
            }
        }
        None => b.push(0),
    }
    match m.danger_time {
        Some(t) => {
            b.push(1);
            for v in t {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        None => b.push(0),
    }
    match m.danger_peak {
        Some(peaks) => {
            b.push(1);
            for p in peaks {
                pt(b, p);
            }
        }
        None => b.push(0),
    }
    n(b, m.openings.len());
    for o in &m.openings {
        let c = &o.conv;
        b.push(c.attacker as u8);
        b.push(c.victim as u8);
        b.extend_from_slice(&c.start_frame.to_le_bytes());
        match c.end_frame {
            Some(f) => {
                b.push(1);
                b.extend_from_slice(&f.to_le_bytes());
            }
            None => b.push(0),
        }
        b.extend_from_slice(&c.start_percent.to_le_bytes());
        b.extend_from_slice(&c.end_percent.to_le_bytes());
        b.push(u8::from(c.did_kill));
        b.extend_from_slice(&c.moves.to_le_bytes());
        b.push(opening_code(c.opening));
        opt_f32(b, o.expected);
        opt_f32(b, o.p_kill);
    }
    for h in &m.habits {
        for v in h.tech.iter().chain(&h.oos).chain(&h.ledge).chain(&h.getup) {
            b.extend_from_slice(&v.to_le_bytes());
        }
    }
    n(b, m.ids.len());
    for (k, v) in &m.ids {
        for s in [k, v] {
            n(b, s.len());
            b.extend_from_slice(s.as_bytes());
        }
    }
}

fn read_models(r: &mut Reader) -> Option<GameModels> {
    let lower_port = r.u8()?;
    let pt = |r: &mut Reader| Some((r.i32()?, r.f32()?));
    let danger = r.opt(|r| {
        let mut side = || -> Option<Vec<(i32, f32)>> {
            let n = r.count(8)?;
            (0..n).map(|_| pt(r)).collect()
        };
        Some([side()?, side()?])
    })?;
    let danger_time = r.opt(|r| Some([r.f32()?, r.f32()?]))?;
    let danger_peak = r.opt(|r| Some([pt(r)?, pt(r)?]))?;
    let n = r.count(21)?;
    let mut openings = Vec::with_capacity(n);
    for _ in 0..n {
        let side = |v: u8| (v < 2).then_some(usize::from(v));
        let attacker = side(r.u8()?)?;
        let victim = side(r.u8()?)?;
        let start_frame = r.i32()?;
        let end_frame = r.opt(Reader::i32)?;
        let start_percent = r.f32()?;
        let end_percent = r.f32()?;
        let did_kill = match r.u8()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        let moves = r.u16()?;
        let opening = match r.u8()? {
            0 => OpeningType::NeutralWin,
            1 => OpeningType::CounterAttack,
            2 => OpeningType::Trade,
            _ => return None,
        };
        openings.push(Opening {
            conv: Conversion {
                attacker,
                victim,
                start_frame,
                end_frame,
                start_percent,
                end_percent,
                did_kill,
                moves,
                opening,
            },
            expected: r.opt(Reader::f32)?,
            p_kill: r.opt(Reader::f32)?,
        });
    }
    let mut counts = || -> Option<HabitCounts> {
        Some(HabitCounts {
            tech: r.u32s()?,
            oos: r.u32s()?,
            ledge: r.u32s()?,
            getup: r.u32s()?,
        })
    };
    let habits = [counts()?, counts()?];
    let n = r.count(8)?;
    let mut ids = BTreeMap::new();
    for _ in 0..n {
        let k = r.text()?;
        ids.insert(k, r.text()?);
    }
    Some(GameModels {
        lower_port,
        danger,
        danger_time,
        danger_peak,
        openings,
        habits,
        ids,
    })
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
    /// `None` when no game read has site-model results.
    pub models: Option<YearModels>,
}

/// One month's time in danger, the player's side.
#[derive(Debug, Clone, PartialEq)]
pub struct MonthDanger {
    pub month: String,
    pub games: u32,
    /// The month's danger points (its weight when months are pooled).
    pub points: u64,
    /// The share of the month's danger points at or above the line, every game's points
    /// counted (so longer games weigh more), as the recap's set total.
    pub time_share: f32,
}

/// The player's openings (as the attacker) that the punish model valued.
#[derive(Debug, Clone, PartialEq)]
pub struct YearOpenings {
    pub n: u32,
    /// The damage they did, summed.
    pub actual: f32,
    /// The damage the model expected of them, summed.
    pub expected: f32,
}

/// The player's habits over the year.
#[derive(Debug, Clone, PartialEq)]
pub struct YearHabits {
    pub counts: HabitCounts,
    /// The most played (own character, opponent's character), internal ids.
    pub pair: Option<(u8, u8)>,
    /// The counts pulled towards the population (the pair, rating band none: the `all` cell).
    pub splits: Splits,
    /// The population's own split for that cell, when the table is loaded.
    pub pop: Option<Splits>,
}

/// What the site models add to the year.
#[derive(Debug, Clone, PartialEq)]
pub struct YearModels {
    /// With the danger model: per month (games with a start time), in month order.
    pub danger_by_month: Option<Vec<MonthDanger>>,
    /// With the danger model: the whole year's time in danger, weighted the same way.
    pub danger_time: Option<f32>,
    /// With the punish model.
    pub openings: Option<YearOpenings>,
    pub habits: YearHabits,
}

/// External character id (Game Start's) to the internal id the habits table is keyed by.
const INTERNAL: [u8; 26] = [2, 3, 1, 24, 4, 5, 6, 17, 0, 18, 16, 8, 9, 12, 10, 15, 13, 14, 19, 7, 22, 20, 21, 26, 23, 25];

/// The number of danger points of a game whose last frame is `last` ([`DANGER_EVERY`] from
/// frame 0, plus the last frame).
fn danger_points(last: i32) -> u32 {
    let last = last.max(0) as u32;
    let every = DANGER_EVERY as u32;
    last / every + 1 + u32::from(!last.is_multiple_of(every))
}

/// A group's population split from the table's cell for `pair` (band none: `all`).
fn pop_splits(t: &PopTable, pair: (u8, u8)) -> Splits {
    let one = |group: &str| {
        let c = t.prior(pair, None, group)?;
        let n: f32 = c.iter().map(|&x| x as f32).sum();
        (n > 0.0).then(|| c.iter().map(|&x| x as f32 / n).collect())
    };
    Splits {
        tech: one("tech"),
        oos: one("oos"),
        ledge: one("ledge"),
        getup: one("getup"),
    }
}

/// Accumulates [`YearModels`] game by game.
#[derive(Default)]
struct ModelsAcc {
    games: u32,
    /// month -> (games, danger points, points over the line)
    danger: BTreeMap<String, (u32, f64, f64)>,
    danger_all: Option<(f64, f64)>,
    openings: Option<YearOpenings>,
    counts: HabitCounts,
    pairs: BTreeMap<(u8, u8), u32>,
}

impl ModelsAcc {
    fn add(&mut self, g: &GameFacts, me: &Player, m: &GameModels) {
        self.games += 1;
        let side = usize::from(m.lower_port != me.port);
        if let Some(t) = m.danger_time {
            let pts = f64::from(danger_points(g.last_frame));
            let over = f64::from(t[side]) * pts;
            let all = self.danger_all.get_or_insert((0.0, 0.0));
            all.0 += pts;
            all.1 += over;
            if let Some(month) = g.month() {
                let e = self.danger.entry(month.to_string()).or_default();
                e.0 += 1;
                e.1 += pts;
                e.2 += over;
            }
        }
        let valued: Vec<&Opening> = m
            .openings
            .iter()
            .filter(|o| o.conv.attacker == side && o.expected.is_some())
            .collect();
        if m.ids.contains_key("punish") || !valued.is_empty() {
            let o = self.openings.get_or_insert(YearOpenings {
                n: 0,
                actual: 0.0,
                expected: 0.0,
            });
            for v in valued {
                let damage = v.conv.damage();
                let expected = v.expected.unwrap_or(0.0);
                if damage.is_finite() && expected.is_finite() {
                    o.n += 1;
                    o.actual += damage;
                    o.expected += expected;
                }
            }
        }
        self.counts = std::mem::take(&mut self.counts) + m.habits[side].clone();
        let opp = g.players.iter().find(|p| p.port != me.port);
        let internal = |c: u8| INTERNAL.get(usize::from(c)).copied();
        if let (Some(a), Some(b)) = (internal(me.character), opp.and_then(|o| internal(o.character))) {
            *self.pairs.entry((a, b)).or_default() += 1;
        }
    }

    fn finish(self, pop: Option<&PopTable>) -> Option<YearModels> {
        if self.games == 0 {
            return None;
        }
        // The most played pair; a tie goes to the lower ids.
        let pair = self
            .pairs
            .iter()
            .fold(None::<(&(u8, u8), u32)>, |best, (k, &n)| match best {
                Some((_, b)) if b >= n => best,
                _ => Some((k, n)),
            })
            .map(|(k, _)| *k);
        // Without a pair there is no prior: the raw split.
        let splits = splits(pop.filter(|_| pair.is_some()), &self.counts, pair.unwrap_or((0, 0)), None);
        let pop = pop.zip(pair).map(|(t, p)| pop_splits(t, p));
        let ratio = |pts: f64, over: f64| if pts > 0.0 { (over / pts) as f32 } else { 0.0 };
        Some(YearModels {
            danger_by_month: self.danger_all.map(|_| {
                self.danger
                    .iter()
                    .map(|(month, &(games, pts, over))| MonthDanger {
                        month: month.clone(),
                        games,
                        points: pts as u64,
                        time_share: ratio(pts, over),
                    })
                    .collect()
            }),
            danger_time: self.danger_all.map(|(pts, over)| ratio(pts, over)),
            openings: self.openings,
            habits: YearHabits {
                counts: self.counts,
                pair,
                splits,
                pop,
            },
        })
    }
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
    play_year_with(games, code, year, None)
}

/// [`play_year`], the habits pulled towards the population table `pop` when it is loaded.
pub fn play_year_with(
    games: &[(&GameFacts, &GameFrames)],
    code: &str,
    year: Option<i32>,
    pop: Option<&PopTable>,
) -> PlayYear {
    let mut out = PlayYear {
        games: 0,
        stocks_lost: 0,
        stocks_taken: 0,
        avg_stock: None,
        fastest_taken: None,
        longest_survived: None,
        win: None,
        models: None,
    };
    let mut acc = ModelsAcc::default();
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
        if let Some(m) = &f.models {
            acc.add(g, me, m);
        }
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
    out.models = acc.finish(pop);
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

/// A sum of damage with one decimal.
fn d1(v: f32) -> String {
    let r = (f64::from(v) * 10.0).round() / 10.0;
    format!("{r}")
}

fn splits_js(s: &Splits) -> String {
    let one = |v: &Option<Vec<f32>>| v.as_ref().map_or("null".to_string(), |v| list(v, |p| p3(*p)));
    format!(
        "{{\"tech\":{},\"oos\":{},\"ledge\":{},\"getup\":{}}}",
        one(&s.tech),
        one(&s.oos),
        one(&s.ledge),
        one(&s.getup)
    )
}

impl YearModels {
    pub fn to_json(&self) -> String {
        let c = &self.habits.counts;
        let nums = |v: &[u32]| list(v, |n| n.to_string());
        format!(
            "{{\"danger_by_month\":{},\"danger_time\":{},\"openings\":{},\"habits\":{{\"counts\":{{\"tech\":{},\"oos\":{},\"ledge\":{},\"getup\":{}}},\"pair\":{},\"splits\":{},\"pop\":{}}}}}",
            self.danger_by_month.as_ref().map_or("null".to_string(), |m| list(m, |m| format!(
                "{{\"month\":{},\"games\":{},\"points\":{},\"time_share\":{}}}",
                js(&m.month),
                m.games,
                m.points,
                p3(m.time_share)
            ))),
            self.danger_time.map_or("null".to_string(), p3),
            self.openings.as_ref().map_or("null".to_string(), |o| format!(
                "{{\"n\":{},\"actual\":{},\"expected\":{}}}",
                o.n,
                d1(o.actual),
                d1(o.expected)
            )),
            nums(&c.tech),
            nums(&c.oos),
            nums(&c.ledge),
            nums(&c.getup),
            self.habits.pair.map_or("null".to_string(), |(a, b)| format!("[{a},{b}]")),
            splits_js(&self.habits.splits),
            self.habits.pop.as_ref().map_or("null".to_string(), splits_js)
        )
    }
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
        // Without site-model results the key is left out, so the document is as before.
        let models = self
            .models
            .as_ref()
            .map_or(String::new(), |m| format!(",\"models\":{}", m.to_json()));
        format!(
            "{{\"games\":{},\"stocksLost\":{},\"stocksTaken\":{},\"avgStock\":{},\"fastestTaken\":{},\"longestSurvived\":{},\"win\":{}{}}}",
            self.games,
            self.stocks_lost,
            self.stocks_taken,
            self.avg_stock
                .map_or("null".to_string(), |a| format!("{}", a.round())),
            stock_js(self.fastest_taken.as_ref()),
            stock_js(self.longest_survived.as_ref()),
            win,
            models
        )
    }
}
