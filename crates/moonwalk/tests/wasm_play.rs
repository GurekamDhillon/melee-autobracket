//! The v2 interface (model, frame pass), called natively the way the page calls it.

use moonwalk::wasm::{
    mw_add_frames, mw_add_game, mw_alloc, mw_frame_targets, mw_free, mw_game_count, mw_has_model,
    mw_reset, mw_result_len, mw_set_model, mw_summary, ADDED, UNREADABLE,
};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;

/// A 1v1 between ME#1 (port 1) and OP#2: ME loses a stock at 300, OP at 500 and 800 (its last).
fn game(at: &str) -> Vec<u8> {
    let mut b = SlpBuilder::new()
        .player(1, 2, PlayerKind::Human)
        .player(2, 9, PlayerKind::Human)
        .stocks(2)
        .online(1, "Me", "ME#1", "u1")
        .online(2, "Them", "OP#2", "u2")
        .start_at(at);
    for f in -123..=800 {
        let me = if f >= 300 { 1 } else { 2 };
        let op = if f >= 800 {
            0
        } else if f >= 500 {
            1
        } else {
            2
        };
        b = b.frame(f, 1, me, 0.0).frame(f, 2, op, 0.0);
    }
    b.end(2, None).build()
}

fn put(data: &[u8]) -> (*mut u8, usize) {
    let p = mw_alloc(data.len());
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len()) };
    (p, data.len())
}

fn with<T>(data: &[u8], f: impl FnOnce(*const u8, usize) -> T) -> T {
    let (p, n) = put(data);
    let out = f(p, n);
    unsafe { mw_free(p, n) };
    out
}

fn result(p: *const u8) -> String {
    String::from_utf8(unsafe { std::slice::from_raw_parts(p, mw_result_len()) }.to_vec()).unwrap()
}

fn summary(code: &str) -> String {
    let p = with(code.as_bytes(), |cp, cl| unsafe { mw_summary(cp, cl, 0) });
    result(p)
}

fn targets(code: &str) -> String {
    let p = with(code.as_bytes(), |cp, cl| unsafe {
        mw_frame_targets(cp, cl)
    });
    result(p)
}

/// One test: the interface keeps one global state.
#[test]
fn frame_pass_flow() {
    mw_reset();
    // No model yet: the page shows no win%.
    assert_eq!(mw_has_model(), 0);
    assert_eq!(
        with(b"not a model", |p, n| unsafe { mw_set_model(p, n) }),
        0
    );
    assert_eq!(mw_has_model(), 0);

    let a = game("2026-03-01T10:00:00Z");
    let other = replay::testkit::simple_game(1, "2026-03-02T10:00:00Z");
    for f in [&a, &other] {
        let s = with(f, |p, n| unsafe {
            mw_add_game(p, n, std::ptr::null(), 0, f.len() as u32)
        });
        assert_eq!(s, ADDED);
    }
    assert_eq!(mw_game_count(), 2);
    // ME#1 plays in game 0 only (game 1 has no codes).
    assert_eq!(targets("ME#1"), "[0]");
    assert_eq!(targets(""), "[0]");

    // Before the frame pass: no frame stats.
    assert!(
        summary("ME#1").contains("\"play\":{\"games\":0,"),
        "{}",
        summary("ME#1")
    );

    let s = with(&a, |p, n| unsafe { mw_add_frames(0, p, n) });
    assert_eq!(s, ADDED);
    // Done games are not targets again; a bad index or file is unreadable.
    assert_eq!(targets("ME#1"), "[]");
    assert_eq!(
        with(&a, |p, n| unsafe { mw_add_frames(9, p, n) }),
        UNREADABLE
    );

    let j = summary("ME#1");
    assert!(j.contains("\"model\":false"), "{j}");
    assert!(
        j.contains("\"play\":{\"games\":1,\"stocksLost\":1,\"stocksTaken\":2,"),
        "{j}"
    );
    assert!(j.contains("\"fastestTaken\":{\"frames\":300,"), "{j}");
    assert!(j.contains("\"win\":null"), "{j}");

    // With the model, the frame pass adds a win% line.
    mw_reset();
    let bytes = winprob::synthetic_model_bytes();
    assert_eq!(with(&bytes, |p, n| unsafe { mw_set_model(p, n) }), 1);
    assert_eq!(mw_has_model(), 1);
    let s = with(&a, |p, n| unsafe {
        mw_add_game(p, n, std::ptr::null(), 0, a.len() as u32)
    });
    assert_eq!(s, ADDED);
    assert_eq!(with(&a, |p, n| unsafe { mw_add_frames(0, p, n) }), ADDED);
    let j = summary("ME#1");
    assert!(j.contains("\"model\":true"), "{j}");
    assert!(j.contains("\"win\":{\"games\":1,"), "{j}");
    assert!(j.contains("\"comeback\":{\"p\":"), "{j}");
    assert!(j.contains("\"throw\":null"), "{j}");

    // mw_reset keeps the model; an empty model clears it.
    mw_reset();
    assert_eq!(mw_has_model(), 1);
    assert_eq!(unsafe { mw_set_model(std::ptr::null(), 0) }, 0);
    assert_eq!(mw_has_model(), 0);
}
