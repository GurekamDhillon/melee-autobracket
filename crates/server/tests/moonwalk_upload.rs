//! Runs `tests/moonwalk_upload.mjs` (Moonwalk's upload queue and its box, `MoonwalkUpload`,
//! under Node). Without Node it fails on CI (`CI` set) and is skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn moonwalk_upload_queue() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/moonwalk_upload.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "moonwalk upload js test needs node on CI: {e}");
            eprintln!("moonwalk upload js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("moonwalk upload js ok"), "{text}");
}
