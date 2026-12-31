#!/usr/bin/env bash
# Cross-compile opt-in lab executables without replacing the desktop release.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$PWD/target/wfp14
export CARGO_TARGET_DIR=$out/rust
export RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/src/splittun --remap-path-prefix=$HOME=/build"
target=x86_64-pc-windows-gnu
cd windows
flags=(--locked --features wfp-lab --target "$target")
cargo clippy "${flags[@]}" --all-targets -- -D warnings
cargo build --release "${flags[@]}"
t=$(cargo test --release "${flags[@]}" --bin splittun-win --no-run --message-format=json |
    jq -r 'select(.executable!=null)|.executable')
cp "$t" "$out/tests.exe"
cp "$CARGO_TARGET_DIR/$target/release"/splittun-{win,lab-client}.exe "$out/"
