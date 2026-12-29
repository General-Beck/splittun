#!/usr/bin/env bash
# The tested executable comes from the DEB. QEMU user mode shares the host kernel.
set -euo pipefail
cd "$(dirname "$0")/.."
b=${PORTS_BUILD:-"$PWD/target/ports"}
pkg=$(realpath "${1:?path to DEB}")
arch=$(dpkg-deb -f "$pkg" Architecture)
case $arch in arm64) cpu=aarch64 ;; riscv64) cpu=riscv64 ;; *) exit 2 ;; esac
t=$(mktemp -d)
trap 'rm -rf -- "$t"' EXIT
dpkg-deb -x "$pkg" "$t/pkg"
printf '#!/bin/bash\nexec %q -L %q %q "$@"\n' "qemu-$cpu" "$b/$arch/root/usr" "$t/pkg/usr/bin/splittun" >"$t/run"
chmod +x "$t/run"
export HOME=$t XDG_DATA_HOME=$t/data XDG_CONFIG_HOME=$t/config
if [[ $(dpkg-deb -f "$pkg" Package) == splittun-cli ]]; then
    bash tests/cli.sh "$t/run"
    bash tests/demo.sh "$t/run" cli
else
    bash tests/demo.sh "$t/run"
fi
bash tests/https.sh "$t/run"
bash ports/profiles.sh "$t/run"
bash ports/status-limit.sh "$t/run"
