//! Habit counting, population-table fallback and shrinkage, on synthetic games.

use replay::testkit::SlpBuilder;
use replay::{PlayerFrame, PlayerKind};
use stats_engine::habits::{habits, shrink, HabitCounts, PopTable, SHRINK_K};

const WAIT: u16 = 0x0E;
const FOX: u8 = 1;
const FALCON: u8 = 2;
const MARTH: u8 = 18;

/// One player's script: `(action, frames)` runs back to back.
type Script = Vec<(u16, usize)>;

/// A 1v1 game where P1 (at x=0, facing +1) follows `p1` and P2 (at x=30) stands in Wait.
fn game(c1: u8, p1: &Script) -> Vec<replay::FrameState> {
    let acts: Vec<u16> = p1.iter().flat_map(|&(a, n)| std::iter::repeat_n(a, n)).collect();
    let mut b = SlpBuilder::new().player(1, c1, PlayerKind::Human).player(2, FALCON, PlayerKind::Human);
    for (t, &a) in acts.iter().enumerate() {
        let f = t as i32 - 123;
        for port in 1..=2u8 {
            let me = port == 1;
            let st = PlayerFrame {
                port,
                char_id: if me { c1 } else { FALCON },
                action: if me { a } else { WAIT },
                x: if me { 0.0 } else { 30.0 },
                facing: if me { 1.0 } else { -1.0 },
                stocks: 4,
                ..PlayerFrame::default()
            };
            b = b.pre_frame(f, port).frame_state(f, port, st);
        }
    }
    replay::frames(&b.end(7, None).build()).expect("frames")
}

fn one(c1: u8, p1: &Script) -> HabitCounts {
    habits(&game(c1, p1))[0].clone()
}

#[test]
fn tech_toward_and_away() {
    let h = one(FOX, &vec![(WAIT, 5), (0xC8, 10), (WAIT, 5), (0xC9, 10), (WAIT, 5)]);
    assert_eq!(h.tech, [0, 1, 1, 0]);
    // Facing +1 at x=0 with the opponent at +30: 0xC8 goes toward, 0xC9 away.
    let h = one(FOX, &vec![(WAIT, 5), (0xC7, 10), (WAIT, 5)]);
    assert_eq!(h.tech, [1, 0, 0, 0]);
}

#[test]
fn missed_tech_counts() {
    let h = one(FOX, &vec![(WAIT, 5), (0xB7, 10), (WAIT, 5), (0xBF, 10), (WAIT, 3)]);
    assert_eq!(h.tech, [0, 0, 0, 2]);
}

#[test]
fn getup_roll_direction() {
    let h = one(
        FOX,
        &vec![(0xB8, 5), (0xBC, 10), (0xB8, 5), (0xBD, 10), (0xC0, 5), (0xC5, 10), (0xB8, 5), (0xBA, 5), (0xC0, 5), (0xC3, 5)],
    );
    // forward toward, back away, back (cousin state) away, stand, attack.
    assert_eq!(h.getup, [1, 1, 2, 1]);
}

#[test]
fn ledge_options_each_once() {
    let h = one(
        FOX,
        &vec![
            (0xFC, 3), (0xFD, 20), (0xFE, 10), (WAIT, 3), // getup
            (0xFD, 20), (0x102, 10), (WAIT, 3), // roll
            (0xFD, 20), (0x104, 10), (WAIT, 3), // jump
            (0xFD, 20), (0x100, 10), (WAIT, 3), // attack
            (0xFD, 20), (0x1D, 10), // drop
        ],
    );
    assert_eq!(h.ledge, [1, 1, 1, 1, 1]);
}

#[test]
fn ledge_hit_is_not_drop() {
    let h = one(FOX, &vec![(0xFD, 20), (0x4B, 10), (WAIT, 3), (0xFD, 20), (0x04, 10)]);
    assert_eq!(h.ledge, [0; 5]);
}

#[test]
fn oos_wavedash_vs_jump() {
    let wd = vec![(WAIT, 5), (0xB5, 10), (0xB3, 2), (0x18, 4), (0xEC, 10), (WAIT, 3)];
    assert_eq!(one(FOX, &wd).oos, [0, 0, 0, 0, 0, 0, 1]);
    let jump = vec![(WAIT, 5), (0xB5, 10), (0xB3, 2), (0x18, 4), (0x19, 10), (WAIT, 3)];
    assert_eq!(one(FOX, &jump).oos, [1, 0, 0, 0, 0, 0, 0]);
    let up_smash = vec![(0xB5, 10), (0xB4, 1), (0x18, 2), (0x3F, 10)];
    assert_eq!(one(FOX, &up_smash).oos, [0, 0, 0, 1, 0, 0, 0]);
    let grab = vec![(0xB5, 10), (0xB3, 1), (0xD4, 10)];
    assert_eq!(one(FOX, &grab).oos, [0, 1, 0, 0, 0, 0, 0]);
    let roll = vec![(0xB5, 10), (0xE9, 10), (WAIT, 3), (0xB5, 10), (0xEA, 10), (WAIT, 3)];
    assert_eq!(one(FOX, &roll).oos, [0, 0, 0, 0, 2, 0, 0]);
    let spot = vec![(0xB5, 10), (0xEB, 10)];
    assert_eq!(one(FOX, &spot).oos, [0, 0, 0, 0, 0, 1, 0]);
}

