//! The exported interface, called natively the way the page calls it.

use stats_engine::wasm_mw::{
    mw_add_game, mw_alloc, mw_free, mw_reset, mw_result_len, mw_set_offsets, mw_summary, ADDED,
    NEED_WHOLE, UNREADABLE,
};
use replay::testkit::{unfinished, SlpBuilder};
use replay::PlayerKind;

const HEAD: usize = 64 * 1024;
const TAIL: usize = 128 * 1024;

fn game(at: &str, frames: i32, me_wins: bool) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human)
        .online(1, "Me", "ME#1", "u1")
        .online(2, "Them", "OP#2", "u2")
        .start_at(at);
    for f in -123..=frames {
        b = b.frame(f, 1, 4, 0.0).frame(f, 2, 4, 0.0);
    }
    let (w, l) = if me_wins { (1, 2) } else { (2, 1) };
    b.frame(frames + 1, w, 1, 50.0)
        .frame(frames + 1, l, 0, 0.0)
        .end(2, None)
        .build()
}

/// Copies `data` into a fresh buffer the way the page does.
fn put(data: &[u8]) -> (*mut u8, usize) {
    let p = mw_alloc(data.len());
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
    (p, data.len())
}

fn add(head: &[u8], tail: &[u8], file_len: usize) -> i32 {
    let (hp, hl) = put(head);
    let (tp, tl) = put(tail);
    let s = unsafe { mw_add_game(hp, hl, tp, tl, file_len as u32) };
    unsafe {
        mw_free(hp, hl);
        mw_free(tp, tl);
    }
    s
}

fn summary(code: &str, year: i32) -> String {
    let (cp, cl) = put(code.as_bytes());
    let p = unsafe { mw_summary(cp, cl, year) };
    unsafe { mw_free(cp, cl) };
    let n = mw_result_len();
    String::from_utf8(unsafe { std::slice::from_raw_parts(p, n) }.to_vec()).unwrap()
}

/// One test: the interface keeps one global state.
#[test]
fn page_flow() {
    mw_reset();
    // A long game read by head and tail.
    let long = game("2026-02-01T12:00:00Z", 6000, true);
    assert!(long.len() > HEAD + TAIL);
    assert_eq!(
        add(&long[..HEAD], &long[long.len() - TAIL..], long.len()),
        ADDED
    );
    // A short one passed whole.
    let short = game("2026-02-02T12:00:00Z", 100, false);
    assert_eq!(add(&short, &[], short.len()), ADDED);
    // Last year's.
    let old = game("2025-06-02T12:00:00Z", 100, true);
    assert_eq!(add(&old, &[], old.len()), ADDED);
    // A head and tail it doubts: the page must send the whole file.
    let mut doubtful = game("2026-02-03T12:00:00Z", 6000, true);
    let at = doubtful
        .windows(11)
        .rposition(|w| w == b"U\x09lastFrame")
        .unwrap();
    doubtful[at + 12..at + 16].copy_from_slice(&1i32.to_be_bytes());
    let n = doubtful.len();
    assert_eq!(add(&doubtful[..HEAD], &doubtful[n - TAIL..], n), NEED_WHOLE);
    // Whole, it parses (the metadata's lastFrame is not trusted by the full reader).
    assert_eq!(add(&doubtful, &[], n), ADDED);
    // Junk.
    assert_eq!(add(b"not a replay", &[], 12), UNREADABLE);

    let j = summary("", 2026);
    assert!(
        j.starts_with("{\"unreadable\":1,\"overview\":{\"codes\":[{\"code\":\"ME#1\",\"games\":4}"),
        "{j}"
    );
    assert!(j.contains("\"years\":[2026,2025]"), "{j}");
    assert!(
        j.contains(
            "\"summary\":{\"code\":\"ME#1\",\"year\":2026,\"games\":3,\"wins\":2,\"losses\":1,"
        ),
        "{j}"
    );
    let j = summary("OP#2", 0);
    assert!(
        j.contains(
            "\"summary\":{\"code\":\"OP#2\",\"year\":null,\"games\":4,\"wins\":1,\"losses\":3,"
        ),
        "{j}"
    );
    assert!(j.contains("\"name\":\"Me\""), "{j}");

    // The player's clock: seven hours west of UTC on every day from 2020 on. New Year's Eve
    // evening, local, is the old year's; the start times come back local.
    mw_reset();
    let first_day = 18_262; // 2020-01-01
    let minutes: Vec<u8> = (0..4000).flat_map(|_| (-420i16).to_le_bytes()).collect();
    let (op, ol) = put(&minutes);
    unsafe {
        mw_set_offsets(op, ol, first_day);
        mw_free(op, ol);
    }
    let eve = game("2027-01-01T03:00:00Z", 100, true);
    assert_eq!(add(&eve, &[], eve.len()), ADDED);
    let j = summary("", 0);
    assert!(j.contains("\"years\":[2026]"), "{j}");
    assert!(j.contains("\"startAt\":\"2026-12-31T20:00:00\""), "{j}");
    assert!(
        j.contains("{\"month\":\"2026-12\",\"games\":1,\"wins\":1,\"losses\":0}"),
        "{j}"
    );

    // An unfinished replay (the writer never set the raw length, no metadata), by head and
    // tail and whole: a game with no result and no start time.
    mw_reset();
    let long = unfinished(&game("2026-02-01T12:00:00Z", 6000, true), 5);
    assert!(long.len() > HEAD + TAIL);
    let n = long.len();
    assert_eq!(add(&long[..HEAD], &long[n - TAIL..], n), ADDED);
    let short = unfinished(&game("2026-02-01T12:00:00Z", 100, true), 0);
    assert_eq!(add(&short, &[], short.len()), ADDED);
    let j = summary("ME#1", 0);
    assert!(j.contains("\"unreadable\":0"), "{j}");
    assert!(
        j.contains("\"games\":2,\"wins\":0,\"losses\":0,\"noResult\":2"),
        "{j}"
    );
    assert!(j.contains("\"years\":[]"), "{j}");

    mw_reset();
    let j = summary("", 0);
    assert!(j.contains("\"codes\":[]"), "{j}");
    assert!(
        j.contains("\"summary\":{\"code\":\"\",\"year\":null,\"games\":0,"),
        "{j}"
    );
}
