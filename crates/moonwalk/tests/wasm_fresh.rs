//! The committed `moonwalk.wasm` is built from these sources.
//!
//! `scripts/build-moonwalk-wasm.sh` builds it and writes `moonwalk.wasm.stamp` beside it: the
//! SHA-256 of its inputs (below) and of the wasm itself. When this test fails, run that script
//! and commit both files.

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
/// as `path\n`, its bytes with every `\r` removed, then `\n`.
fn sources_hash() -> String {
    let root = root();
    let mut files = vec![
        "crates/moonwalk/Cargo.toml".to_string(),
        "crates/replay/Cargo.toml".to_string(),
        "crates/stats_engine/Cargo.toml".to_string(),
        "crates/winprob/Cargo.toml".to_string(),
    ];
    files_under(&root, "crates/moonwalk/src", &mut files);
    files_under(&root, "crates/replay/src", &mut files);
    files_under(&root, "crates/stats_engine/src", &mut files);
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
    let dir = root().join("crates/server/assets/moonwalk");
    let stamp = std::fs::read_to_string(dir.join("moonwalk.wasm.stamp")).expect("stamp");
    let field = |k: &str| {
        stamp
            .lines()
            .find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()))
            .unwrap_or_else(|| panic!("stamp has no {k}"))
    };
    let wasm = std::fs::read(dir.join("moonwalk.wasm")).expect("wasm");
    assert_eq!(
        field("wasm "),
        hex(&Sha256::digest(&wasm)),
        "moonwalk.wasm is not the one the stamp records: run scripts/build-moonwalk-wasm.sh"
    );
    assert_eq!(
        field("sources "),
        sources_hash(),
        "crates/moonwalk, crates/replay, crates/stats_engine or crates/winprob changed since \
         moonwalk.wasm was built: run scripts/build-moonwalk-wasm.sh and commit the wasm and its stamp"
    );
}
