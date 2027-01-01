#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
root=$PWD
export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}
mkdir -p target/legal/licenses
for c in "$CARGO_HOME"/registry/src/*/*; do
    folder="target/legal/licenses/$(basename "$c")"
    mkdir -p "$folder"
    find "$c" -maxdepth 1 -iname 'license*' -type f -exec cp -t "$folder" {} +
done
cp "$(rustc --print sysroot)"/share/doc/rust/COPYRIGHT-library.html target/legal/licenses/
cp -r "$(rustc --print sysroot)"/share/doc/rust/licenses target/legal/licenses/Rust
cp "${MINGW_COPYRIGHT:-/usr/share/doc/mingw-w64-common/copyright}" target/legal/licenses/MinGW.txt
(cd target/legal && zip -Xqr ../ThirdParty.zip licenses)
makensis -V2 "$root/windows/setup.nsi"
file target/SplitTun-Setup-Windows11-x64.exe