#[test]
fn oos_up_b_known_and_unknown_char() {
    // Fox Firefox (decomp hold 0x161; real games first enter 0x162), via jump cancel and direct.
    let via_jump = vec![(0xB5, 10), (0x18, 3), (0x162, 10)];
    assert_eq!(one(FOX, &via_jump).oos, [0, 0, 1, 0, 0, 0, 0]);
    let direct = vec![(0xB5, 10), (0x162, 10)];
    assert_eq!(one(FOX, &direct).oos, [0, 0, 1, 0, 0, 0, 0]);
    // Marth's up-B id means nothing to Fox: a jump after KneeBend; direct is not counted.
    let marth_id = vec![(0xB5, 10), (0x18, 3), (0x16F, 10)];
    assert_eq!(one(FOX, &marth_id).oos, [1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(one(MARTH, &marth_id).oos, [0, 0, 1, 0, 0, 0, 0]);
    // A character that is not in the table never counts up-B.
    let unknown = vec![(0xB5, 10), (0x161, 10)];
    assert_eq!(one(200, &unknown).oos, [0; 7]);
    let unknown_jump = vec![(0xB5, 10), (0x18, 3), (0x161, 10)];
    assert_eq!(one(200, &unknown_jump).oos, [1, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn oos_after_11_frames_not_counted() {
    let late = vec![(0xB5, 10), (0xB3, 11), (0xD4, 10)];
    assert_eq!(one(FOX, &late).oos, [0; 7]);
    let on_time = vec![(0xB5, 10), (0xB3, 10), (0xD4, 10)];
    assert_eq!(one(FOX, &on_time).oos, [0, 1, 0, 0, 0, 0, 0]);
    let other = vec![(0xB5, 10), (0xB3, 2), (WAIT, 10), (0xD4, 5)];
    assert_eq!(one(FOX, &other).oos, [0; 7]);
}

#[test]
fn counts_add() {
    let a = HabitCounts { tech: [1, 2, 3, 4], oos: [1; 7], ledge: [2; 5], getup: [0, 1, 0, 1] };
    let s = a.clone() + a;
    assert_eq!(s.tech, [2, 4, 6, 8]);
    assert_eq!(s.oos, [2; 7]);
    assert_eq!(s.getup, [0, 2, 0, 2]);
}

fn close(got: Option<Vec<f32>>, want: &[f32]) {
    let got = got.expect("some");
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-6, "{got:?} vs {want:?}");
    }
}

#[test]
fn shrink_with_zero_n_returns_prior() {
    assert_eq!(shrink(&[0, 0], Some(&[30, 10]), 10.0), Some(vec![0.75, 0.25]));
    assert_eq!(shrink(&[0, 0], None, SHRINK_K), None);
    close(shrink(&[3, 1], None, SHRINK_K), &[0.75, 0.25]);
    assert_eq!(SHRINK_K, 10.0);
}

#[test]
fn shrink_rejects_wrong_length_prior() {
    assert_eq!(shrink(&[1, 0], Some(&[1, 2, 3]), 10.0), None);
}

#[test]
fn shrink_pulls_small_samples() {
    close(shrink(&[1, 0], Some(&[50, 50]), 10.0), &[6.0 / 11.0, 5.0 / 11.0]);
}

fn table() -> PopTable {
    let cell = |n: u32| HabitCounts { tech: [n, 0, 0, 0], ledge: [n / 2, n / 2, 0, 0, 0], ..HabitCounts::default() };
    let mut t = PopTable {
        version: "t".into(),
        bands: [1.0, 2.0, 3.0],
        min_n: 200,
        cells: Default::default(),
    };
    t.cells.insert("1-2-1".into(), cell(150));
    t.cells.insert("1-2-2".into(), cell(400));
    t.cells.insert("1-2-all".into(), cell(900));
    t.cells.insert("3-4-1".into(), cell(150));
    t
}

#[test]
fn blank_cell_falls_back() {
    let t = table();
    // Band 1 has only 150 < 200: uses "all".
    assert_eq!(t.prior((1, 2), Some(1), "tech"), Some(vec![900, 0, 0, 0]));
    // Band 2 is big enough.
    assert_eq!(t.prior((1, 2), Some(2), "tech"), Some(vec![400, 0, 0, 0]));
    // No band falls to "all"; missing band cell falls to "all".
    assert_eq!(t.prior((1, 2), None, "tech"), Some(vec![900, 0, 0, 0]));
    assert_eq!(t.prior((1, 2), Some(0), "ledge"), Some(vec![450, 450, 0, 0, 0]));
    // Band too thin and no "all": none. Unknown pair and unknown group: none.
    assert_eq!(t.prior((3, 4), Some(1), "tech"), None);
    assert_eq!(t.prior((9, 9), None, "tech"), None);
    assert_eq!(t.prior((1, 2), None, "nope"), None);
    // A group with no counts at all is below min_n even if another group is rich.
    assert_eq!(t.prior((1, 2), None, "getup"), None);
}

#[test]
fn pop_table_json_roundtrip() {
    let json = br#"{"version":"v1","bands":[1000.0,1500.0,2000.0],"min_n":200,
        "cells":{"1-2-all":{"tech":[1,2,3,4],"oos":[0,0,0,0,0,0,0],"ledge":[0,0,0,0,0],"getup":[0,0,0,0]}}}"#;
    let t = PopTable::from_json(json).expect("parse");
    assert_eq!(t.version, "v1");
    assert_eq!(t.cells["1-2-all"].tech, [1, 2, 3, 4]);
    assert!(PopTable::from_json(b"{").is_err());
}
