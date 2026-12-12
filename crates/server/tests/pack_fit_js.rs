//! Runs `tests/pack_fit_js.mjs` (the pack wrapper's measured text fitting in
//! `pack/shared/art.js`, under Node): every pack name fits the wrapper, shrinking to a minimum
//! before a balanced two-line wrap, never clipped. Without Node it fails on CI (`CI` set) and is
//! skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn pack_names_fit_the_wrapper() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/pack_fit_js.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "pack fit js test needs node on CI: {e}");
            eprintln!("pack fit js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("pack fit js ok"), "{text}");
}
