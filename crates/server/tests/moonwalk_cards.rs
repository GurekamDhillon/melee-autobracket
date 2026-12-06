//! Runs `tests/moonwalk_cards.mjs` (Moonwalk's card numbers, `MoonwalkCards.model`, under Node).
//! Without Node it fails on CI (`CI` set) and is skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn moonwalk_card_numbers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/moonwalk_cards.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "moonwalk cards js test needs node on CI: {e}");
            eprintln!("moonwalk cards js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("moonwalk cards js ok"), "{text}");
}
