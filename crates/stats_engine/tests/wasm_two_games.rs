//! A replay file holding two games (a recorder that never closed the first): Moonwalk reads
//! the first game, where the strict reader refuses the file.

use stats_engine::wasm_mw::{add_game, mw_game_count, mw_reset, ADDED, NEED_WHOLE};
use replay::testkit::{simple_game, two_games};

#[test]
fn a_two_game_file_adds_its_first_game() {
    mw_reset();
    let file = two_games(&simple_game(1, "2026-02-01T12:00:00Z"), &simple_game(2, "2026-02-01T12:00:00Z"));
    assert!(replay::parse(&file).is_err(), "the strict reader refuses it");
    // Passed whole, it is read up to its first Game End.
    assert_eq!(add_game(&file, &[], file.len() as u64), ADDED);
    assert_eq!(mw_game_count(), 1);
    // The frame pass reads the first game too.
    assert!(stats_engine::year::play::analyse_file(&file, None).is_some());
    // A head alone that is not the whole file still asks for the whole file.
    let short = &file[..file.len() / 2];
    assert_eq!(add_game(short, &[], file.len() as u64), NEED_WHOLE);
}
