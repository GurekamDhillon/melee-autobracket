//! Moonwalk's output across its fold into the stats engine: the page's summary JSON and the
//! frame pass's bytes ([`stats_engine::year::play::GameFrames::to_bytes`]) for a synthetic year (`examples/synthetic.rs`,
//! no real players) must equal what the pre-fold crate wrote to `tests/fixtures/`.
//!
//! The games go in as the page sends them: head and tail per file (the whole file when the
//! parser asks), then the frame pass through a worker's `analyse` and the page's `put_frames`.
//! The fixtures were written by the pre-fold `moonwalk` crate (`MOONWALK_BLESS=1`); they are
//! never rewritten from this crate.

#[allow(dead_code)]
#[path = "../examples/synthetic.rs"]
mod synthetic;

use std::path::PathBuf;
use std::sync::Mutex;

use stats_engine::wasm_mw::{
    add_game, analyse, frame_targets, mw_reset, put_frames, set_model, set_site_model, summary_json, NEED_WHOLE,
};
use sha2::{Digest, Sha256};

fn model_bytes() -> Vec<u8> {
    stats_engine::testkit::winprob_model_bytes(0)
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

const HEAD: usize = 64 * 1024;
const TAIL: usize = 128 * 1024;
/// The page's parser is one global state: the tests take turns.
static TURN: Mutex<()> = Mutex::new(());

fn year() -> Vec<Vec<u8>> {
    synthetic::year(60, 7, 7)
}

/// Every game through the fast pass, then the frame pass on the most frequent code's games
/// (returned: the games it read).
fn load(files: &[Vec<u8>], model: bool) -> Vec<u32> {
    load_with(files, model, false)
}

/// The site models' kinds: an empty buffer unloads one.
const SITE: [&str; 3] = ["danger", "punish", "habits"];

/// The synthetic site models (hand-made danger and punish weights, a made-up habits table for
/// every pair the synthetic years play), or none of them.
fn site_models(on: bool) {
    for kind in SITE {
        let bytes = match (on, kind) {
            (false, _) => Vec::new(),
            (true, "danger") => stats_engine::testkit::demo_danger(),
            (true, "punish") => stats_engine::testkit::demo_punish(),
            (true, _) => {
                let mine = [1u8, 22, 18, 7];
                let theirs = [18u8, 1, 22, 7, 15, 2, 9, 12];
                let pairs: Vec<(u8, u8)> = mine.iter().flat_map(|&a| theirs.map(|b| (a, b))).collect();
                stats_engine::testkit::demo_habits_pop(&pairs).into_bytes()
            }
        };
        let ok = set_site_model(kind, &bytes);
        assert_eq!(ok, i32::from(on), "{kind}");
    }
}

fn load_with(files: &[Vec<u8>], model: bool, site: bool) -> Vec<u32> {
    mw_reset();
    set_model(&if model { model_bytes() } else { Vec::new() });
    site_models(site);
    for f in files {
        let len = f.len() as u64;
        if f.len() <= HEAD + TAIL || add_game(&f[..HEAD], &f[f.len() - TAIL..], len) == NEED_WHOLE {
            add_game(f, &[], len);
        }
    }
    let list = targets();
    for &i in &list {
        put_frames(i, &analyse(&files[i as usize]));
    }
    list
}

fn targets() -> Vec<u32> {
    let list = frame_targets("");
    let inner = list.trim_start_matches('[').trim_end_matches(']');
    inner.split(',').filter(|s| !s.is_empty()).map(|s| s.parse().unwrap()).collect()
}

fn check(name: &str, got: &str) {
    let path = fixtures().join(name);
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert!(want == got, "{name} changed:\nwant {want}\n got {got}");
}

#[test]
fn summary_unchanged() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    summary_matches_fixtures();
}

fn summary_matches_fixtures() {
    let files = year();
    for (model, tag) in [(false, ""), (true, "_model")] {
        load(&files, model);
        for (year, ytag) in [(0, ""), (2026, "_2026")] {
            check(&format!("moonwalk_summary_before{tag}{ytag}.json"), &summary_json("", year));
        }
    }
}

#[test]
fn gameframes_bytes_unchanged() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let files = year();
    let mut out = String::from("{");
    for (model, tag) in [(false, "plain"), (true, "model")] {
        let rows: Vec<String> = load(&files, model)
            .into_iter()
            .map(|i| {
                let b = analyse(&files[i as usize]);
                let h: String = Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect();
                format!("[{i},{},\"{h}\"]", b.len())
            })
            .collect();
        if tag == "model" {
            out.push(',');
        }
        out.push_str(&format!("\n\"{tag}\":[\n{}\n]", rows.join(",\n")));
    }
    out.push_str("\n}\n");
    check("moonwalk_gameframes_before.json", &out);
}

/// The site models' year: 40 synthetic games with every frame (`year_models_each`).
fn model_year(count: u32) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    synthetic::year_models_each(count, 3, |f| out.push(f));
    out
}

