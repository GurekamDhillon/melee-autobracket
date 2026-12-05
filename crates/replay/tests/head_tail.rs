//! `parse_head_tail` against `parse` on fabricated replays.

use replay::testkit::{simple_game, SlpBuilder};
use replay::{metadata_start_at, parse, parse_head_tail, PlayerKind, ReplayError, ReplayFacts};

const HEAD: usize = 64 * 1024;
const TAIL: usize = 128 * 1024;

/// A long 1v1 (every frame from -123 to `last` for both ports), so head and tail are far apart.
fn long_game(last: i32, end: Option<(u8, Option<u8>)>, gecko: bool) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .player(1, 20, PlayerKind::Human)
        .player(3, 2, PlayerKind::Human)
        .code(1, "ABCD#123")
        .code(3, "WXYZ#9")
        .online(1, "One", "ABCD#123", "uid-one")
        .online(3, "Three", "WXYZ#9", "uid-three")
        .gecko(gecko)
        .stage(31)
        .start_at("2026-03-07T18:04:05Z");
    for f in -123..=last {
        let late = f > last - 600;
        b = b
            .frame(f, 1, if late { 1 } else { 4 }, (f.rem_euclid(150)) as f32)
            .frame(f, 3, if late { 2 } else { 4 }, 12.5);
    }
    if let Some((m, l)) = end {
        b = b.end(m, l);
    }
    b.build()
}

fn split(file: &[u8]) -> (&[u8], &[u8], u64) {
    let head = &file[..HEAD.min(file.len())];
    let tail = &file[file.len().saturating_sub(TAIL)..];
    (head, tail, file.len() as u64)
}

fn without_gecko(mut f: ReplayFacts) -> ReplayFacts {
    f.has_gecko = false;
    f.gecko_sha256 = None;
    f
}

#[test]
fn matches_parse_on_a_long_game() {
    for (end, gecko) in [
        (Some((2, None)), false),
        (Some((7, Some(3))), true),
        (Some((1, None)), false),
        (None, false),
    ] {
        let file = long_game(9000, end, gecko);
        assert!(file.len() > HEAD + TAIL, "the fixture must leave a gap");
        let (h, t, n) = split(&file);
        let q = parse_head_tail(h, t, n).unwrap();
        assert_eq!(q.facts, without_gecko(parse(&file).unwrap()), "{end:?}");
        assert_eq!(q.start_at.as_deref(), Some("2026-03-07T18:04:05Z"));
        assert_eq!(q.facts.last_frame, 9000);
        assert_eq!(q.facts.finals.len(), 2);
        assert_eq!(
            q.facts.codes,
            vec![(1, "ABCD#123".into()), (3, "WXYZ#9".into())]
        );
    }
}

#[test]
fn every_tail_offset_syncs() {
    let file = long_game(6000, Some((2, None)), false);
    let full = parse(&file).unwrap();
    // Shift the tail's start through every byte of a few events.
    for cut in 0..300 {
        let tail = &file[file.len() - TAIL - cut..];
        let q = parse_head_tail(&file[..HEAD], tail, file.len() as u64).unwrap();
        assert_eq!(q.facts, full, "cut {cut}");
    }
}

#[test]
fn small_files_are_parsed_whole() {
    let file = simple_game(2, "2026-01-02T03:04:05Z");
    let q = parse_head_tail(&file, &[], file.len() as u64).unwrap();
    assert_eq!(q.facts, parse(&file).unwrap());
    assert_eq!(q.start_at, metadata_start_at(&file));
    // Overlapping head and tail are joined.
    let (h, t) = (&file[..file.len() / 2 + 10], &file[file.len() / 2..]);
    assert_eq!(parse_head_tail(h, t, file.len() as u64).unwrap(), q);
    // Touching, no overlap.
    let (h, t) = file.split_at(file.len() / 3);
    assert_eq!(parse_head_tail(h, t, file.len() as u64).unwrap(), q);
}

#[test]
fn doubt_is_an_error_not_a_guess() {
    let file = long_game(9000, Some((2, None)), false);
    let n = file.len() as u64;
    // A tail too short to hold the metadata.
    assert_eq!(
        parse_head_tail(&file[..HEAD], &file[file.len() - 20..], n),
        Err(ReplayError::Truncated)
    );
    // Lengths that do not fit the file.
    assert!(parse_head_tail(&file[..HEAD], &file[..], n - 1).is_err());
    // Not a replay.
    let junk = vec![7u8; 300_000];
    assert_eq!(
        parse_head_tail(&junk[..HEAD], &junk[junk.len() - TAIL..], junk.len() as u64),
        Err(ReplayError::NotSlp)
    );
    // The metadata's lastFrame disagrees with the frames: refuse.
    let mut bad = file.clone();
    let at = bad
        .windows(11)
        .rposition(|w| w == b"U\x09lastFrame")
        .unwrap();
    bad[at + 12..at + 16].copy_from_slice(&8999i32.to_be_bytes());
    let (h, t, n) = split(&bad);
    assert_eq!(parse_head_tail(h, t, n), Err(ReplayError::Truncated));
}

#[test]
fn garbage_never_panics() {
    let file = long_game(5000, Some((2, None)), false);
    let n = file.len();
    for i in (0..n).step_by(n / 97) {
        let mut f = file.clone();
        f[i] ^= 0x5A;
        let (h, t, len) = split(&f);
        let _ = parse_head_tail(h, t, len);
    }
    for cut in [0, 1, 10, 14, 15, 100, n / 2] {
        let f = &file[..cut];
        let _ = parse_head_tail(f, f, cut as u64);
        let _ = parse_head_tail(&f[..cut.min(5)], &f[cut.saturating_sub(3)..], cut as u64);
    }
}

#[test]
fn costumes_are_read() {
    let file = SlpBuilder::new()
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human)
        .costume(2, 3)
        .frame(0, 1, 4, 0.0)
        .frame(0, 2, 4, 0.0)
        .build();
    let f = parse(&file).unwrap();
    let c: Vec<u8> = f.players.iter().map(|p| p.costume).collect();
    assert_eq!(c, vec![0, 3]);
}
