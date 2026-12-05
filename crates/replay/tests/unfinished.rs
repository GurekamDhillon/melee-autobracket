//! Replays their writer never finished (the `raw` length still 0, no metadata): Slippi's
//! readers take the rest of the file as the stream, and so do `parse_unfinished` and
//! `parse_head_tail`. `parse` stays strict.

use replay::testkit::{unfinished, SlpBuilder};
use replay::{
    is_unfinished, parse, parse_head_tail, parse_unfinished, PlayerKind, ReplayError, ReplayFacts,
};

const HEAD: usize = 64 * 1024;
const TAIL: usize = 128 * 1024;

/// A 1v1 with every frame from -123 to `last` for both ports, and Game End.
fn game(last: i32, gecko: bool) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .player(1, 20, PlayerKind::Human)
        .player(3, 2, PlayerKind::Human)
        .code(1, "ABCD#123")
        .online(1, "One", "ABCD#123", "uid-one")
        .online(3, "Three", "WXYZ#9", "uid-three")
        .gecko(gecko)
        .stage(31)
        .start_at("2026-03-07T18:04:05Z");
    for f in -123..=last {
        b = b.frame(f, 1, 4, 10.0).frame(f, 3, 3, 20.0);
    }
    b.end(2, None).build()
}

/// What `parse` reads in the finished file, less what an unfinished one cannot hold.
fn as_unfinished(mut f: ReplayFacts) -> ReplayFacts {
    f.end = None;
    f.codes.clear();
    f.has_gecko = false;
    f.gecko_sha256 = None;
    f
}

#[test]
fn reads_the_stream_to_the_end_of_the_file() {
    let done = game(3000, true);
    let file = unfinished(&done, 0);
    assert!(is_unfinished(&file) && !is_unfinished(&done));
    let f = parse_unfinished(&file).unwrap();
    assert_eq!(f, as_unfinished(parse(&done).unwrap()));
    assert_eq!(f.last_frame, 3000);
    assert_eq!(f.end, None);
    assert_eq!(replay::winner_port(&f), None);
    assert_eq!(f.online.len(), 2, "Game Start's codes are still there");
    // `parse` still refuses it.
    assert_eq!(parse(&file), Err(ReplayError::Truncated));
}

#[test]
fn a_last_event_cut_short_is_dropped() {
    let done = game(3000, false);
    // Each frame event is 1 + the Post-Frame size; cutting inside the last one leaves port 1's
    // frame 3000 as the newest complete event.
    for cut in [1, 5, 40] {
        let f = parse_unfinished(&unfinished(&done, cut)).unwrap();
        assert_eq!(f.last_frame, 3000, "cut {cut}");
        assert_eq!(f.finals.len(), 1, "cut {cut}: only port 1 has frame 3000");
    }
}

#[test]
fn head_and_tail_agree_with_the_whole_file() {
    let done = game(9000, true);
    for cut in [0, 1, 7, 60] {
        let file = unfinished(&done, cut);
        let n = file.len();
        assert!(n > HEAD + TAIL, "the fixture must leave a gap");
        let q = parse_head_tail(&file[..HEAD], &file[n - TAIL..], n as u64).unwrap();
        let mut whole = parse_unfinished(&file).unwrap();
        whole.has_gecko = false;
        whole.gecko_sha256 = None;
        assert_eq!(q.facts, whole, "cut {cut}");
        assert_eq!(q.start_at, None);
    }
    // Every tail start syncs.
    let file = unfinished(&done, 3);
    let n = file.len();
    for t in TAIL - 300..TAIL {
        let q = parse_head_tail(&file[..HEAD], &file[n - t..], n as u64).unwrap();
        assert_eq!(q.facts.last_frame, 9000, "tail {t}");
    }
}

#[test]
fn small_files_go_through_the_covered_path() {
    let file = unfinished(&game(200, false), 9);
    let q = parse_head_tail(&file, &[], file.len() as u64).unwrap();
    assert_eq!(q.facts, parse_unfinished(&file).unwrap());
}

#[test]
fn refuses_what_is_not_a_game() {
    // Game Start and no frame yet (a recording stopped in its first moments).
    let start_only = unfinished(
        &SlpBuilder::new()
            .player(1, 2, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human)
            .build(),
        0,
    );
    assert_eq!(parse_unfinished(&start_only), Err(ReplayError::Truncated));
    assert!(parse_head_tail(&start_only, &[], start_only.len() as u64).is_err());
    // A finished file is not unfinished.
    assert_eq!(parse_unfinished(&game(10, false)), Err(ReplayError::NotSlp));
    // Junk and stubs never panic.
    for n in 0..20 {
        let _ = parse_unfinished(&unfinished(&game(10, false), 0)[..n]);
    }
    // A stream that turns to noise is an error, not a silent stop.
    let mut noisy = unfinished(&game(3000, false), 0);
    let mut want = vec![0x38];
    want.extend_from_slice(&2999i32.to_be_bytes());
    want.push(0); // port 1
    let at = noisy.windows(6).rposition(|w| w == want).unwrap();
    noisy[at] = 0x00;
    assert_eq!(parse_unfinished(&noisy), Err(ReplayError::BadEventSizes));
}
