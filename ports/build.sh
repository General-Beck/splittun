#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
arch=${1:?arm64 or riscv64}
out=$(realpath -m "${2:-dist}")
variant=${3:-desktop}
source ports/variant.sh
b=${PORTS_BUILD:-"$PWD/target/ports"}
case $arch in
    arm64) cpu=aarch64; target=aarch64-unknown-linux-gnu; gcc=15; ld=ld-linux-aarch64.so.1; machine=AArch64 ;;
    riscv64) cpu=riscv64; target=riscv64gc-unknown-linux-gnu; gcc=13; ld=ld-linux-riscv64-lp64d.so.1; machine=RISC-V ;;
    *) echo "Unknown architecture" >&2; exit 2 ;;
esac
host=$(rustc -vV | awk '/^host:/{print $2}')
rust=$(rustc --print sysroot)
lld=$rust/lib/rustlib/$host/bin/rust-lld
if [[ -d $b/lib/rustlib/$target/lib ]]; then rust=$b; fi
[[ -d $rust/lib/rustlib/$target/lib ]] || { echo "rustup target add $target"; exit 1; }
[[ -e $b/$arch/root/usr/lib/$ld ]] || bash ports/prepare.sh "$arch"
d=$b/$arch
sys=$d/root
if [[ ! -L $sys/lib ]]; then
    mkdir -p "$d/link"
    # Both editions can prepare the same sysroot concurrently. Do not unlink
    # a working symlink or follow it into a directory when another job wins.
    ensure_link() {
        ln -sT "$1" "$2" 2>/dev/null || [[ -L $2 && $(readlink "$2") == "$1" ]]
    }
    ensure_link "$d/root/usr" "$d/link/usr"
    ensure_link usr/lib "$d/link/lib"
    sys=$d/link
fi
lib=$sys/usr/lib/$cpu-linux-gnu
cc_target=${target//-/_}
export "CC_$cc_target=${CLANG:-clang}" "AR_$cc_target=llvm-ar"
export "CFLAGS_$cc_target=--target=$cpu-unknown-linux-gnu --sysroot=$sys -I$sys/usr/include/$cpu-linux-gnu"
gccdir=$sys/usr/lib/gcc/$cpu-linux-gnu/$gcc
export CARGO_TARGET_DIR=$d/cargo-$variant
export RUSTFLAGS="--sysroot=$rust -Clinker=$lld -Clinker-flavor=ld.lld -Clink-arg=--sysroot=$sys -Lnative=$lib -Lnative=$gccdir -Clink-arg=--dynamic-linker=/lib/$ld -Clink-arg=$lib/Scrt1.o -Clink-arg=$lib/crti.o -Clink-arg=$gccdir/crtbeginS.o -Clink-arg=$gccdir/crtendS.o -Clink-arg=$lib/crtn.o -Clink-arg=--build-id=sha1"
export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$HOME=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/src/splittun"
runner=(qemu-"$cpu" -L "$sys")
runnerkey=CARGO_TARGET_${target^^}_RUNNER
export "${runnerkey//-/_}=${runner[*]}"
cargo build -q --release --locked "${features[@]}" --target "$target"
cargo test -q --release --locked "${features[@]}" --target "$target" -- --test-threads=2
binary=$CARGO_TARGET_DIR/$target/release/splittun
readelf -hW "$binary" | grep -E "Machine: +$machine$"
readelf -lW "$binary" | grep -F "Requesting program interpreter: /lib/$ld]"
max=$(readelf -VW "$binary" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu | tail -1)
dpkg --compare-versions "${max#GLIBC_}" le 2.39
while read -r so; do
    case $so in libc.so.6|libm.so.6|libgcc_s.so.1|"$ld") ;; *) echo "Unexpected library: $so"; exit 1;; esac
done < <(readelf -dW "$binary" | awk -F'[][]' '/NEEDED/{print $2}')
source ports/package.sh
