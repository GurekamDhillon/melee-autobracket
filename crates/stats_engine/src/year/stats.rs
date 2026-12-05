//! Per-game facts in, a player's year out. Pure: no parsing, no I/O.

use std::collections::BTreeMap;

use replay::{PlayerKind, ReplayFacts};

/// One player of a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    /// 1-based.
    pub port: u8,
    /// External character id.
    pub character: u8,
    /// Costume index (0 is the default colour).
    pub costume: u8,
    /// Normalized connect code (Game Start's, else the metadata's), if the game has one.
    pub code: Option<String>,
    /// Game Start's display name; empty offline.
    pub name: String,
}

/// What one replay contributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFacts {
    /// The metadata's `startAt` (`2026-03-07T18:04:05Z`), if any.
    pub start_at: Option<String>,
    pub stage: u16,
    /// The last frame (0 is the first frame of play), as the replay records it.
    pub last_frame: i32,
    /// Human and CPU players, in port order.
    pub players: Vec<Player>,
    /// The winner by the ladder's rules (stocks, then percent; a quit-out (LRAS) is the
    /// quitter's loss): [`replay::winner_port`]. `None` when the replay does not say.
    pub winner: Option<u8>,
}

impl GameFacts {
    pub fn from_replay(f: &ReplayFacts, start_at: Option<String>) -> Self {
        let players = f
            .players
            .iter()
            .filter(|p| matches!(p.kind, PlayerKind::Human | PlayerKind::Cpu))
            .map(|p| {
                let online = f.online.iter().find(|o| o.port == p.port);
                // As the ladder reads a port's code: Game Start's, else the metadata's.
                let code = online
                    .and_then(|o| replay::normalize_code(&o.code))
                    .or_else(|| {
                        f.codes
                            .iter()
                            .find(|(port, _)| *port == p.port)
                            .map(|(_, c)| c.clone())
                    });
                Player {
                    port: p.port,
                    character: p.character,
                    costume: p.costume,
                    code,
                    name: online.map(|o| o.display_name.clone()).unwrap_or_default(),
                }
            })
            .collect();
        Self {
            start_at,
            stage: f.stage,
            last_frame: f.last_frame,
            players,
            winner: replay::winner_port(f),
        }
    }

    /// Seconds of play (frame 0 on), whole.
    pub fn seconds(&self) -> u64 {
        u64::try_from(self.last_frame.max(0)).unwrap_or(0) / 60
    }

    /// The start time's year, if it has one.
    pub fn year(&self) -> Option<i32> {
        let s = self.start_at.as_deref()?;
        let y = s.get(..4)?;
        y.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| y.parse().ok())?
    }

    /// `2026-03`, if the start time has one.
    pub fn month(&self) -> Option<&str> {
        let s = self.start_at.as_deref()?;
        let m = s.get(..7)?;
        let b = m.as_bytes();
        let ok = b[..4].iter().all(u8::is_ascii_digit)
            && b[4] == b'-'
            && b[5..].iter().all(u8::is_ascii_digit)
            && (1..=12).contains(&m[5..].parse::<u8>().unwrap_or(0));
        ok.then_some(m)
    }

    /// The player with connect code `code`, if they played.
    pub fn player_with(&self, code: &str) -> Option<&Player> {
        self.players
            .iter()
            .find(|p| p.code.as_deref() == Some(code))
    }
}

/// Wins and losses under one key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    pub games: u32,
    pub wins: u32,
    pub losses: u32,
}

