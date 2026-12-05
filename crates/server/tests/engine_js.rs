//! Runs `tests/engine_js.mjs` (the stats engine's page glue on the committed wasm, under Node):
//! worker death, a throwing job and the job timeout must each reject that job, and the pool
//! must go on. Skipped, with a note, where Node is not installed.

use std::path::Path;
use std::process::Command;

#[test]
fn engine_js_pool_survives_dead_workers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = match Command::new("node")
        .arg(dir.join("tests/engine_js.mjs"))
        .arg(dir)
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            eprintln!("engine.js test skipped: node is not available ({e})");
            return;
        }
    };
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(text.contains("engine.js ok"), "{text}");
}
