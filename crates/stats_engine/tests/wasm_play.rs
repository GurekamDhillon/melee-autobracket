//! The v2 interface (model, frame pass), called natively the way the page calls it.

use stats_engine::wasm_mw::{
    mw_add_frames, mw_add_game, mw_alloc, mw_analyse, mw_frame_targets, mw_free, mw_game_count,
    mw_has_model, mw_put_frames, mw_reset, mw_result_len, mw_set_model, mw_summary, ADDED,
    UNREADABLE,
};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;

/// A 1v1 between ME#1 (port 1) and OP#2: ME loses a stock at 300, OP at 500 and 800 (its last).
/// OP takes damage before each of its losses; ME never does (its loss is a self-destruct).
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
        let hurt = if f >= 0 { (f % 500) as f32 / 10.0 } else { 0.0 };
        b = b.frame(f, 1, me, 0.0).frame(f, 2, op, hurt);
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
    let bytes = stats_engine::testkit::winprob_model_bytes(0);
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

    // The worker's route: analyse the file in one instance, put the bytes in another.
    let main = summary("ME#1");
    let p = with(&a, |p, n| unsafe { mw_analyse(p, n) });
    let bytes = unsafe { std::slice::from_raw_parts(p, mw_result_len()) }.to_vec();
    assert!(!bytes.is_empty());
    mw_reset();
    let s = with(&a, |p, n| unsafe {
        mw_add_game(p, n, std::ptr::null(), 0, a.len() as u32)
    });
    assert_eq!(s, ADDED);
    assert_eq!(targets("ME#1"), "[0]");
    assert_eq!(
        with(&bytes, |p, n| unsafe { mw_put_frames(0, p, n) }),
        ADDED
    );
    assert_eq!(targets("ME#1"), "[]");
    assert_eq!(summary("ME#1"), main);
    // Nothing analysed (an unreadable file): empty bytes, and the game is not offered again.
    let p = with(b"junk", |p, n| unsafe { mw_analyse(p, n) });
    assert!(!p.is_null());
    assert_eq!(mw_result_len(), 0);
    let s = with(&a, |p, n| unsafe {
        mw_add_game(p, n, std::ptr::null(), 0, a.len() as u32)
    });
    assert_eq!(s, ADDED);
    assert_eq!(unsafe { mw_put_frames(1, std::ptr::null(), 0) }, UNREADABLE);
    assert_eq!(
        with(b"bad", |p, n| unsafe { mw_put_frames(9, p, n) }),
        UNREADABLE
    );
    assert_eq!(targets("ME#1"), "[]");

    // A corrupt replay mid-batch: the games after it still analyse, to the same bytes.
    let corrupt: Vec<Vec<u8>> = vec![
        a[..a.len() / 2].to_vec(),
        {
            let mut c = a.clone();
            for b in &mut c[200..400] {
                *b = 0xFF;
            }
            c
        },
        vec![0; 4096],
    ];
    for c in &corrupt {
        let p = with(c, |p, n| unsafe { mw_analyse(p, n) });
        let _ = unsafe { std::slice::from_raw_parts(p, mw_result_len()) };
        let p = with(&a, |p, n| unsafe { mw_analyse(p, n) });
        let again = unsafe { std::slice::from_raw_parts(p, mw_result_len()) }.to_vec();
        assert_eq!(again, bytes);
    }
    // A panic while reading a replay (a trap in the browser) must not leave the state locked.
    let r = std::panic::catch_unwind(|| {
        stats_engine::wasm_mw::analyse_with(&a, |_, _| panic!("a bad replay"))
    });
    assert!(r.is_err());
    assert!(!stats_engine::wasm_mw::state_poisoned());
    let p = with(&a, |p, n| unsafe { mw_analyse(p, n) });
    assert_eq!(
        unsafe { std::slice::from_raw_parts(p, mw_result_len()) }.to_vec(),
        bytes
    );

    // mw_reset keeps the model; an empty model clears it.
    mw_reset();
    assert_eq!(mw_has_model(), 1);
    assert_eq!(unsafe { mw_set_model(std::ptr::null(), 0) }, 0);
    assert_eq!(mw_has_model(), 0);
}
