#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export MACOSX_DEPLOYMENT_TARGET=13.0
app="$PWD/out/SplitTun.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp Info.plist "$app/Contents/"
cp ../LICENSE ../NOTICE.md "$app/Contents/Resources/"
plutil -lint "$app/Contents/Info.plist"
cargo test --locked
cargo build --release --locked
for dep in libc-0.2.192 socket2-0.6.7; do
  cp "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$dep"/LICENSE-MIT "$app/Contents/Resources/$dep-MIT.txt"
done
cp "$(rustc --print sysroot)/share/doc/rust/licenses/MIT.txt" "$app/Contents/Resources/Rust-MIT.txt"
swiftc -O -parse-as-library -target arm64-apple-macos13.0 -import-objc-header bridge.h SplitTun.swift target/release/libsplittun_mac.a -o "$app/Contents/MacOS/SplitTun"
codesign -f -s - --timestamp=none "$app"
codesign --verify --strict "$app"
"$app/Contents/MacOS/SplitTun" --self-check
pkgbuild --component "$app" --install-location /Applications --identifier org.generalbeck.splittun --version 0.14.0.2 out/SplitTun-AppleSilicon.pkg
pkgutil --payload-files out/SplitTun-AppleSilicon.pkg
shasum -a 256 out/SplitTun-AppleSilicon.pkg
