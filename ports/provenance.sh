#!/usr/bin/env bash
# Sourced by package.sh after comparing the unpacked ELF with Cargo's output.
# Emit only build metadata to the build log, not into the release payload.
commit=$(git rev-parse --verify HEAD 2>/dev/null || echo unknown)
tree=unknown
if [[ $commit != unknown ]]; then
    tree=clean
    git diff --quiet HEAD -- || tree=modified
fi
if [[ ${GITHUB_ACTIONS:-} == true ]]; then
    [[ $commit == "$GITHUB_SHA" && $tree == clean ]]
fi
printf 'provenance commit=%s tracked_tree=%s package=%s target=%s edition=%s epoch=%s\n' \
    "$commit" "$tree" "$base" "$target" "$variant" "$SOURCE_DATE_EPOCH"
printf 'cargo build --locked --release %s\n' "${features[*]:-# default features: desktop}"
rustc -Vv
cargo -V
dpkg-deb --version | sed -n '1p'
xz --version | sed -n '1p'
if [[ $arch == amd64 ]]; then
    cc --version | sed -n '1p'
    ld --version | sed -n '1p'
    rust_host=$(rustc -vV | awk '/^host:/{print $2}')
    bundled=$(rustc --print sysroot)/lib/rustlib/$rust_host/bin/rust-lld
    if [[ -x $bundled ]]; then "$bundled" -flavor gnu --version; fi
else
    "${CLANG:-clang}" --version | sed -n '1p'
    "$lld" -flavor gnu --version
    printf 'cross flags: sysroot, ld.lld, native libraries, dynamic linker %s, startup objects, build-id=sha1\n' "$ld"
fi
# User-provided compiler flags may contain private paths or arbitrary strings.
printf 'remaps: HOME=/build CARGO_HOME=/cargo PROJECT=/src/splittun; RUSTFLAGS sha256=%s\n' \
    "$(printf '%s' "$RUSTFLAGS" | sha256sum | cut -d' ' -f1)"
sha256sum Cargo.lock
(cd "$work/check"; sha256sum usr/bin/splittun)
(cd "$out"; sha256sum "$base" "$package-$version-ubuntu-$ubuntu-$arch.tar.gz")
