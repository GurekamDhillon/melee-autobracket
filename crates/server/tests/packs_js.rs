//! Runs `tests/packs_js.mjs` (the pack overlay's message check in `site.js`, under Node): a
//! message from another origin, another window or of another shape is ignored. Without Node it
//! fails on CI (`CI` set) and is skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn pack_overlay_ignores_foreign_messages() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/packs_js.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "packs js test needs node on CI: {e}");
            eprintln!("packs js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("packs js ok"), "{text}");
}
