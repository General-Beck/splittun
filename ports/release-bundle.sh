#!/usr/bin/env bash
# Rehearse exactly the same aggregation offline or from three CI downloads.
# Require a fresh output directory; never mix artifacts across builds.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
inbox=$(realpath "${1:?CI input directory}")
out=$(realpath -m "${2:?new output directory}")
version=$(dpkg-parsechangelog -SVersion)
cargo=$(python3 -I -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"]["version"])')
bash ports/release-version.sh "$version" "$cargo" "$(dpkg-parsechangelog -SDistribution)" workflow_dispatch refs/heads/main >/dev/null
mkdir "$out"
for arch in amd64 arm64 riscv64; do
    os=26.04
    if [[ $arch == riscv64 ]]; then os=24.04; fi
    for p in splittun splittun-cli; do
        deb="${p}_${version}_$arch.deb"
        tarball="$p-$version-ubuntu-$os-$arch.tar.gz"
        for f in "$deb" "$tarball";do
            [[ -f $inbox/$arch/$f && ! -L $inbox/$arch/$f ]]
            cp "$inbox/$arch/$f" "$out/"
        done
    done
    (cd "$out" && sha256sum *_"$arch".deb *-"$arch".tar.gz) | diff -u "$inbox/$arch/SHA256SUMS-$arch" -
    bash tests/packages.sh "$out" "$arch"
    for p in splittun splittun-cli; do
        deb="$out/${p}_${version}_$arch.deb"
        [[ $(dpkg-deb -f "$deb" Version) == "$version" ]]
        deb_bin=$(dpkg-deb --fsys-tarfile "$deb" | tar -xOf - ./usr/bin/splittun | sha256sum)
        tar_bin=$(tar -xOzf "$out/$p-$version-ubuntu-$os-$arch.tar.gz" splittun | sha256sum)
        [[ $deb_bin == "$tar_bin" ]] || { echo "DEB/TAR mismatch: $p $arch" >&2; exit 1; }
    done
done
for pair in "windows:SplitTun-$cargo-windows-x64-setup.exe" "macos:SplitTun-$cargo-macos-arm64.pkg"; do
    os=${pair%%:*} f=${pair#*:}
    [[ -f $inbox/$os/$f && ! -L $inbox/$os/$f ]]
    cp "$inbox/$os/$f" "$out/"
    (cd "$out" && sha256sum "$f") | diff -u "$inbox/$os/SHA256SUMS-$os" -
done
(
    cd "$out"
    # GitHub renames "~" in asset names; checksum the names users download.
    for f in *~*; do [[ ! -e $f ]] || mv -n -- "$f" "${f//\~/.}"; done
    sha256sum *.deb *.tar.gz *.exe *.pkg >SHA256SUMS
    [[ $(wc -l <SHA256SUMS) == 14 ]]
    sha256sum -c SHA256SUMS
)
