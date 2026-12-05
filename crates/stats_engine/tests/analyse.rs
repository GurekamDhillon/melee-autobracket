//! The runtime API: `analyse` over a whole replay or its frames, the frames blob, and the
//! wasm entry points (natively). Synthetic weights and games only.

use replay::testkit::SlpBuilder;
use replay::{FrameState, PlayerKind};
use stats_engine::analyse::{analyse, analyse_frames, danger_summary, GameModels, Models, DANGER_EVERY};
use stats_engine::blob::{from_blob, to_blob};
use stats_engine::testkit::{
    constant_danger, site_danger_weights, site_punish_weights, synthetic_game, synthetic_weights,
};
use stats_engine::{conversions, habits};

fn slp(version: [u8; 4], ports: &[u8]) -> Vec<u8> {
    let mut b = SlpBuilder::new().version(version);
    for &p in ports {
        b = b.player(p, 2, PlayerKind::Human);
    }
    for f in -123..200 {
        for &p in ports {
            b = b.frame(f, p, 4, 0.0);
        }
    }
    b.end(2, None).build()
}

fn models(danger: Option<Vec<u8>>, punish: bool) -> Models {
    let mut m = Models::default();
    if let Some(d) = danger {
        m.set("danger", &d).unwrap();
    }
    if punish {
        m.set("punish", &synthetic_weights("punish", "mlp", &["dmg", "kill"], 5)).unwrap();
    }
    m
}

#[test]
fn analyse_rejects_old_and_non_1v1() {
    let m = Models::default();
    assert!(analyse(&m, &slp([3, 7, 0, 0], &[1, 2])).is_err());
    assert!(analyse(&m, &slp([3, 8, 0, 0], &[1, 2, 3])).is_err());
    assert!(analyse(&m, b"not a replay").is_err());
    let g = analyse(&m, &slp([3, 8, 0, 0], &[1, 2])).unwrap();
    assert_eq!(g.lower_port, 1);
}

#[test]
fn analyse_without_models_still_counts_habits_and_conversions() {
    let frames = synthetic_game(3000, 1);
    let g = analyse_frames(&Models::default(), &frames);
    assert!(g.danger.is_none() && g.danger_time.is_none() && g.danger_peak.is_none());
    let conv = conversions(&frames);
    assert!(conv.len() >= 10, "the synthetic game has conversions");
    assert_eq!(g.openings.len(), conv.len());
    for (o, c) in g.openings.iter().zip(&conv) {
        assert_eq!(&o.conv, c);
        assert!(o.expected.is_none() && o.p_kill.is_none());
    }
    assert_eq!(g.habits, habits(&frames));
    assert!(g.habits[0].tech[0] + g.habits[1].tech[0] > 0, "the synthetic game has techs");
    assert!(g.ids.is_empty());
    assert_eq!(g.lower_port, 1);
}

#[test]
fn analyse_with_models_fills_everything() {
    let frames = synthetic_game(3000, 2);
    let m = models(Some(synthetic_weights("danger", "mlp", &["p"], 4)), true);
    let g = analyse_frames(&m, &frames);
    assert!(g.danger.is_some());
    for o in &g.openings {
        let (e, k) = (o.expected.unwrap(), o.p_kill.unwrap());
        assert!((0.0..=150.0).contains(&e), "expected {e}");
        assert!((0.0..=1.0).contains(&k), "p_kill {k}");
    }
    assert_eq!(g.ids.len(), 2);
    assert_eq!(g.ids["danger"].len(), 12);
    assert!(g.ids.contains_key("punish"));
}

#[test]
fn danger_series_every_10_and_last() {
    let frames = synthetic_game(1000, 3); // frames -123..=876
    for arch in ["mlp", "gru"] {
        let m = models(Some(synthetic_weights("danger", arch, &["p"], 6)), false);
        let g = analyse_frames(&m, &frames);
        let d = g.danger.as_ref().unwrap();
        for side in d {
            let at: Vec<i32> = side.iter().map(|&(f, _)| f).collect();
            let mut want: Vec<i32> = (0..=876).step_by(DANGER_EVERY).collect();
            want.push(876);
            assert_eq!(at, want, "{arch}");
            assert!(side.iter().all(|&(_, p)| (0.0..=1.0).contains(&p)), "{arch}");
        }
        assert_ne!(d[0], d[1], "{arch}: each side from its own point of view");
        // The last frame is not repeated when it is on the grid.
        let g = analyse_frames(&m, &frames[..124 + 870]);
        assert_eq!(g.danger.unwrap()[0].last().unwrap().0, 870);
    }
}

#[test]
fn danger_time_threshold_half() {
    let frames = synthetic_game(500, 4);
    // sigmoid(0) is exactly 0.5, which counts as in danger.
    let g = analyse_frames(&models(Some(constant_danger(0.0)), false), &frames);
    assert_eq!(g.danger_time, Some([1.0, 1.0]));
    assert_eq!(g.danger_peak.unwrap()[0], (0, 0.5));
    let g = analyse_frames(&models(Some(constant_danger(-0.001)), false), &frames);
    assert_eq!(g.danger_time, Some([0.0, 0.0]));
    // Hand-set series: share of points >= 0.5, and the first highest point.
    let s = [(0, 0.2), (10, 0.5), (20, 0.9), (30, 0.49), (40, 0.9)];
    assert_eq!(danger_summary(&s), (0.6, (20, 0.9)));
    assert_eq!(danger_summary(&[]), (0.0, (0, 0.0)));
}

