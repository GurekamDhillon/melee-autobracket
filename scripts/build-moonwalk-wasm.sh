#!/usr/bin/env bash
# Builds the Moonwalk parser (crates/moonwalk) for the browser and stores it where the server
# embeds it: crates/server/assets/moonwalk/moonwalk.wasm, plus moonwalk.wasm.stamp (the SHA-256
# of its sources in crates/moonwalk, crates/replay, crates/winprob and crates/stats_engine (the
# win% model's home, which winprob re-exports), and of the wasm;
# crates/moonwalk/tests/wasm_fresh.rs checks both).
#
#   scripts/build-moonwalk-wasm.sh           build, then write the wasm and the stamp
#   scripts/build-moonwalk-wasm.sh --check   no build: is the committed wasm fresh?
#
# Needs the wasm32-unknown-unknown target (rustup target add wasm32-unknown-unknown).
# Honours CARGO_TARGET_DIR and JOBS (cargo -j).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=crates/server/assets/moonwalk

# Repo-relative paths in byte order; each as `path\n`, its bytes without `\r`, then `\n`.
sources_hash() {
  {
    printf '%s\n' crates/moonwalk/Cargo.toml crates/replay/Cargo.toml crates/stats_engine/Cargo.toml \
      crates/winprob/Cargo.toml
    find crates/moonwalk/src crates/replay/src crates/stats_engine/src crates/winprob/src -type f -name '*.rs'
  } | LC_ALL=C sort | while IFS= read -r f; do
    printf '%s\n' "$f"
    tr -d '\r' <"$f"
    printf '\n'
  done | sha256sum | cut -d' ' -f1
}

if [[ "${1:-}" == "--check" ]]; then
  want=$(sed -n 's/^sources //p' "$out/moonwalk.wasm.stamp")
  wasm=$(sed -n 's/^wasm //p' "$out/moonwalk.wasm.stamp")
  have=$(sources_hash)
  got=$(sha256sum "$out/moonwalk.wasm" | cut -d' ' -f1)
  [[ "$want" == "$have" ]] || { echo "stale: sources changed since the wasm was built" >&2; exit 1; }
  [[ "$wasm" == "$got" ]] || { echo "moonwalk.wasm does not match its stamp" >&2; exit 1; }
  echo "moonwalk.wasm is fresh"
  exit 0
fi

target=${CARGO_TARGET_DIR:-$root/target}
# Remap local paths so the wasm does not carry this machine's directories. The encoded form
# (flags split on 0x1f) keeps a path with spaces in one flag.
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$root=/src"$'\x1f'"--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  cargo build -p moonwalk --target wasm32-unknown-unknown --release ${JOBS:+-j "$JOBS"}
mkdir -p "$out"
cp "$target/wasm32-unknown-unknown/release/moonwalk.wasm" "$out/moonwalk.wasm"
{
  echo "# Written by scripts/build-moonwalk-wasm.sh; checked by crates/moonwalk/tests/wasm_fresh.rs."
  echo "sources $(sources_hash)"
  echo "wasm $(sha256sum "$out/moonwalk.wasm" | cut -d' ' -f1)"
  echo "rustc $(rustc --version)"
} >"$out/moonwalk.wasm.stamp"
echo "$out/moonwalk.wasm: $(wc -c <"$out/moonwalk.wasm") bytes"
