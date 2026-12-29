#!/bin/bash
# Run from the source tree. Same minimal offline QEMU environment as the
# network integration suite. No host drives, shared folders or network.
set -euo pipefail
cd "$(dirname "$0")/.."
pkg=$(realpath "${1:?path to .deb}")
kernel=$(realpath "${2:?path to vmlinuz}")
[[ -f $pkg && -f $kernel ]]
mkdir -p target
build=$(mktemp -d "$PWD/target/pkg-guest.XXXXXXXX")
trap 'rm -rf -- "$build"' EXIT
root=$build/root
mkdir -p "$root"/{usr/bin,usr/sbin,usr/lib,dev,sys,proc,etc,tmp,run,root,vm-splittun,var/log,var/lib/dpkg/{info,updates,triggers,parts}}
ln -s usr/bin "$root/bin"
ln -s usr/sbin "$root/sbin"
ln -s usr/lib "$root/lib"
ln -s usr/lib64 "$root/lib64"
mkdir -p "$root/usr/lib64"
cp tests/vm-init.sh "$root/init"
chmod +x "$root/init"
cp tests/deb-guest.sh "$root/vm-splittun/test"
cp tests/state-0.11.json "$root/vm-splittun/"
cp "$pkg" "$root/vm-splittun/package.deb"
if [[ -n ${3:-} ]]; then cp "$3" "$root/vm-splittun/previous.deb"; fi
keep() { cp -L --parents "$(realpath -s "$1" | sed 's|^/lib|/usr/lib|')" "$root"; }
for tool in /usr/bin/{busybox,bash,dpkg,dpkg-query,dpkg-deb,dpkg-split,tar,getent,systemctl,md5sum} /usr/sbin/{groupadd,ldconfig,start-stop-daemon}; do
    keep "$tool"
    while IFS= read -r lib; do keep "$lib"; done < <(ldd "$tool" 2>/dev/null | awk '{for(i=1;i<=NF;i++) if ($i ~ /^\//) print $i}')
done
keep /usr/lib/x86_64-linux-gnu/libgcc_s.so.1
for command in sh mount mkdir install sleep grep sed cat poweroff rm touch ls chmod cmp stat ln readlink diff; do
    ln -s /usr/bin/busybox "$root/usr/bin/$command"
done
for unit in sockets.target multi-user.target; do keep "/usr/lib/systemd/system/$unit"; done
touch "$root/var/lib/dpkg/status"
(cd "$root"; find . -print0 | cpio --quiet --null -o -H newc | gzip -1 > "$build/pkg.gz")
timeout 160 qemu-system-x86_64 -machine accel=tcg -m 1536 -smp 2 -nographic -no-reboot -nic none \
    -kernel "$kernel" -initrd "$build/pkg.gz" -append 'console=ttyS0 quiet loglevel=3 panic=5 rdinit=/init' | tee "$build/result"
grep -q 'SPLITTUN_VM_OK' "$build/result"
