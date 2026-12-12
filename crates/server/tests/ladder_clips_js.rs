//! Runs `tests/ladder_clips_js.mjs` (the set page's "Clip this" panel, `SetClips`' pure
//! parts, under Node). Without Node it fails on CI (`CI` set) and is skipped, with a note,
//! elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn set_clips_panel_math() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/ladder_clips_js.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "ladder clips js test needs node on CI: {e}");
            eprintln!("ladder clips js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("ladder clips js ok"), "{text}");
}
