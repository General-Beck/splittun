#!/usr/bin/env bash
# Disposable TCG virtual machine, no block devices, host mounts, or external NICs.
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."
b=${PORTS_BUILD:-"$PWD/target/ports"}
a=${1:?architecture}
case $a in
    arm64) cpu=aarch64; console=ttyAMA0; opts=(-cpu max) ;;
    riscv64) cpu=riscv64; console=ttyS0; opts=(-bios "${OPENSBI:-default}") ;;
    *) exit 2 ;;
esac
d=$b/$a
sys=$d/root
vm=$(mktemp -d "$d/test.XXXXXX")
trap 'rm -rf -- "$vm"' EXIT
r=$vm/fs
mkdir -p "$r"/{usr/bin,usr/sbin,usr/lib,usr/local/bin,proc,run,sys,tmp,root,dev,etc,vm-splittun,var/log,var/lib/dpkg/{info,updates,triggers,parts}}
for dir in bin sbin lib; do ln -s usr/$dir "$r/$dir"; done
cp -a "$sys/usr/lib/$cpu-linux-gnu" "$r/usr/lib/"
cp -a "$sys/usr/lib/ld-linux-"* "$r/usr/lib/"
if [[ ! -L $sys/lib && -d $sys/lib/$cpu-linux-gnu ]]; then
    cp -a "$sys/lib/$cpu-linux-gnu/." "$r/usr/lib/$cpu-linux-gnu/"
fi
mkdir -p "$r/usr/lib/systemd/system"
cp "$sys"/usr/lib/systemd/system/{sockets,multi-user}.target "$r/usr/lib/systemd/system/"
for t in busybox bash ip systemctl systemd-socket-activate kmod curl wg tar dpkg dpkg-query dpkg-split dpkg-deb getent timeout install; do
    p=$sys/usr/bin/$t
    [[ -x $p ]] || p=$sys/bin/$t
    cp -L "$p" "$r/usr/bin/$t"
done
cp -L "$sys"/usr/sbin/{nft,groupadd,start-stop-daemon,ldconfig*} "$r/usr/sbin/"
ln -s /bin/kmod "$r/sbin/modprobe"
for t in sh mount mkdir sleep grep sed cat poweroff rm touch ls chmod cmp stat ln readlink diff md5sum uname; do
    ln -s /bin/busybox "$r/bin/$t"
done
touch "$r/var/lib/dpkg/status" "$r/vm-splittun/isolated"
install -m755 tests/vm-init.sh "$r/init"
cp ports/guest.sh "$r/vm-splittun/test"
cp tests/deb-guest.sh "$r/vm-splittun/deb-guest"
cp tests/state-0.11.json "$r/vm-splittun/"
cp tests/kernel-vm.sh "$r/vm-splittun/network"
cp ports/drift.sh "$r/vm-splittun/drift"
printf 'tunnel=wireguard tool=/usr/bin/wg\n' >"$r/vm-splittun/tunnel"
if [[ -n ${2:-} ]]; then
    [[ $(dpkg-deb -f "$2" Architecture) == "$a" ]]
    cp "$2" "$r/vm-splittun/package.deb"
    if [[ -n ${3:-} ]]; then
        [[ $(dpkg-deb -f "$3" Architecture) == "$a" ]]
        cp "$3" "$r/vm-splittun/previous.deb"
        dpkg-deb -x "$3" "$vm/previous"
        cp "$vm/previous/usr/bin/splittun" "$r/vm-splittun/previous"
    fi
else
    cp "$d"/cargo/*gnu/release/splittun "$r/usr/local/bin/"
fi
k=$(echo "$d"/kernel/boot/vmlinuz-*)
ver=${k##*vmlinuz-}
base=$d/kernel
[[ -d $base/lib/modules ]] || base=$base/usr
depmod -b "$base" "$ver"
mkdir -p "$r/lib/modules/$ver"
cp "$base/lib/modules/$ver"/modules.* "$r/lib/modules/$ver/"
modprobe -d "$base" -S "$ver" --show-depends --all nf_tables nft_socket nft_fib_inet nft_masq nft_ct nft_chain_nat veth wireguard >"$vm/modules"
while read -r action file rest; do
    [[ $action == insmod ]] || continue
    install -Dm644 "$file" "$r/${file#"$base/"}"
done <"$vm/modules"
if [[ $a == arm64 ]]; then
    # Ubuntu's signed EFI wrapper contains a zstd kernel frame with trailing sections.
    off=$(grep -aob $'\x28\xb5\x2f\xfd' "$k" | cut -d: -f1 | head -1)
    [[ $off =~ ^[0-9]+$ ]]
    tail -c "+$((off+1))" "$k" | zstd -dc >"$vm/Image" 2>"$vm/zstd.log" || grep -qi 'unsupported format' "$vm/zstd.log"
    [[ $(od -An -tx4 -j56 -N4 "$vm/Image" | tr -d ' ') == 644d5241 ]]
    k=$vm/Image
fi
(cd "$r"; find . -print0 | cpio --quiet --null -o -H newc --owner=0:0 | gzip -1 >"$vm/ram.gz")
timeout 360 "qemu-system-$cpu" -machine virt,accel=tcg "${opts[@]}" -m 1536 -smp 2 -nographic -no-reboot -nic none -kernel "$k" -initrd "$vm/ram.gz" -append "console=$console quiet loglevel=3 panic=3 rdinit=/init" | tee "$vm/serial"
cp "$vm/serial" "$d/vm.log"
grep -q '^SPLITTUN_VM_OK' "$d/vm.log"
if grep -q '^XFAIL:' "$d/vm.log"; then exit 1; fi
