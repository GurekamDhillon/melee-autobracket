//! Reads a replay folder the way the page does and reports what it found, for checking the
//! parser and the stats on a real folder. Read only: files are opened for reading, nothing is
//! written. The output names codes, so keep it out of the repository.
//!
//!     cargo run -p stats_engine --example scan --release -- <dir> [code]
//!
//! With `MOONWALK_MODEL=<evalbar.bin>` it also runs the frame pass on that code's games (as the
//! page does, every year) and prints the frame stats and win% moments per year, without lines.
//!
//! For every `.slp` under `<dir>`: the fast pass (first 64 KB, last 128 KB) as the page reads
//! it, then the whole file with `replay::parse`, and the two compared. Then the summary of the
//! most frequent code (or `code`) with counts the page does not show: why games have no
//! result, start-time formats, UTC months against the folder's month, costumes played.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use stats_engine::year::stats::{self, GameFacts};

const HEAD: u64 = 64 * 1024;
const TAIL: u64 = 128 * 1024;

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("slp")) {
            out.push(p);
        }
    }
}

fn read_range(f: &mut std::fs::File, at: u64, len: u64) -> std::io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(at))?;
    let mut v = vec![0; len as usize];
    f.read_exact(&mut v)?;
    Ok(v)
}

/// `2026-03-07T18:04:05Z` → `dddd-dd-ddTdd:dd:ddZ`.
fn shape(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_digit() { 'd' } else { c })
        .collect()
}

