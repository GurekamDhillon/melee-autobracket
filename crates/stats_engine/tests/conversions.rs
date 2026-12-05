//! Conversion detection against slippi-js 9.1.3 output on synthetic fixtures
//! (`tests/fixtures/conv/*.slp`, made by `examples/conv_fixtures.rs`).

use stats_engine::conversions::{conversions, Conversion, OpeningType};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/conv")
}

fn run(name: &str) -> Vec<Conversion> {
    let bytes = std::fs::read(dir().join(format!("{name}.slp"))).expect("fixture");
    conversions(&replay::frames(&bytes).expect("frames"))
}

fn expected(name: &str) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(dir().join(format!("{name}.slippi.json"))).expect("json");
    let v: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(v["slippi_js_version"], "9.1.3");
    v["conversions"].as_array().expect("conversions").clone()
}

fn fixture_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir())
        .expect("fixture dir")
        .filter_map(|e| {
            let p = e.ok()?.path();
            (p.extension()? == "slp").then(|| p.file_stem().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    names
}

#[test]
fn matches_slippi_js_fixtures() {
    let names = fixture_names();
    assert_eq!(names.len(), 12, "{names:?}");
    for name in names {
        let got = run(&name);
        let want = expected(&name);
        assert_eq!(got.len(), want.len(), "{name}: conversion count");
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            let at = format!("{name}[{i}]");
            assert_eq!(g.victim as u64, w["playerIndex"].as_u64().unwrap(), "{at} victim");
            assert_eq!(g.attacker as u64, w["lastHitBy"].as_u64().unwrap(), "{at} attacker");
            assert_eq!(i64::from(g.start_frame), w["startFrame"].as_i64().unwrap(), "{at} start");
            assert_eq!(g.end_frame.map(i64::from), w["endFrame"].as_i64(), "{at} end");
            let start = w["startPercent"].as_f64().unwrap() as f32;
            assert!((g.start_percent - start).abs() < 1e-4, "{at} start percent");
            let end = w["endPercent"].as_f64().unwrap_or_else(|| w["currentPercent"].as_f64().unwrap()) as f32;
            assert!((g.end_percent - end).abs() < 1e-4, "{at} end percent");
            assert_eq!(g.did_kill, w["didKill"].as_bool().unwrap(), "{at} kill");
            assert_eq!(usize::from(g.moves), w["moves"].as_array().unwrap().len(), "{at} moves");
            let opening = match w["openingType"].as_str().unwrap() {
                "neutral-win" => OpeningType::NeutralWin,
                "counter-attack" => OpeningType::CounterAttack,
                "trade" => OpeningType::Trade,
                other => panic!("{at}: unexpected opening {other}"),
            };
            assert_eq!(g.opening, opening, "{at} opening");
        }
    }
}

#[test]
fn every_scenario_but_barrel_has_a_conversion() {
    for name in fixture_names() {
        let n = run(&name).len();
        if name == "barrel_wait_ignored" {
            assert_eq!(n, 0);
        } else {
            assert!(n >= 1, "{name}");
        }
    }
}

#[test]
fn open_conversion_at_game_end() {
    let got = run("open_at_game_end");
    assert_eq!(got.len(), 1);
    let c = &got[0];
    assert_eq!(c.end_frame, None);
    assert!(!c.did_kill);
    assert!((c.end_percent - 14.0).abs() < 1e-4);
    assert!((c.damage() - 14.0).abs() < 1e-4);
}

#[test]
fn barrel_wait_is_not_a_grab() {
    assert!(run("barrel_wait_ignored").is_empty());
}

#[test]
fn scenario_shapes() {
    let trade = run("trade");
    assert_eq!(trade.len(), 2);
    assert!(trade.iter().all(|c| c.opening == OpeningType::Trade));
    let counter = run("counter_attack");
    assert_eq!(counter.len(), 2);
    assert_eq!(counter[0].opening, OpeningType::NeutralWin);
    assert_eq!(counter[1].opening, OpeningType::CounterAttack);
    let kill = run("combo_kill");
    assert_eq!(kill.len(), 1);
    assert!(kill[0].did_kill);
    assert_eq!(kill[0].moves, 3);
}

#[test]
fn reset_boundary_is_45_frames() {
    // 45 actionable frames keep the conversion going; the 46th ends it.
    let held = run("reset_45");
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].moves, 2);
    let split = run("reset_46");
    assert_eq!(split.len(), 2);
    assert!(split[0].end_frame.is_some());
}

#[test]
fn multi_hit_move_counts_once_unless_counter_restarts() {
    assert_eq!(run("multi_hit_one_move")[0].moves, 1);
    assert_eq!(run("multi_hit_restart")[0].moves, 3);
}
