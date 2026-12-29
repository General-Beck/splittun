#!/usr/bin/env bash
# Native amd64: bash build-deb.sh [directory] [desktop|cli]
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$(realpath "$0")")"
if [[ -z ${CARGO_HOME:-} && -d .cargo-cache/registry ]]; then export CARGO_HOME=$PWD/.cargo-cache; fi
arch=$(dpkg --print-architecture)
[[ $arch == amd64 ]] || { echo 'Use ports/build.sh for cross builds.' >&2; exit 1; }
target=x86_64-unknown-linux-gnu
out=$(realpath -m "${1:-dist}")
variant=${2:-desktop}
source ports/variant.sh
d=$PWD/target
mkdir -p "$d"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/src/splittun"
export CARGO_TARGET_DIR=$d/package-$variant
cargo build --release --locked "${features[@]}"
binary=$CARGO_TARGET_DIR/release/splittun
runner=()
source ports/package.sh