impl Record {
    fn add(&mut self, result: Option<bool>) {
        self.games += 1;
        match result {
            Some(true) => self.wins += 1,
            Some(false) => self.losses += 1,
            None => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opponent {
    /// Their connect code, as stored in the player's own files.
    pub code: String,
    /// Their display name in the latest game against them.
    pub name: String,
    pub record: Record,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Longest {
    pub seconds: u64,
    pub stage: u16,
    pub character: u8,
    pub costume: u8,
    pub opponent: Option<String>,
    pub start_at: Option<String>,
    pub result: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Streak {
    pub wins: u32,
    /// Start times of its first and last games.
    pub from: Option<String>,
    pub to: Option<String>,
}

/// A connect code and how many games it appears in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeCount {
    pub code: String,
    pub games: u32,
}

/// Everything the page shows for one code and one year (or all time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YearSummary {
    pub code: String,
    /// `None` is all time.
    pub year: Option<i32>,
    pub record: Record,
    /// Games without a result (no Game End, a tie, doubles, a quit-out nobody is blamed for).
    pub no_result: u32,
    pub seconds: u64,
    /// The player's characters, most played first.
    pub characters: Vec<(u8, Record)>,
    /// Each character's most played costume (the lower index on a tie), by character.
    pub costumes: BTreeMap<u8, u8>,
    pub stages: Vec<(u16, Record)>,
    pub opponents: Vec<Opponent>,
    /// Games (and wins and losses) per month: all twelve of `year`; for all time, every month
    /// that has a game.
    pub months: Vec<(String, Record)>,
    pub busiest_month: Option<(String, u32)>,
    pub longest: Option<Longest>,
    pub best_streak: Option<Streak>,
}

/// What every code and year has, for the pickers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Overview {
    /// Most games first (ties by code).
    pub codes: Vec<CodeCount>,
    /// Years with at least one game, newest first.
    pub years: Vec<i32>,
    /// Replays read.
    pub replays: u32,
    /// Replays with no connect code for anyone (offline, console, old versions).
    pub no_code: u32,
}

pub fn overview(games: &[GameFacts]) -> Overview {
    let mut codes: BTreeMap<&str, u32> = BTreeMap::new();
    let mut years: Vec<i32> = Vec::new();
    let mut no_code = 0;
    for g in games {
        let mut any = false;
        for p in &g.players {
            if let Some(c) = &p.code {
                *codes.entry(c).or_default() += 1;
                any = true;
            }
        }
        if !any {
            no_code += 1;
        }
        if let Some(y) = g.year() {
            if !years.contains(&y) {
                years.push(y);
            }
        }
    }
    let mut codes: Vec<CodeCount> = codes
        .into_iter()
        .map(|(code, games)| CodeCount {
            code: code.to_string(),
            games,
        })
        .collect();
    codes.sort_by(|a, b| b.games.cmp(&a.games).then_with(|| a.code.cmp(&b.code)));
    years.sort_unstable_by(|a, b| b.cmp(a));
    Overview {
        codes,
        years,
        replays: u32::try_from(games.len()).unwrap_or(u32::MAX),
        no_code,
    }
}

/// Top entries: most games, then most wins, then the lower key.
fn ranked<K: Ord + Copy>(m: BTreeMap<K, Record>) -> Vec<(K, Record)> {
    let mut v: Vec<(K, Record)> = m.into_iter().collect();
    v.sort_by(|a, b| {
        b.1.games
            .cmp(&a.1.games)
            .then_with(|| b.1.wins.cmp(&a.1.wins))
            .then_with(|| a.0.cmp(&b.0))
    });
    v
}

/// The year (or all time, `year == None`) of the player with connect code `code`.
pub fn summarize(games: &[GameFacts], code: &str, year: Option<i32>) -> YearSummary {
    let mut mine: Vec<(&GameFacts, &Player)> = games
        .iter()
        .filter(|g| year.is_none() || g.year() == year)
        .filter_map(|g| Some((g, g.player_with(code)?)))
        .collect();
    // Time order (games without a start time last, in the order given): streaks and the
    // latest name per opponent depend on it.
    mine.sort_by(|a, b| match (&a.0.start_at, &b.0.start_at) {
        (Some(x), Some(y)) => x.cmp(y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });

    let mut record = Record::default();
    let mut no_result = 0;
    let mut seconds = 0;
    let mut characters: BTreeMap<u8, Record> = BTreeMap::new();
    let mut costume_games: BTreeMap<(u8, u8), u32> = BTreeMap::new();
    let mut stages: BTreeMap<u16, Record> = BTreeMap::new();
    let mut opponents: BTreeMap<String, Opponent> = BTreeMap::new();
    let mut months: BTreeMap<String, Record> = BTreeMap::new();
    let mut longest: Option<Longest> = None;
    let (mut best, mut run): (Option<Streak>, Option<Streak>) = (None, None);

    for (g, me) in &mine {
        let result = g.winner.map(|w| w == me.port);
        record.add(result);
        if result.is_none() {
            no_result += 1;
        }
        let secs = g.seconds();
        seconds += secs;
        characters.entry(me.character).or_default().add(result);
        *costume_games.entry((me.character, me.costume)).or_default() += 1;
        stages.entry(g.stage).or_default().add(result);
        if let Some(m) = g.month() {
            months.entry(m.to_string()).or_default().add(result);
        }
        let others: Vec<&Player> = g.players.iter().filter(|p| p.port != me.port).collect();
        let opp = match others[..] {
            [o] => Some(o),
            _ => None,
        };
        if let Some(o) = opp {
            let key = o.code.clone().unwrap_or_else(|| format!("?{}", o.name));
            let e = opponents.entry(key).or_insert_with(|| Opponent {
                code: o.code.clone().unwrap_or_default(),
                name: String::new(),
                record: Record::default(),
            });
            e.record.add(result);
            if !o.name.is_empty() {
                e.name = o.name.clone();
            }
        }
        if longest.as_ref().is_none_or(|l| secs > l.seconds) {
            longest = Some(Longest {
                seconds: secs,
                stage: g.stage,
                character: me.character,
                costume: me.costume,
                opponent: opp.and_then(|o| o.code.clone()),
                start_at: g.start_at.clone(),
                result,
            });
        }
        match result {
            Some(true) => {
                let r = run.get_or_insert_with(|| Streak {
                    wins: 0,
                    from: g.start_at.clone(),
                    to: None,
                });
                r.wins += 1;
                r.to = g.start_at.clone();
                if best.as_ref().is_none_or(|b| r.wins > b.wins) {
                    best = Some(r.clone());
                }
            }
            Some(false) => run = None,
            None => {}
        }
    }

    let months: Vec<(String, Record)> = match year {
        Some(y) => (1..=12)
            .map(|m| {
                let k = format!("{y:04}-{m:02}");
                let r = months.get(&k).cloned().unwrap_or_default();
                (k, r)
            })
            .collect(),
        None => months.into_iter().collect(),
    };
    // The earliest month wins a tie.
    let busiest_month = months
        .iter()
        .filter(|(_, r)| r.games > 0)
        .fold(None::<&(String, Record)>, |acc, m| match acc {
            Some(a) if a.1.games >= m.1.games => Some(a),
            _ => Some(m),
        })
        .map(|(m, r)| (m.clone(), r.games));
    let mut opponents: Vec<Opponent> = opponents.into_values().collect();
    opponents.sort_by(|a, b| {
        b.record
            .games
            .cmp(&a.record.games)
            .then_with(|| b.record.wins.cmp(&a.record.wins))
            .then_with(|| a.code.cmp(&b.code))
    });

    YearSummary {
        code: code.to_string(),
        year,
        record,
        no_result,
        seconds,
        characters: ranked(characters),
        costumes: {
            let mut best: BTreeMap<u8, (u8, u32)> = BTreeMap::new();
            for ((ch, costume), n) in costume_games {
                let e = best.entry(ch).or_insert((costume, n));
                if n > e.1 {
                    *e = (costume, n);
                }
            }
            best.into_iter().map(|(ch, (c, _))| (ch, c)).collect()
        },
        stages: ranked(stages),
        opponents,
        months,
        busiest_month,
        longest,
        best_streak: best,
    }
}

// ---- local time -----------------------------------------------------------------------------

/// The player's UTC offsets, one per day, so that months and years follow their clock rather
/// than UTC (a game on the evening of 31 December in America is that year's, not the next).
/// The page fills it from the browser's time zone; empty means UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offsets {
    /// Days since 1970-01-01 (UTC) of `minutes[0]`.
    pub first_day: i64,
    /// Minutes east of UTC on each day from `first_day`; days outside take the nearest end.
    pub minutes: Vec<i16>,
}

impl Offsets {
    /// `start_at` (the metadata's UTC time, `2026-03-07T18:04:05Z`, fractions allowed) as local
    /// time, `2026-03-07T10:04:05`. Unchanged when there are no offsets or it does not read as
    /// a time.
    pub fn local(&self, start_at: &str) -> String {
        let (Some(&first), Some(&last)) = (self.minutes.first(), self.minutes.last()) else {
            return start_at.to_string();
        };
        let Some(secs) = utc_seconds(start_at) else {
            return start_at.to_string();
        };
        let day = secs.div_euclid(86_400);
        let off = match day - self.first_day {
            i if i < 0 => first,
            i => self.minutes.get(i as usize).copied().unwrap_or(last),
        };
        let t = secs + i64::from(off) * 60;
        let (y, m, d) = civil_from_days(t.div_euclid(86_400));
        let s = t.rem_euclid(86_400);
        format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
            s / 3600,
            s / 60 % 60,
            s % 60
        )
    }
}

/// Seconds since 1970-01-01 of `YYYY-MM-DDTHH:MM:SS…` read as UTC.
fn utc_seconds(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let n = |a: usize, z: usize| -> Option<i64> {
        let t = s.get(a..z)?;
        t.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| t.parse().ok())?
    };
    let (y, mo, d, h, mi, se) = (
        n(0, 4)?,
        n(5, 7)?,
        n(8, 10)?,
        n(11, 13)?,
        n(14, 16)?,
        n(17, 19)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ---- JSON, by hand (the wasm carries no serde) ----------------------------------------------

/// A JSON string literal.
pub(crate) fn js(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub(crate) fn opt_js(s: Option<&str>) -> String {
    s.map_or_else(|| "null".to_string(), js)
}

pub(crate) fn opt_bool(b: Option<bool>) -> &'static str {
    match b {
        Some(true) => "true",
        Some(false) => "false",
        None => "null",
    }
}

fn record_js(r: &Record) -> String {
    format!(
        "\"games\":{},\"wins\":{},\"losses\":{}",
        r.games, r.wins, r.losses
    )
}

pub(crate) fn list<T>(items: &[T], f: impl Fn(&T) -> String) -> String {
    let v: Vec<String> = items.iter().map(f).collect();
    format!("[{}]", v.join(","))
}

impl Overview {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"codes\":{},\"years\":{},\"replays\":{},\"noCode\":{}}}",
            list(&self.codes, |c| format!(
                "{{\"code\":{},\"games\":{}}}",
                js(&c.code),
                c.games
            )),
            list(&self.years, |y| y.to_string()),
            self.replays,
            self.no_code
        )
    }
}

