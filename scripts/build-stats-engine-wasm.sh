#!/usr/bin/env bash
# Builds the stats engine (crates/stats_engine) for the browser and stores it where the server
# embeds it: crates/server/assets/stats_engine/stats_engine.wasm, plus stats_engine.wasm.stamp
# (the SHA-256 of its inputs: the sources in crates/stats_engine, crates/replay and the
# crates/winprob shim, the root Cargo.toml and Cargo.lock, and this script with its pinned
# compiler; and of the wasm; crates/stats_engine/tests/wasm_fresh.rs checks both). The one wasm:
# the recap's `sm_*` exports and Moonwalk's `mw_*` (/assets/moonwalk.wasm serves the same bytes).
#
#   scripts/build-stats-engine-wasm.sh           build, then write the wasm and the stamp
#   scripts/build-stats-engine-wasm.sh --check   no build: is the committed wasm fresh?
#
# Needs the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown).
# Honours CARGO_TARGET_DIR and JOBS (cargo -j).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=crates/server/assets/stats_engine
# The compiler the committed wasm is built with; a build refuses any other (the stamp names it,
# and wasm_fresh checks the stamp against this line).
WASM_RUSTC="rustc 1.99.0"

# Repo-relative paths in byte order; each as `path\n`, its bytes without `\r`, then `\n`.
sources_hash() {
  {
    printf '%s\n' Cargo.toml Cargo.lock scripts/build-stats-engine-wasm.sh \
      crates/stats_engine/Cargo.toml crates/replay/Cargo.toml crates/winprob/Cargo.toml
    find crates/stats_engine/src crates/replay/src crates/winprob/src -type f -name '*.rs'
  } | LC_ALL=C sort | while IFS= read -r f; do
    printf '%s\n' "$f"
    tr -d '\r' <"$f"
    printf '\n'
  done | sha256sum | cut -d' ' -f1
}

if [[ "${1:-}" == "--check" ]]; then
  want=$(sed -n 's/^sources //p' "$out/stats_engine.wasm.stamp")
  wasm=$(sed -n 's/^wasm //p' "$out/stats_engine.wasm.stamp")
  have=$(sources_hash)
  got=$(sha256sum "$out/stats_engine.wasm" | cut -d' ' -f1)
  [[ "$want" == "$have" ]] || { echo "stale: sources changed since the wasm was built" >&2; exit 1; }
  [[ "$wasm" == "$got" ]] || { echo "stats_engine.wasm does not match its stamp" >&2; exit 1; }
  echo "stats_engine.wasm is fresh"
  exit 0
fi

have_rustc=$(rustc --version)
[[ "$have_rustc" == "$WASM_RUSTC "* ]] || {
  echo "this script builds with $WASM_RUSTC, not $have_rustc (change WASM_RUSTC to move on)" >&2
  exit 1
}
target=${CARGO_TARGET_DIR:-$root/target}
# Remap local paths so the wasm does not carry this machine's directories. The encoded form
# (flags split on 0x1f) keeps a path with spaces in one flag.
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=/src"$'\x1f'"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  cargo build -p stats_engine --lib --features wasm-api --target wasm32-unknown-unknown --release ${JOBS:+-j "$JOBS"}
mkdir -p "$out"
cp "$target/wasm32-unknown-unknown/release/stats_engine.wasm" "$out/stats_engine.wasm"
{
  echo "# Written by scripts/build-stats-engine-wasm.sh; checked by crates/stats_engine/tests/wasm_fresh.rs."
  echo "sources $(sources_hash)"
  echo "wasm $(sha256sum "$out/stats_engine.wasm" | cut -d' ' -f1)"
  echo "rustc $(rustc --version)"
} >"$out/stats_engine.wasm.stamp"
echo "$out/stats_engine.wasm: $(wc -c <"$out/stats_engine.wasm") bytes"
