#!/usr/bin/env bash
# Non-privileged verification. Never run guest networking scripts on the host.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ -z ${CARGO_HOME:-} && -d .cargo-cache/registry ]]; then export CARGO_HOME=$PWD/.cargo-cache; fi
export NODE_PATH=${NODE_PATH:-"$PWD/target/ui/node_modules"}
for f in tests/*.sh ports/*.sh install.sh build-deb.sh debian/splittun-setup; do bash -n "$f"; done
for f in debian/postinst debian/prerm debian/postrm; do sh -n "$f"; done
node --check web/app.js
bash tests/release-version.sh
gcc -Wall -Werror -fsyntax-only tests/link-fixture.c
cargo fmt --check
export STRICT=1
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo test --locked --no-default-features
cargo build --locked --no-default-features
bash tests/health-replay.sh target/debug/splittun
bash tests/daemon-health.sh target/debug/splittun
python3 tests/tui-health.py target/debug/splittun
bash tests/cli.sh target/debug/splittun
bash tests/demo.sh target/debug/splittun cli
bash tests/https.sh target/debug/splittun
if cargo tree --locked --no-default-features --edges normal --prefix none | grep -E '^(ksni|zbus) '; then
    echo "Desktop dependency in headless build" >&2
    exit 1
fi
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
bin=target/debug/splittun
bash tests/health-replay.sh "$bin"
bash tests/daemon-health.sh "$bin"
python3 tests/tui-health.py "$bin"
v=$(dpkg-parsechangelog -SVersion)
v=${v%-*}
[[ $("$bin" --version) == "splittun ${v//\~/-}" ]]
bash tests/demo.sh "$bin"
bash tests/https.sh "$bin"
bash ports/profiles.sh "$bin"
bash ports/status-limit.sh "$bin"
node ports/profile.cjs
node tests/about.cjs
node tests/web-health.cjs
node tests/web-targets.cjs