#[test]
fn blob_roundtrip() {
    let f = synthetic_game(400, 5);
    let b = to_blob(&f);
    assert_eq!(&b[..4], b"SMFR");
    assert_eq!(b.len(), 4 + 4 + 2 + f.len() * (4 + 2 * 60));
    assert_eq!(from_blob(&b).unwrap(), f);
    assert!(from_blob(&b[..b.len() - 1]).is_none(), "truncated");
    assert!(from_blob(&b[..9]).is_none());
    let mut long = b.clone();
    long.push(0);
    assert!(from_blob(&long).is_none(), "trailing bytes");
    let mut bad = b.clone();
    bad[0] = b'X';
    assert!(from_blob(&bad).is_none(), "magic");
    assert_eq!(from_blob(&to_blob(&[])).unwrap(), Vec::<FrameState>::new());
}

#[test]
fn models_set_checks_kind_and_model() {
    let mut m = Models::default();
    let d = synthetic_weights("danger", "mlp", &["p"], 1);
    let p = synthetic_weights("punish", "mlp", &["dmg", "kill"], 1);
    assert!(m.set("punish", &d).is_err(), "danger weights as punish");
    assert!(m.set("danger", &p).is_err(), "punish weights as danger");
    assert!(m.set("winprob", &d).is_err());
    assert!(m.set("habits", b"{").is_err());
    assert!(m.set("habits", &vec![b' '; 3 << 20]).unwrap_err().contains("cap"));
    let id = m.set("danger", &d).unwrap();
    assert_eq!(id.len(), 12);
    let pop = br#"{"version":"abc123","bands":[0,1,2],"min_n":1,"cells":{}}"#;
    assert_eq!(m.set("habits", pop).unwrap(), "abc123");
    // A punish model without one of its heads is refused.
    assert!(m
        .set("punish", &synthetic_weights("punish", "mlp", &["dmg"], 1))
        .is_err());
}

#[test]
fn wasm_api_natively() {
    use stats_engine::wasm;
    let frames = synthetic_game(1200, 6);
    assert_eq!(wasm::set_model("danger", &synthetic_weights("danger", "mlp", &["p"], 2)), 1);
    assert_eq!(wasm::set_model("danger", b"nope"), 0);
    assert!(wasm::last_result().contains("danger: bad magic"), "{}", wasm::last_result());
    let v: serde_json::Value = serde_json::from_str(&wasm::analyse_blob_json(&to_blob(&frames))).unwrap();
    assert!(v["danger"][0].as_array().unwrap().len() > 10, "{v}");
    assert_eq!(v["lower_port"], 1);
    assert!(v["openings"][0]["conv"]["start_frame"].is_i64(), "{v}");
    let v: serde_json::Value = serde_json::from_str(&wasm::analyse_blob_json(b"SMFR")).unwrap();
    assert!(v["error"].is_string());
    let v: serde_json::Value = serde_json::from_str(&wasm::analyse_slp_json(b"junk")).unwrap();
    assert!(v["error"].is_string());
    let counts = r#"{"tech":[1,1,0,2],"oos":[0,0,0,0,0,0,0],"ledge":[0,0,0,0,0],"getup":[3,0,0,1]}"#;
    let v: serde_json::Value = serde_json::from_str(&wasm::shrink_json(counts.as_bytes(), 1, 18, 255)).unwrap();
    assert_eq!(v["tech"][3], 0.5);
    assert!(v["oos"].is_null());
    let v: serde_json::Value = serde_json::from_str(&wasm::shrink_json(b"[", 1, 18, 255)).unwrap();
    assert!(v["error"].is_string());
}

/// `GameModels` serialises to the JSON the pages read.
#[test]
fn game_models_json_shape() {
    let frames = synthetic_game(600, 7);
    let g: GameModels = analyse_frames(&Models::default(), &frames);
    let v = serde_json::to_value(&g).unwrap();
    for k in ["lower_port", "danger", "danger_time", "danger_peak", "openings", "habits", "ids"] {
        assert!(v.get(k).is_some(), "{k} in {v}");
    }
}

/// 3 synthetic 8,000-frame games with danger and punish weights of the shipped sizes (Task 10:
/// danger mlp h=640; Task 11: punish mlp h=128 with the move embedding), natively.
/// `SITE_SPEED_ARCH=gru` and `SITE_SPEED_H` time other candidates.
#[test]
#[ignore = "timing; run with --release -- --ignored"]
fn speed_one_set() {
    let arch = std::env::var("SITE_SPEED_ARCH").unwrap_or_else(|_| "mlp".into());
    let h: usize = std::env::var("SITE_SPEED_H").map_or(640, |v| v.parse().unwrap());
    let mut m = Models::default();
    m.set("danger", &site_danger_weights(&arch, h, 9)).unwrap();
    m.set("punish", &site_punish_weights(128, 5)).unwrap();
    let games: Vec<Vec<FrameState>> = (0..3).map(|s| synthetic_game(8000 + 123, s)).collect();
    let t = std::time::Instant::now();
    for g in &games {
        let r = analyse_frames(&m, g);
        assert!(r.danger.is_some());
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    eprintln!("speed_one_set ({arch}, h={h}, punish h=128): {ms:.1} ms for 3 games");
    assert!(ms < 250.0, "{ms:.1} ms");
}
