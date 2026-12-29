#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
base=$PWD
binary="$(realpath "${1:?pass path to Linux release binary}")"
package="$(realpath "${2:?pass a linux-image deb that matches your installed modules}")"
build=$(mktemp -d "$base/target/qemu.XXXXXX")
root=$build/root
mkdir -p "$root"/{bin,sbin,etc,dev,sys,proc,run,tmp,usr/local/bin,vm-splittun}
dpkg-deb -x "$package" "$build/kernel"
kernel=$(find "$build/kernel/boot" -name 'vmlinuz-*' -print -quit)
version=${kernel##*vmlinuz-}
[[ -f /lib/modules/$version/modules.dep ]] || { printf 'Missing /lib/modules/%s\n' "$version" >&2; exit 1; }
cp -L "$binary" "$root/usr/local/bin/splittun"
# A real kernel tunnel is required: a veth pair does not show how encrypted packets are matched.
tunnel=wireguard tool=/usr/bin/wg
if /sbin/modprobe -S "$version" --show-depends amneziawg >/dev/null 2>&1 && [[ -x /usr/bin/awg ]]; then
    tunnel=amneziawg tool=/usr/bin/awg
fi
[[ -x $tool ]] || { printf 'Install wireguard-tools or amneziawg-tools\n' >&2; exit 1; }
printf 'tunnel=%s tool=%s\n' "$tunnel" "$tool" >"$root/vm-splittun/tunnel"
cp tests/kernel-vm.sh "$root/vm-splittun/test"
cp ports/drift.sh "$root/vm-splittun/drift"
touch "$root/vm-splittun/isolated"
cp tests/vm-init.sh "$root/init"
chmod 0755 "$root/init"

keep() { cp -L --parents "$1" "$root"; }
binaries=(/bin/busybox /bin/bash /bin/kmod /usr/bin/ip /usr/sbin/nft /usr/bin/systemd-socket-activate /usr/bin/timeout /usr/bin/curl /usr/bin/setpriv "$tool")
for file in "${binaries[@]}" "$binary"; do
    if [[ $file != "$binary" ]]; then keep "$file"; fi
    while IFS= read -r lib; do [[ -n $lib ]] && keep "$lib"; done < <(ldd "$file" 2>/dev/null | awk '{for(i=1;i<=NF;i++) if ($i ~ /^\//) print $i}')
done
ln -s /bin/kmod "$root/sbin/modprobe"
for command in sh mount mkdir install sleep grep sed cat poweroff ip rm chmod; do
    if [[ $command == ip ]]; then ln -s /usr/bin/ip "$root/bin/ip"; else ln -s /bin/busybox "$root/bin/$command"; fi
done
for file in /lib/modules/"$version"/modules.*; do keep "$file"; done
while IFS= read -r module; do keep "$module"; done < <(
    /sbin/modprobe -S "$version" --show-depends --all nf_tables nft_socket nft_fib_inet nft_masq nft_ct nft_chain_nat veth "$tunnel" |
        awk '/^insmod /{print $2}' | sort -u
)
(cd "$root"; find . -print0 | cpio --quiet --null -o -H newc | gzip > "$build/initramfs.gz")
log="$build/serial.log"
# TCG only. No disk, network adapter, host shares, or host capabilities.
timeout 360 qemu-system-x86_64 -machine accel=tcg -m 1536 -smp 2 -nographic -no-reboot -nic none \
    -kernel "$kernel" -initrd "$build/initramfs.gz" -append 'console=ttyS0 quiet loglevel=3 panic=5 rdinit=/init' | tee "$log"
grep -q 'SPLITTUN_VM_OK' "$log"
