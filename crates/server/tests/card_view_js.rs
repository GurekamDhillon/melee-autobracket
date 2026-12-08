//! Runs `tests/card_view_js.mjs` (the card page's 3D viewer under Node: the pose maths in
//! `assets/pack/b/card-pose.js`, and the card material, mesh and loaders it shares with the pack
//! opener). Without Node it fails on CI (`CI` set) and is skipped, with a note, elsewhere.

use std::path::Path;
use std::process::Command;

#[test]
fn card_viewer_pose_and_shared_renderer() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node").arg(dir.join("tests/card_view_js.mjs")).arg(dir).output() {
        Ok(out) => out,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "card view js test needs node on CI: {e}");
            eprintln!("card view js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("card view js ok"), "{text}");
}