fn bump<K: Ord>(m: &mut BTreeMap<K, u32>, k: K) {
    *m.entry(k).or_default() += 1;
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(args.get(1).expect("replay dir"));
    let mut files = Vec::new();
    walk(&dir, &mut files);
    files.sort();

    let t0 = std::time::Instant::now();
    let mut games: Vec<GameFacts> = Vec::new();
    // Folder name (the parent directory) per game, same order as `games`.
    let mut folders: Vec<String> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut fast_ok = 0u32;
    let mut needed_whole = 0u32;
    let mut failures: BTreeMap<String, u32> = BTreeMap::new();
    let mut fast_vs_whole: BTreeMap<&str, u32> = BTreeMap::new();
    let mut versions: BTreeMap<String, u32> = BTreeMap::new();
    let mut end_methods: BTreeMap<String, u32> = BTreeMap::new();
    let mut zero_raw = 0u32;
    let mut unfinished_kinds: BTreeMap<&str, u32> = BTreeMap::new();
    // Minutes (rounded to 30) between the file time minus the game's length and the name's time.
    let mut mtime_vs_name: BTreeMap<i64, u32> = BTreeMap::new();
    let mut bytes = 0u64;

    for path in &files {
        let Ok(mut f) = std::fs::File::open(path) else {
            bump(&mut failures, "cannot open".to_string());
            continue;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        bytes += len;
        let fast = if len <= HEAD + TAIL {
            None
        } else {
            let head = read_range(&mut f, 0, HEAD).unwrap();
            let tail = read_range(&mut f, len - TAIL, TAIL).unwrap();
            Some(replay::parse_head_tail(&head, &tail, len))
        };
        let mut whole = Vec::new();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.read_to_end(&mut whole).unwrap();
        if whole.len() > 15 && whole[11..15] == [0, 0, 0, 0] {
            zero_raw += 1;
        }
        let unfinished_file = replay::is_unfinished(&whole);
        let full = if unfinished_file {
            replay::parse_unfinished(&whole)
        } else {
            replay::parse(&whole)
        };
        if unfinished_file {
            if let Ok(w) = &full {
                let humans: Vec<u8> = w
                    .players
                    .iter()
                    .filter(|p| p.kind == replay::PlayerKind::Human)
                    .map(|p| p.port)
                    .collect();
                let zero: Vec<u8> = w
                    .finals
                    .iter()
                    .filter(|f| f.stocks == 0)
                    .map(|f| f.port)
                    .collect();
                let why = if humans.len() != 2 {
                    "unfinished: not 2 humans"
                } else if w.end.is_some() {
                    "unfinished: has Game End"
                } else if w.finals.len() < 2 {
                    "unfinished: finals incomplete"
                } else if zero.len() == 1 {
                    "unfinished: exactly one at 0 stocks"
                } else if zero.is_empty() {
                    if w.last_frame >= (w.timer_secs as i32) * 60 - 1 {
                        "unfinished: no 0 stocks, timer out"
                    } else {
                        "unfinished: no 0 stocks, mid-game"
                    }
                } else {
                    "unfinished: both 0"
                };
                bump(&mut unfinished_kinds, why);
                let mt = std::fs::metadata(path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if let Some(mt) = mt {
                    // Game_YYYYMMDDTHHMMSS.slp (local time); compare to mtime (UTC) as hours apart.
                    if let Some(ts) = name.strip_prefix("Game_").and_then(|n| n.get(..15)) {
                        let p = |a: usize, b: usize| {
                            ts.get(a..b)
                                .and_then(|x| x.parse::<i64>().ok())
                                .unwrap_or(0)
                        };
                        let days = days_from_civil(p(0, 4), p(4, 6), p(6, 8));
                        let local = days * 86400 + p(9, 11) * 3600 + p(11, 13) * 60 + p(13, 15);
                        let game = i64::from(w.last_frame.max(0)) / 60;
                        let diff_min = (mt - game - local) / 60;
                        bump(
                            &mut mtime_vs_name,
                            (diff_min as f64 / 30.0).round() as i64 * 30,
                        );
                    }
                }
            }
        }
        let start_at = replay::metadata_start_at(&whole);
        let facts = match (&fast, &full) {
            (Some(Ok(q)), Ok(w)) => {
                fast_ok += 1;
                let mut a = q.facts.clone();
                let mut b = w.clone();
                a.has_gecko = false;
                b.has_gecko = false;
                a.gecko_sha256 = None;
                b.gecko_sha256 = None;
                bump(
                    &mut fast_vs_whole,
                    if a == b && q.start_at == start_at {
                        "same"
                    } else {
                        "DIFFERENT"
                    },
                );
                Some(q.facts.clone())
            }
            (Some(Ok(_)), Err(_)) => {
                bump(&mut fast_vs_whole, "fast ok, whole failed");
                eprintln!(
                    "fast ok, whole failed: {} {:?}",
                    path.display(),
                    full.as_ref().err()
                );
                fast.as_ref()
                    .unwrap()
                    .as_ref()
                    .ok()
                    .map(|q| q.facts.clone())
            }
            (_, Ok(w)) => {
                if fast.is_some() {
                    needed_whole += 1;
                }
                Some(w.clone())
            }
            (_, Err(e)) => {
                bump(
                    &mut failures,
                    format!("{e} ({len} bytes)").replace(
                        &format!("({len} bytes)"),
                        if len < 1024 { "(< 1 KB)" } else { "(>= 1 KB)" },
                    ),
                );
                None
            }
        };
        let Some(facts) = facts else { continue };
        let v = facts.slippi_version;
        bump(&mut versions, format!("{}.{}", v[0], v[1]));
        bump(
            &mut end_methods,
            facts.end.as_ref().map_or("no Game End".to_string(), |e| {
                format!("method {}", e.method)
            }),
        );
        names.push(path.file_name().unwrap().to_string_lossy().into_owned());
        folders.push(
            path.parent()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        games.push(GameFacts::from_replay(&facts, start_at));
        paths.push(path.clone());
    }
    let elapsed = t0.elapsed();

    let ov = stats::overview(&games);
    let code = args
        .get(2)
        .cloned()
        .or_else(|| ov.codes.first().map(|c| c.code.clone()))
        .unwrap_or_default();

    println!(
        "files {} ({} bytes) in {:.1}s (fast pass + whole read)",
        files.len(),
        bytes,
        elapsed.as_secs_f64()
    );
    println!("fast pass ok {fast_ok}; fast pass doubted, whole ok {needed_whole}");
    println!("fast vs whole {fast_vs_whole:?}");
    println!("unreadable {failures:?}");
    println!("raw length 0 (crashed/unfinished writes) {zero_raw}");
    println!("unfinished kinds {unfinished_kinds:?}");
    println!("unfinished: (file time - game length) - name time, minutes {mtime_vs_name:?}");
    println!(
        "games {}; no code {}; years {:?}",
        ov.replays, ov.no_code, ov.years
    );
    println!(
        "top codes: {:?}",
        ov.codes
            .iter()
            .take(5)
            .map(|c| (c.code.as_str(), c.games))
            .collect::<Vec<_>>()
    );
    println!("versions {versions:?}");
    println!("end methods {end_methods:?}");

    // The player's games, with why a result is missing.
    let mut shapes: BTreeMap<String, u32> = BTreeMap::new();
    let mut no_result: BTreeMap<&str, u32> = BTreeMap::new();
    let mut month_vs_folder: BTreeMap<&str, u32> = BTreeMap::new();
    let mut costumes: BTreeMap<(u8, u8), u32> = BTreeMap::new();
    let mut not_mine_folders: BTreeMap<String, u32> = BTreeMap::new();
    let (mut w, mut l) = (0, 0);
    let mut frames_min = i32::MAX;
    let mut frames_max = i32::MIN;
    for ((g, folder), name) in games.iter().zip(&folders).zip(&names) {
        let Some(me) = g
            .players
            .iter()
            .find(|p| p.code.as_deref() == Some(code.as_str()))
        else {
            bump(&mut not_mine_folders, folder.clone());
            continue;
        };
        frames_min = frames_min.min(g.last_frame);
        frames_max = frames_max.max(g.last_frame);
        bump(&mut costumes, (me.character, me.costume));
        match &g.start_at {
            Some(s) => {
                bump(&mut shapes, shape(s));
                let m = s.get(..7).unwrap_or("");
                bump(
                    &mut month_vs_folder,
                    if folder.len() >= 7 && folder.starts_with(char::is_numeric) {
                        if folder.starts_with(m) {
                            "same month"
                        } else {
                            eprintln!("month: folder {folder} startAt {s} file {name}");
                            "different month"
                        }
                    } else {
                        "folder not a month"
                    },
                );
            }
            None => bump(&mut shapes, "(none)".to_string()),
        }
        match g.winner.map(|x| x == me.port) {
            Some(true) => w += 1,
            Some(false) => l += 1,
            None => {
                let humans = g.players.len();
                let why = if humans != 2 {
                    "not two players"
                } else {
                    "1v1 without a result (see end methods)"
                };
                bump(&mut no_result, why);
            }
        }
    }
    let s = stats::summarize(&games, &code, None);
    println!(
        "code {code}: games {} W {w} L {l} (summary {}-{}, no result {})",
        s.record.games, s.record.wins, s.record.losses, s.no_result
    );
    println!("no result {no_result:?}");
    println!("start time shapes {shapes:?}");
    println!("UTC month vs folder {month_vs_folder:?}");
    println!("games without {code}, by folder {not_mine_folders:?}");
    println!("last frame min {frames_min} max {frames_max}");
    println!("costumes (external char, costume) {costumes:?}");
    println!(
        "characters {:?}",
        s.characters
            .iter()
            .map(|(c, r)| (*c, r.games))
            .collect::<Vec<_>>()
    );
    println!("months {:?}", s.months);
    println!(
        "streak {:?} longest {:?}",
        s.best_streak,
        s.longest.as_ref().map(|l| (l.seconds, &l.start_at))
    );
    if let Some(m) = std::env::var_os("MOONWALK_MODEL") {
        frame_pass(
            &games,
            &paths,
            &code,
            &ov.years,
            &std::fs::read(m).expect("model"),
        );
    }
}

/// The page's frame pass on `code`'s games, then its numbers per year (no win% lines).
fn frame_pass(games: &[GameFacts], paths: &[PathBuf], code: &str, years: &[i32], model: &[u8]) {
    let wp = stats_engine::winprob::WinProb::from_bytes(model).expect("weights");
    let t0 = std::time::Instant::now();
    let mut read = Vec::new();
    let mut failed = 0;
    for (g, p) in games.iter().zip(paths) {
        if g.players.len() != 2 || g.player_with(code).is_none() {
            continue;
        }
        match std::fs::read(p)
            .ok()
            .and_then(|b| stats_engine::year::play::analyse_file(&b, Some(&wp)))
        {
            Some(f) => read.push((g, f)),
            None => failed += 1,
        }
    }
    println!(
        "frame pass: {} games read whole, {failed} not, in {:.1}s",
        read.len(),
        t0.elapsed().as_secs_f64()
    );
    let refs: Vec<(&GameFacts, &stats_engine::year::play::GameFrames)> =
        read.iter().map(|(g, f)| (*g, f)).collect();
    let mut ys: Vec<Option<i32>> = years.iter().copied().map(Some).collect();
    ys.push(None);
    for y in ys {
        let p = stats_engine::year::play::play_year(&refs, code, y);
        let at = |m: &Option<stats_engine::year::play::WinMoment>| {
            m.as_ref().map(|m| {
                (
                    (m.p * 1000.0).round() / 1000.0,
                    m.frame,
                    m.game.start_at.clone(),
                    m.game.stage,
                    m.game.won,
                    m.line.iter().map(|x| x.1).fold(f32::INFINITY, f32::min),
                    m.line.iter().map(|x| x.1).fold(0.0, f32::max),
                )
            })
        };
        println!(
            "year {y:?}: games {} lost {} taken {} avg stock {:?} fastest {:?} longest {:?}",
            p.games,
            p.stocks_lost,
            p.stocks_taken,
            p.avg_stock.map(|a| (a / 60.0 * 10.0).round() / 10.0),
            p.fastest_taken
                .as_ref()
                .map(|s| (s.frames, s.game.start_at.clone())),
            p.longest_survived
                .as_ref()
                .map(|s| (s.frames, s.game.start_at.clone())),
        );
        if let Some(w) = &p.win {
            println!("  win% games {}", w.games);
            println!(
                "  comeback (p, frame, at, stage, won, line min, line max) {:?}",
                at(&w.comeback)
            );
            println!("  throw {:?}", at(&w.throw));
            println!(
                "  swing {:?} to {:?}",
                at(&w.swing),
                w.swing.as_ref().map(|s| s.to_frame)
            );
            println!(
                "  months {:?}",
                w.months
                    .iter()
                    .map(|m| (
                        m.month.clone(),
                        m.games,
                        (m.avg_low * 1000.0).round() / 1000.0
                    ))
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
