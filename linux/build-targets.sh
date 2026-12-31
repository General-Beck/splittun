#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/linux
root=$(mktemp -d target/targets.XXXXXXXX)
chmod 0755 "$root"
install -Dm644 linux/control "$root/DEBIAN/control"
install -Dm755 linux/splittun-targets "$root/usr/bin/splittun-targets"
install -Dm644 LICENSE "$root/usr/share/doc/splittun-targets/copyright"
install -Dm644 NOTICE.md "$root/usr/share/doc/splittun-targets/NOTICE.md"
install -Dm644 DESKTOP-PREVIEW.ru.md "$root/usr/share/doc/splittun-targets/README.ru.md"
dpkg-deb --build --root-owner-group "$root" target/linux/splittun-targets_0.13.0~preview1-1_all.deb
