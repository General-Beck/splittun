#!/usr/bin/env bash
# Build both ports without system-wide installations. Run as an ordinary user.
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(realpath -m "${1:-dist}")
mkdir -p "$out"
export PORTS_BUILD=${PORTS_BUILD:-"$PWD/target/ports"}
export STRICT=${STRICT:-0}
ver=$(dpkg-parsechangelog -SVersion)
for a in arm64 riscv64; do
    bash ports/prepare.sh "$a"
    if [[ ${VM:-0} == 1 ]]; then bash ports/prepare.sh "$a" vm; fi
    for variant in desktop cli; do
        source ports/variant.sh
        bash ports/build.sh "$a" "$out" "$variant"
        pkg="$out/${package}_${ver}_$a.deb"
        bash ports/prepare.sh "$a" "$pkg"
        bash ports/demo.sh "$pkg" | tee "$PORTS_BUILD/$a/demo-$variant.log"
        if [[ ${VM:-0} == 1 ]]; then bash ports/vm.sh "$a" "$pkg"; fi
    done
    bash tests/packages.sh "$out" "$a"
done
(cd "$out"; sha256sum splittun{,-cli}_${ver}_*.deb splittun{,-cli}-$ver-ubuntu-*.tar.gz >SHA256SUMS; sha256sum -c SHA256SUMS)