impl YearSummary {
    pub fn to_json(&self) -> String {
        let longest = self.longest.as_ref().map_or("null".to_string(), |l| {
            format!(
                "{{\"seconds\":{},\"stage\":{},\"character\":{},\"costume\":{},\"opponent\":{},\"startAt\":{},\"won\":{}}}",
                l.seconds,
                l.stage,
                l.character,
                l.costume,
                opt_js(l.opponent.as_deref()),
                opt_js(l.start_at.as_deref()),
                opt_bool(l.result)
            )
        });
        let streak = self.best_streak.as_ref().map_or("null".to_string(), |s| {
            format!(
                "{{\"wins\":{},\"from\":{},\"to\":{}}}",
                s.wins,
                opt_js(s.from.as_deref()),
                opt_js(s.to.as_deref())
            )
        });
        let busiest = self
            .busiest_month
            .as_ref()
            .map_or("null".to_string(), |(m, n)| {
                format!("{{\"month\":{},\"games\":{n}}}", js(m))
            });
        format!(
            "{{\"code\":{},\"year\":{},{},\"noResult\":{},\"seconds\":{},\"characters\":{},\"stages\":{},\"opponents\":{},\"months\":{},\"busiestMonth\":{},\"longest\":{},\"bestStreak\":{}}}",
            js(&self.code),
            self.year.map_or("null".to_string(), |y| y.to_string()),
            record_js(&self.record),
            self.no_result,
            self.seconds,
            list(&self.characters, |(id, r)| format!(
                "{{\"id\":{id},\"costume\":{},{}}}",
                self.costumes.get(id).copied().unwrap_or(0),
                record_js(r)
            )),
            list(&self.stages, |(id, r)| format!("{{\"id\":{id},{}}}", record_js(r))),
            list(&self.opponents, |o| format!(
                "{{\"code\":{},\"name\":{},{}}}",
                js(&o.code),
                js(&o.name),
                record_js(&o.record)
            )),
            list(&self.months, |(m, r)| format!("{{\"month\":{},{}}}", js(m), record_js(r))),
            busiest,
            longest,
            streak
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(port: u8, character: u8, code: Option<&str>, name: &str) -> Player {
        Player {
            port,
            character,
            costume: 0,
            code: code.map(str::to_string),
            name: name.to_string(),
        }
    }

    /// A 1v1 of `ME#1` (port 1, character `ch`) against `opp`, won by port `winner`.
    fn g(
        at: &str,
        stage: u16,
        ch: u8,
        opp: (&str, &str),
        winner: Option<u8>,
        frames: i32,
    ) -> GameFacts {
        GameFacts {
            start_at: (!at.is_empty()).then(|| at.to_string()),
            stage,
            last_frame: frames,
            players: vec![p(1, ch, Some("ME#1"), "Me"), p(2, 9, Some(opp.0), opp.1)],
            winner,
        }
    }

    fn sample() -> Vec<GameFacts> {
        vec![
            g(
                "2026-01-05T10:00:00Z",
                31,
                2,
                ("AA#1", "Ann"),
                Some(1),
                3600,
            ),
            g(
                "2026-01-06T10:00:00Z",
                31,
                2,
                ("AA#1", "Ann2"),
                Some(2),
                7200,
            ),
            g("2026-03-01T10:00:00Z", 32, 20, ("BB#2", "Bo"), Some(1), 600),
            g("2026-03-02T10:00:00Z", 8, 2, ("BB#2", "Bo"), Some(1), 600),
            g("2026-03-03T10:00:00Z", 8, 2, ("CC#3", "Cy"), None, 900),
            g(
                "2026-03-04T10:00:00Z",
                2,
                2,
                ("AA#1", "Ann3"),
                Some(1),
                1200,
            ),
            g(
                "2025-12-31T23:00:00Z",
                31,
                2,
                ("AA#1", "Old"),
                Some(1),
                100_000,
            ),
            // Someone else's game in the same folder (a spectated copy).
            GameFacts {
                start_at: Some("2026-02-01T00:00:00Z".into()),
                stage: 31,
                last_frame: 50,
                players: vec![p(1, 2, Some("XX#9"), "X"), p(2, 2, Some("YY#9"), "Y")],
                winner: Some(1),
            },
        ]
    }

    #[test]
    fn year_totals() {
        let s = summarize(&sample(), "ME#1", Some(2026));
        assert_eq!(
            s.record,
            Record {
                games: 6,
                wins: 4,
                losses: 1
            }
        );
        assert_eq!(s.no_result, 1);
        assert_eq!(s.seconds, (3600 + 7200 + 600 + 600 + 900 + 1200) / 60);
        assert_eq!(
            s.characters[0],
            (
                2,
                Record {
                    games: 5,
                    wins: 3,
                    losses: 1
                }
            )
        );
        assert_eq!(
            s.characters[1],
            (
                20,
                Record {
                    games: 1,
                    wins: 1,
                    losses: 0
                }
            )
        );
        // Battlefield and Yoshi's: 2 games each; Battlefield has 1 win, Yoshi's 1: the lower id.
        assert_eq!(s.stages[0].0, 8);
        assert_eq!(s.stages[1].0, 31);
        assert_eq!(s.opponents[0].code, "AA#1");
        assert_eq!(s.opponents[0].name, "Ann3", "latest name");
        assert_eq!(
            s.opponents[0].record,
            Record {
                games: 3,
                wins: 2,
                losses: 1
            }
        );
        assert_eq!(s.months.len(), 12);
        assert_eq!(s.months[0].0, "2026-01");
        assert_eq!(
            s.months[0].1,
            Record {
                games: 2,
                wins: 1,
                losses: 1
            }
        );
        assert_eq!(s.busiest_month, Some(("2026-03".to_string(), 4)));
        let l = s.longest.unwrap();
        assert_eq!((l.seconds, l.stage, l.result), (120, 31, Some(false)));
        assert_eq!(l.opponent.as_deref(), Some("AA#1"));
        // W L W W (no result) W: three in a row, the no-result game does not break it.
        let st = s.best_streak.unwrap();
        assert_eq!(st.wins, 3);
        assert_eq!(st.from.as_deref(), Some("2026-03-01T10:00:00Z"));
        assert_eq!(st.to.as_deref(), Some("2026-03-04T10:00:00Z"));
    }

    #[test]
    fn all_time_and_order() {
        // Shuffled input gives the same summary: it sorts by start time.
        let mut games = sample();
        games.reverse();
        let s = summarize(&games, "ME#1", None);
        assert_eq!(s.record.games, 7);
        assert_eq!(s.best_streak.unwrap().wins, 3);
        assert_eq!(s.longest.unwrap().seconds, 100_000 / 60);
        assert_eq!(s.months.first().unwrap().0, "2025-12");
        assert_eq!(s.months.len(), 3);
        assert_eq!(s.opponents[0].name, "Ann3");
    }

    #[test]
    fn most_played_costume_per_character() {
        let mut games = sample();
        for g in &mut games[..3] {
            g.players[0].costume = 2;
        }
        let s = summarize(&games, "ME#1", Some(2026));
        // Fox (2): costume 2 twice, costume 0 three times; character 20: costume 2 once.
        assert_eq!(s.costumes.get(&2), Some(&0));
        assert_eq!(s.costumes.get(&20), Some(&2));
        assert!(s.to_json().contains("{\"id\":2,\"costume\":0,\"games\":5"));
        assert_eq!(s.longest.unwrap().costume, 2, "Jan 6 game");
    }

    #[test]
    fn overview_counts() {
        let mut games = sample();
        games.push(GameFacts {
            start_at: None,
            stage: 31,
            last_frame: 10,
            players: vec![p(1, 2, None, ""), p(2, 2, None, "")],
            winner: Some(1),
        });
        let o = overview(&games);
        assert_eq!(
            o.codes[0],
            CodeCount {
                code: "ME#1".into(),
                games: 7
            }
        );
        assert_eq!(
            o.codes[1],
            CodeCount {
                code: "AA#1".into(),
                games: 4
            }
        );
        assert_eq!(o.years, vec![2026, 2025]);
        assert_eq!((o.replays, o.no_code), (9, 1));
    }

    #[test]
    fn empty_and_unknown() {
        let s = summarize(&sample(), "NOPE#0", Some(2026));
        assert_eq!(s.record, Record::default());
        assert!(s.longest.is_none() && s.best_streak.is_none() && s.busiest_month.is_none());
        assert!(s.to_json().contains("\"longest\":null"));
        let s = summarize(&[], "ME#1", None);
        assert!(s.months.is_empty());
    }

    #[test]
    fn doubles_have_no_opponent_and_no_result() {
        let game = GameFacts {
            start_at: Some("2026-05-01T00:00:00Z".into()),
            stage: 31,
            last_frame: 600,
            players: vec![
                p(1, 2, Some("ME#1"), "Me"),
                p(2, 2, Some("A#1"), "A"),
                p(3, 2, Some("B#1"), "B"),
                p(4, 2, Some("C#1"), "C"),
            ],
            winner: None,
        };
        let s = summarize(&[game], "ME#1", Some(2026));
        assert_eq!((s.record.games, s.no_result), (1, 1));
        assert!(s.opponents.is_empty());
    }

    #[test]
    fn bad_start_times_count_only_in_all_time() {
        let games = vec![
            g("", 31, 2, ("AA#1", "A"), Some(1), 60),
            g("garbage", 31, 2, ("AA#1", "A"), Some(1), 60),
            g("2026-13-01T00:00:00Z", 31, 2, ("AA#1", "A"), Some(1), 60),
        ];
        assert_eq!(summarize(&games, "ME#1", Some(2026)).record.games, 1);
        let s = summarize(&games, "ME#1", None);
        assert_eq!(s.record.games, 3);
        assert!(s.months.is_empty(), "month 13 is no month");
    }

    #[test]
    fn json_escapes_names() {
        let mut games = sample();
        games[0].players[1].name = "a\"b\\c\n\u{1}".into();
        games[1].players[1].name = "a\"b\\c\n\u{1}".into();
        let s = summarize(&games[..2], "ME#1", Some(2026));
        let j = s.to_json();
        assert!(j.contains(r#""name":"a\"b\\c\n\u0001""#), "{j}");
        assert!(j.starts_with("{\"code\":\"ME#1\",\"year\":2026,\"games\":2,"));
    }

    #[test]
    fn from_replay_reads_codes_and_winner() {
        use replay::testkit::SlpBuilder;
        let file = SlpBuilder::new()
            .player(1, 2, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human)
            .online(1, "One", "ab#1", "u1")
            .code(2, "CD#2")
            .frame(-123, 1, 4, 0.0)
            .frame(-123, 2, 4, 0.0)
            .frame(600, 1, 1, 0.0)
            .frame(600, 2, 0, 0.0)
            .end(2, None)
            .build();
        let f = replay::parse(&file).unwrap();
        let g = GameFacts::from_replay(&f, replay::metadata_start_at(&file));
        assert_eq!(g.players[0].code.as_deref(), Some("AB#1"));
        assert_eq!(g.players[0].name, "One");
        assert_eq!(g.players[1].code.as_deref(), Some("CD#2"));
        assert_eq!(g.winner, Some(1));
        assert_eq!(g.seconds(), 10);
        assert_eq!(g.start_at.as_deref(), Some("2026-11-15T20:00:00Z"));
    }

    /// Offsets for every day of 2020 to 2030: `minutes(day)`.
    fn offsets(minutes: impl Fn(i64) -> i16) -> Offsets {
        let first_day = days_from_civil(2020, 1, 1);
        let last = days_from_civil(2030, 12, 31);
        Offsets {
            first_day,
            minutes: (first_day..=last).map(minutes).collect(),
        }
    }

    #[test]
    fn local_time_moves_month_and_year_edges() {
        // A player seven hours west of UTC: the last evening of May is May's, and New Year's
        // Eve is the old year's.
        let west = offsets(|_| -420);
        assert_eq!(west.local("2026-06-01T00:10:40Z"), "2026-05-31T17:10:40");
        assert_eq!(west.local("2027-01-01T03:00:00Z"), "2026-12-31T20:00:00");
        assert_eq!(
            west.local("2026-05-01T00:00:00.123Z"),
            "2026-04-30T17:00:00"
        );
        // East of UTC, the other way.
        let east = offsets(|_| 540);
        assert_eq!(east.local("2026-12-31T16:30:00Z"), "2027-01-01T01:30:00");
        // Leap day.
        assert_eq!(east.local("2028-02-28T20:00:00Z"), "2028-02-29T05:00:00");
        // Day by day: the offset of the game's own day.
        let dst_from = days_from_civil(2026, 3, 8);
        let dst = offsets(|d| if d >= dst_from { -420 } else { -480 });
        assert_eq!(dst.local("2026-03-07T12:00:00Z"), "2026-03-07T04:00:00");
        assert_eq!(dst.local("2026-03-09T12:00:00Z"), "2026-03-09T05:00:00");
        // Outside the table: the nearest end.
        assert_eq!(dst.local("2019-01-01T12:00:00Z"), "2019-01-01T04:00:00");
        assert_eq!(dst.local("2031-06-01T12:00:00Z"), "2031-06-01T05:00:00");
        // No offsets, or not a time: unchanged.
        assert_eq!(
            Offsets::default().local("2026-06-01T00:10:40Z"),
            "2026-06-01T00:10:40Z"
        );
        assert_eq!(west.local("2026-13-01T00:00:00Z"), "2026-13-01T00:00:00Z");
        assert_eq!(west.local("soon"), "soon");
        // Round trip of the calendar helpers over a long span.
        for d in -800_000..800_000 {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }

    #[test]
    fn local_months_follow_the_player() {
        // Two games on the evening of 31 May, local, west of UTC: May's.
        let west = offsets(|_| -420);
        let games: Vec<GameFacts> = [
            "2026-06-01T00:10:40Z",
            "2026-06-01T05:31:59Z",
            "2026-06-02T12:00:00Z",
        ]
        .iter()
        .map(|at| GameFacts {
            start_at: Some(west.local(at)),
            ..g(at, 31, 2, ("AA#1", "Ann"), Some(1), 600)
        })
        .collect();
        let s = summarize(&games, "ME#1", Some(2026));
        assert_eq!(s.months[4].1.games, 2, "May");
        assert_eq!(s.months[5].1.games, 1, "June");
        assert_eq!(s.busiest_month, Some(("2026-05".to_string(), 2)));
        assert_eq!(
            s.best_streak.unwrap().from.as_deref(),
            Some("2026-05-31T17:10:40")
        );
    }
}
