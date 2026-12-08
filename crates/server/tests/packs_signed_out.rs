//! Runs `tests/packs_signed_out.mjs` (the packs page's list states in `pages/packs.js`, under
//! Node): signed out, one sign-in link; signed in with no packs, one link to the player's cards.
//! Without Node it fails on CI (`CI` set) and is skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn packs_list_states_are_links() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/packs_signed_out.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "packs signed-out test needs node on CI: {e}");
            eprintln!("packs signed-out test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("packs signed-out ok"), "{text}");
}
