//! Moonwalk's moments and collection keys (`mw_analyse_moments`, `mw_put_moments`,
//! `mw_moments`, `mw_corpus_key`) on synthetic games. Its own process: the page state is global.

use replay::testkit::{punish_builder, ScriptedPunish};
use serde_json::Value;
use stats_engine::wasm_mw::{
    add_game, analyse_moments, corpus_key_json, moments_json, mw_reset as reset, put_frames, put_moments, ADDED,
};

fn edge(attacker: u8, start: i32, damage: f32) -> ScriptedPunish {
    ScriptedPunish { attacker, start, hits: 4, damage, kill: true, offstage: true }
}

/// A game of MOON#1 (port 1) against port 2; `seed` makes it its own game.
fn game(script: &[ScriptedPunish], seed: u32, last: i32) -> Vec<u8> {
    punish_builder(script, last).code(1, "MOON#1").code(2, "OPPO#2").seed(seed).build()
}

fn split(b: &[u8]) -> (&[u8], &[u8]) {
    let n = u32::from_le_bytes(b[..4].try_into().unwrap()) as usize;
    (&b[4..4 + n], &b[4 + n..])
}

#[test]
fn mw_moments_lists_best_per_kind() {
    reset();
    // Game 0: MOON#1 finishes port 2 off the stage at 40%; game 1 at 100%; game 2: port 2 does.
    let files = [
        game(&[edge(1, 500, 10.0)], 1, 4000),
        game(&[edge(1, 500, 25.0)], 2, 4000),
        game(&[edge(2, 500, 10.0)], 3, 4000),
    ];
    for (i, f) in files.iter().enumerate() {
        assert_eq!(add_game(f, &[], f.len() as u64), ADDED);
        let out = analyse_moments(f);
        let (frames, moments) = split(&out);
        assert_eq!(put_frames(i as u32, frames), ADDED);
        assert_eq!(put_moments(i as u32, moments), ADDED);
    }
    let v: Value = serde_json::from_str(&moments_json("MOON#1")).unwrap();
    let list = v.as_array().unwrap();
    let edgeguard: Vec<&Value> = list.iter().filter(|m| m["kind"] == "edgeguard").collect();
    assert_eq!(edgeguard.len(), 1, "{v}");
    let e = edgeguard[0];
    // The best is the earlier kill (game 0), at the top of the player's own two.
    assert_eq!((e["game"].as_u64(), e["by"].as_u64(), e["label"].as_str()), (Some(0), Some(1), Some("Edgeguard")));
    assert_eq!(e["pct"].as_f64(), Some(1.0));
    assert_eq!(e["count"].as_u64(), Some(2));
    assert_eq!(e["opp_code"].as_str(), Some("OPPO#2"));
    assert!(e["stage"].as_u64().is_some());
    assert!(e["character"].as_u64().is_some());
    assert!(e["opp_character"].as_u64().is_some());
    // Each kind at most once; port 2's moments are not the player's.
    let mut kinds: Vec<&str> = list.iter().map(|m| m["kind"].as_str().unwrap()).collect();
    let n = kinds.len();
    kinds.dedup();
    assert_eq!(kinds.len(), n);
    assert!(list.iter().all(|m| m["by"] == 1 && m["game"] != 2), "{v}");
    // Bad JSON and a game that does not exist are refused.
    assert_ne!(put_moments(0, b"{"), ADDED);
    assert_ne!(put_moments(99, b"[]"), ADDED);
    // An unreadable file has no moments.
    assert_eq!(split(&analyse_moments(b"nope")).1, b"[]");

    // The collection key: the shared one, and the filter's answer (4000 frames: eligible).
    let k: Value = serde_json::from_str(&corpus_key_json(0)).unwrap();
    let facts = replay::parse(&files[0]).unwrap();
    let want = stats_engine::corpus::identity_key(&facts, replay::metadata_start_at(&files[0]).as_deref());
    assert_eq!(k["key"], want.as_str());
    assert_eq!(k["eligible"], true);
    assert_eq!(corpus_key_json(99), "null");
    let short = game(&[], 9, 1000);
    assert_eq!(add_game(&short, &[], short.len() as u64), ADDED);
    let k: Value = serde_json::from_str(&corpus_key_json(3)).unwrap();
    assert_eq!((k["eligible"].as_bool(), k["reason"].as_str()), (Some(false), Some("short")));
    reset();
    assert_eq!(corpus_key_json(0), "null");
}