#[test]
fn play_year_has_models_sections_with_synthetic_weights() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let files = model_year(40);
    let read = load_with(&files, false, true);
    assert_eq!(read.len(), 40);
    let j: serde_json::Value = serde_json::from_str(&summary_json("", 2026)).unwrap();
    site_models(false);
    let m = &j["play"]["models"];
    assert!(m.is_object(), "{}", j["play"]);
    // Danger: the player's time in danger per month, weighted by time.
    let months = m["danger_by_month"].as_array().expect("danger_by_month");
    assert!(!months.is_empty());
    let (mut games, mut points, mut over) = (0, 0.0, 0.0);
    for row in months {
        assert!(row["month"].as_str().unwrap().starts_with("2026-"), "{row}");
        let share = row["time_share"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&share), "{row}");
        games += row["games"].as_u64().unwrap();
        // Each month's weight (its danger points), so months pool into quarters exactly.
        let p = row["points"].as_u64().expect("points") as f64;
        assert!(p > 0.0, "{row}");
        points += p;
        over += p * share;
    }
    assert_eq!(games, 40);
    let total = m["danger_time"].as_f64().unwrap();
    assert!(total > 0.0 && total < 1.0, "{total}");
    assert!((over / points - total).abs() < 0.002, "{} vs {total}", over / points);
    // Openings: the player's conversions the punish model valued, and their sums.
    let o = &m["openings"];
    assert!(o["n"].as_u64().unwrap() > 40, "{o}");
    assert!(o["actual"].as_f64().unwrap() > 0.0, "{o}");
    assert!(o["expected"].as_f64().unwrap() > 0.0, "{o}");
    // Habits: summed counts and the shrunk splits for the most played pair (band none).
    let h = &m["habits"];
    for (group, len) in [("tech", 4), ("oos", 7), ("ledge", 5), ("getup", 4)] {
        let counts = h["counts"][group].as_array().unwrap();
        assert_eq!(counts.len(), len, "{group}");
        assert!(counts.iter().map(|c| c.as_u64().unwrap()).sum::<u64>() > 0, "{group}");
        let split = h["splits"][group].as_array().unwrap();
        let sum: f64 = split.iter().map(|x| x.as_f64().unwrap()).sum();
        // Each share has three decimals.
        assert!((sum - 1.0).abs() < 0.005, "{group} {sum}");
        let pop = h["pop"][group].as_array().unwrap();
        assert_eq!(pop.len(), len, "{group}");
    }
    // The pair (internal ids) is one the year plays: the player's characters (Fox, Falco,
    // Marth, Sheik) against the pool's.
    let pair: Vec<u64> = h["pair"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect();
    assert!([1, 22, 18, 7].contains(&pair[0]) && pair.len() == 2, "{h}");
}

#[test]
fn play_year_without_models_has_none() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // The same games without site models: no models key at all (not null).
    let files = model_year(12);
    load_with(&files, false, false);
    for year in [0, 2026] {
        let j = summary_json("", year);
        assert!(!j.contains("\"models\""), "{j}");
        let v: serde_json::Value = serde_json::from_str(&j).unwrap();
        assert!(v["play"].get("models").is_none());
        assert_eq!(v["play"]["games"], 12);
    }
    // And the pre-fold fixtures still hold.
    summary_matches_fixtures();
}

/// 1,000 games with every frame, the site models at their shipped sizes (danger mlp h=640,
/// punish mlp h=128, synthetic weights), through the page's calls: the worker's `analyse` on
/// threads (as the page's four workers), the page's `put_frames`, then the summary.
#[test]
#[ignore = "timing; run with --release -- --ignored"]
fn year_speed_1000_games() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    mw_reset();
    set_model(&[]);
    assert_eq!(set_site_model("danger", &stats_engine::testkit::site_danger_weights("mlp", 640, 9)), 1);
    assert_eq!(set_site_model("punish", &stats_engine::testkit::site_punish_weights(128, 5)), 1);
    // Made 100 at a time (a whole year of files is gigabytes); only the page's calls are timed.
    let mut busy = std::time::Duration::ZERO;
    let mut bytes = 0usize;
    let mut batch: Vec<Vec<u8>> = Vec::new();
    let flush = |batch: &mut Vec<Vec<u8>>, busy: &mut std::time::Duration| {
        let t = std::time::Instant::now();
        let first = stats_engine::wasm_mw::mw_game_count();
        for f in batch.iter() {
            assert_eq!(add_game(f, &[], f.len() as u64), stats_engine::wasm_mw::ADDED);
        }
        let lanes = 4;
        let out: Vec<Vec<(u32, Vec<u8>)>> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..lanes)
                .map(|k| {
                    let batch = &*batch;
                    s.spawn(move || {
                        (k..batch.len())
                            .step_by(lanes)
                            .map(|i| (first + i as u32, analyse(&batch[i])))
                            .collect()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (i, b) in out.into_iter().flatten() {
            assert_eq!(put_frames(i, &b), stats_engine::wasm_mw::ADDED);
        }
        *busy += t.elapsed();
        batch.clear();
    };
    synthetic::year_models_each(1000, 5, |f| {
        bytes += f.len();
        batch.push(f);
        if batch.len() == 100 {
            flush(&mut batch, &mut busy);
        }
    });
    flush(&mut batch, &mut busy);
    assert_eq!(stats_engine::wasm_mw::mw_game_count(), 1000);
    let t = std::time::Instant::now();
    let j = summary_json("", 0);
    let secs = (busy + t.elapsed()).as_secs_f64();
    site_models(false);
    eprintln!("year_speed_1000_games: {secs:.2} s for 1000 games ({} MB), 4 threads", bytes >> 20);
    assert!(j.contains("\"models\":{"), "{}", &j[..200.min(j.len())]);
    assert!(secs < 20.0, "{secs:.2} s");
}
