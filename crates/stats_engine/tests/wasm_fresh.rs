//! The committed `stats_engine.wasm` is built from these sources.
//!
//! `scripts/build-stats-engine-wasm.sh` builds it and writes `stats_engine.wasm.stamp` beside
//! it: the SHA-256 of its inputs (below) and of the wasm itself. When this test fails, run that
//! script and commit both files.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files_under(dir: &Path, rel: &str, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir.join(rel)).unwrap() {
        let e = e.unwrap();
        let name = format!("{rel}/{}", e.file_name().to_string_lossy());
        if e.file_type().unwrap().is_dir() {
            files_under(dir, &name, out);
        } else if name.ends_with(".rs") {
            out.push(name);
        }
    }
}

/// The inputs, as the build script lists them: repo-relative paths in byte order, each fed
/// as `path\n`, its bytes with every `\r` removed, then `\n`. Beside the crates' sources: the
/// root `Cargo.toml` (the release profile), `Cargo.lock` (the dependencies compiled in) and the
/// build script itself (its flags and its pinned compiler, `WASM_RUSTC`).
fn sources_hash() -> String {
    let root = root();
    let mut files = vec![
        "Cargo.toml".to_string(),
        "Cargo.lock".to_string(),
        "scripts/build-stats-engine-wasm.sh".to_string(),
        "crates/stats_engine/Cargo.toml".to_string(),
        "crates/replay/Cargo.toml".to_string(),
        "crates/winprob/Cargo.toml".to_string(),
    ];
    files_under(&root, "crates/stats_engine/src", &mut files);
    files_under(&root, "crates/replay/src", &mut files);
    files_under(&root, "crates/winprob/src", &mut files);
    files.sort();
    let mut h = Sha256::new();
    for f in &files {
        let bytes: Vec<u8> = std::fs::read(root.join(f))
            .unwrap()
            .into_iter()
            .filter(|&b| b != b'\r')
            .collect();
        h.update(f.as_bytes());
        h.update(b"\n");
        h.update(&bytes);
        h.update(b"\n");
    }
    hex(&h.finalize())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn committed_wasm_matches_its_sources() {
    let dir = root().join("crates/server/assets/stats_engine");
    let stamp = std::fs::read_to_string(dir.join("stats_engine.wasm.stamp")).expect("stamp");
    let field = |k: &str| {
        stamp
            .lines()
            .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
            .unwrap_or_else(|| panic!("stamp has no {k}"))
    };
    let wasm = std::fs::read(dir.join("stats_engine.wasm")).expect("wasm");
    assert_eq!(
        field("wasm "),
        hex(&Sha256::digest(&wasm)),
        "stats_engine.wasm is not the one the stamp records: run scripts/build-stats-engine-wasm.sh"
    );
    assert_eq!(
        field("sources "),
        sources_hash(),
        "crates/stats_engine, crates/replay, crates/winprob, Cargo.toml, Cargo.lock or the build \
         script changed since stats_engine.wasm was built: run scripts/build-stats-engine-wasm.sh \
         and commit the wasm and its stamp"
    );
    // The compiler is part of the recipe too: the stamp names the one the script pins.
    let script = std::fs::read_to_string(root().join("scripts/build-stats-engine-wasm.sh")).unwrap();
    let pin = script
        .lines()
        .find_map(|l| l.strip_prefix("WASM_RUSTC="))
        .map(|v| v.trim_matches('"').to_string())
        .expect("the build script pins WASM_RUSTC");
    assert!(
        field("rustc ").starts_with(&pin),
        "stats_engine.wasm was built by {:?}, the script pins {pin:?}: run \
         scripts/build-stats-engine-wasm.sh",
        field("rustc ")
    );
}
