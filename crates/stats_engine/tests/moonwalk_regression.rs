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

use stats_engine::wasm_mw::{add_game, analyse, frame_targets, mw_reset, put_frames, set_model, summary_json, NEED_WHOLE};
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
    mw_reset();
    set_model(&if model { model_bytes() } else { Vec::new() });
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
