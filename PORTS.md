# Building the two editions

[Русский](PORTS.ru.md) · [Installation](ports/INSTALL.md)

Run as a regular user on Ubuntu x86-64 in a path without spaces. Use Cargo, rustc, rust-lld, clang, llvm-ar, openssl, dpkg-dev, jq, gcc, binutils, desktop-file-utils, bash, apt, curl, xz-utils, gpgv, ubuntu-keyring and qemu-user. Cargo.lock is mandatory. Set CARGO_NET_OFFLINE=true only with an up-to-date local Cargo cache.

```bash
bash build-deb.sh dist desktop
bash build-deb.sh dist cli
bash tests/packages.sh dist amd64
rustup target add aarch64-unknown-linux-gnu riscv64gc-unknown-linux-gnu
bash ports/all.sh dist
```

On a clean host, the cross scripts fetch Ubuntu base release indexes from https://ports.ubuntu.com/ubuntu-ports, verify InRelease with the Ubuntu archive keyring and verify each index and package checksum. Resolute supplies arm64 with glibc 2.43. Noble supplies riscv64 with glibc 2.39. The local sysroot is only used for linking and verification; target packages rely on system libc6 and libgcc-s1. RISC-V uses the RV64GC LP64D ABI.

```bash
a=riscv64
bash ports/prepare.sh "$a"
bash ports/build.sh "$a" dist cli
pkg="dist/splittun-cli_$(dpkg-parsechangelog -SVersion)_${a}.deb"
bash ports/prepare.sh "$a" "$pkg"
bash ports/demo.sh "$pkg"
bash ports/prepare.sh "$a" vm
bash ports/vm.sh "$a" "$pkg"
```

Set VM=1 to run both editions in disposable guests with ports/all.sh. They also require qemu-system-aarch64, qemu-system-riscv64, OpenSBI, kmod, cpio, gzip and zstd. Set OPENSBI to the path of generic/fw_dynamic.bin if needed. Never run guest.sh, drift.sh, tests/deb-guest.sh or tests/kernel-vm.sh on a host. Tests run in TCG without an external network adapter, host disk or shared directory. The guest uses a minimal initramfs, not a desktop session. The dpkg guest test bypasses dependency resolution only there. APT simulation with an isolated list and status database separately checks required packages.

For native VM tests, pass a matching Ubuntu kernel image package and use installed matching modules. Supply a verified previous DEB of the same edition and architecture. For a release candidate check upgrade and rollback from the latest stable and the previous candidate. Repeat for both editions. Use the binary extracted from the actual candidate, not a local rebuild.

```bash
old=/path/to/splittun_0.12.0-1_amd64.deb
deb="dist/splittun_$(dpkg-parsechangelog -SVersion)_amd64.deb"
dpkg-deb -x "$deb" target/verify-desktop
bash tests/qemu-ubuntu.sh target/verify-desktop/usr/bin/splittun /path/to/linux-image.deb "$old"
bash tests/deb-vm.sh "$deb" /path/to/vmlinuz "$old"
```

The CLI edition uses `--no-default-features`. Axum, Tokio, rustls and crossterm are included; ksni and zbus are excluded. The full and CLI packages are built into separate Cargo output directories.

Keep separate build logs per edition and architecture. After verifying the extracted ELF, `ports/provenance.sh` prints the commit, target, tool versions, features, path-remapping policy, compiler flag digest and SHA-256 of the lockfile, ELF, DEB and archive. Compare two clean builds in the same environment before claiming reproducibility. Guest cycles 1 and 10 wait for automatic detection, cycles 2–9 explicitly refresh after route changes. A guest without an earlier package does not test rollback.

Prefer DEB installation. For a fresh manual installation from source only, build with `cargo build --locked --release --no-default-features` and run `sudo env SPLITTUN_VARIANT=cli bash install.sh target/release/splittun`. Do not mix a manual installation with DEB packages.
