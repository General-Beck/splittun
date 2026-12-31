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
cp tests/state-0.11.json "$root/vm-splittun/"
if [[ -n ${3:-} ]]; then
    dpkg-deb -x "$3" "$build/previous"
    cp "$build/previous/usr/bin/splittun" "$root/vm-splittun/previous"
fi
cp ports/drift.sh "$root/vm-splittun/drift"
touch "$root/vm-splittun/isolated"
cp tests/vm-init.sh "$root/init"
chmod 0755 "$root/init"

keep() { cp -L --parents "$1" "$root"; }
binaries=(/bin/busybox /bin/bash /bin/kmod /usr/bin/ip /usr/sbin/nft /usr/bin/systemd-socket-activate /usr/bin/timeout /usr/bin/curl /usr/bin/setpriv "$tool")
extra=()
if [[ -n ${SSTP_STABLE_TGZ:-} && -z ${SSTP_ROOT:-} ]]; then
    echo 'SSTP_STABLE_TGZ requires SSTP_ROOT (extracted sstp-client and libsstp-api-0)' >&2
    exit 2
fi
if [[ ${TARGETS_LAB:-0} == 1 ]]; then
    [[ ${FAILBACK_LAB:-0} == 0 && ${DAEMON_HEALTH_LAB:-0} == 0 && ${HEALTH_LAB:-0} == 0 && ${TUNNEL_LAB:-0} == 0 && -z ${SSTP_ROOT:-} && -z ${3:-} ]]
    cp tests/targets-lab.sh "$root/vm-splittun/targets"
    install -Dm755 tests/units-fixture.sh "$root/usr/bin/systemctl"
    binaries+=(/usr/bin/jq)
elif [[ ${FAILBACK_LAB:-0} == 1 ]]; then
    if [[ ${DAEMON_HEALTH_LAB:-0} == 1 || ${HEALTH_LAB:-0} == 1 || -n ${SSTP_ROOT:-} || ${TUNNEL_LAB:-0} == 1 || -n ${3:-} ]]; then
        echo 'Run FAILBACK_LAB separately from all other labs and upgrade tests.' >&2
        exit 2
    fi
    cp tests/failback-lab.sh "$root/vm-splittun/lab"
elif [[ ${DAEMON_HEALTH_LAB:-0} == 1 ]]; then
    if [[ ${HEALTH_LAB:-0} == 1 || -n ${SSTP_ROOT:-} || ${TUNNEL_LAB:-0} == 1 || -n ${3:-} ]]; then
        echo 'Run DAEMON_HEALTH_LAB separately from all other labs and upgrade tests.' >&2
        exit 2
    fi
    cp tests/daemon-health-lab.sh "$root/vm-splittun/lab"
elif [[ ${HEALTH_LAB:-0} == 1 ]]; then
    if [[ -n ${SSTP_ROOT:-} || ${TUNNEL_LAB:-0} == 1 ]]; then
        echo 'Run HEALTH_LAB separately from SSTP and TUNNEL_LAB.' >&2
        exit 2
    fi
    cp tests/health-lab.sh "$root/vm-splittun/lab"
elif [[ -n ${SSTP_ROOT:-} ]]; then
    extra+=(tun ppp_generic ppp_async ppp_mppe)
    binaries+=(/usr/sbin/pppd /usr/bin/openssl)
    mkdir -p "$root/usr/lib/x86_64-linux-gnu" "$root/usr/share" "$root/usr/sbin"
    cp -a --parents /usr/lib/x86_64-linux-gnu/gconv /usr/lib/locale/C.utf8 "$root"
    sstp_tools=("$SSTP_ROOT/usr/sbin/sstpc")
    if [[ -n ${SSTP_STABLE_TGZ:-} ]]; then
        # Official 4.44-9807 RTM Linux x64 archive. Link its objects without
        # running the vendor's interactive installer or any VPN tool on the host.
        cp -- "$SSTP_STABLE_TGZ" "$build/stable.tgz"
        (
            cd "$build"
            echo 'e423e7f94a9f1f97a77b6dd425ba54505f69978964ff97843c90cc619fb70599  stable.tgz' | sha256sum -c -
            tar -xzf stable.tgz --no-same-owner vpnserver/code vpnserver/lib vpnserver/hamcore.se2
            cd vpnserver
            for tool in vpnserver vpncmd; do
                gcc "code/$tool.a" -fPIE -O2 -fsigned-char -pthread -m64 -lm -lrt -lpthread \
                    lib/lib{ssl,crypto,iconv,charset,edit,ncurses,z,intelaes}.a -ldl -o "$root/usr/local/bin/$tool"
            done
            install -m644 hamcore.se2 "$root/usr/local/bin/"
            touch "$root/vm-splittun/softether-stable"
        )
    else
        cp -a "$SSTP_ROOT/usr/libexec" "$root/usr/"
        cp -a "$SSTP_ROOT/usr/share/softether-common" "$root/usr/share/"
        cp "$SSTP_ROOT"/usr/bin/vpn{cmd,server} "$root/usr/local/bin/"
        sstp_tools+=("$SSTP_ROOT"/usr/libexec/softether/{vpnserver/vpnserver,vpncmd/vpncmd})
    fi
    install -Dm644 /usr/lib/x86_64-linux-gnu/ossl-modules/legacy.so "$root/usr/libexec/sstp-ossl/legacy.so"
    cp -a "$SSTP_ROOT/usr/lib/pppd" "$root/usr/lib/"
    cp "$SSTP_ROOT"/usr/lib/x86_64-linux-gnu/libsstp* "$root/usr/lib/x86_64-linux-gnu/"
    cp "$SSTP_ROOT/usr/sbin/sstpc" "$root/usr/sbin/"
    for toolfile in "${sstp_tools[@]}"; do
        while IFS= read -r lib; do keep "$lib"; done < <(ldd "$toolfile" | awk '$3 ~ /^\// {print $3}')
    done
    cp tests/sstp-lab.sh "$root/vm-splittun/lab"
elif [[ ${TUNNEL_LAB:-0} == 1 ]]; then
    binaries+=(/usr/sbin/openvpn /usr/bin/openssl)
    extra+=(tun ppp_generic xfrm_interface xfrm_user esp4 nft_xfrm)
    if [[ -n ${XRAY_BIN:-} ]]; then
        install -m 755 "$XRAY_BIN" "$root/usr/local/bin/xray"
    fi
    if [[ -n ${OC_ROOT:-} ]]; then
        mkdir -p "$root/usr/sbin" "$root/usr/lib/x86_64-linux-gnu"
        for program in ocserv ocserv-worker openconnect; do
            path="$OC_ROOT/usr/sbin/$program"
            install -m 755 "$path" "$root/usr/sbin/$program"
            libs="$OC_ROOT/usr/lib/x86_64-linux-gnu"
            while IFS= read -r lib; do
                if [[ $lib == "$libs/"* ]]; then
                    cp -L "$lib" "$root/usr/lib/x86_64-linux-gnu/"
                else keep "$lib"; fi
            done < <(LD_LIBRARY_PATH="$libs" ldd "$path" | awk '$3 ~ /^\// {print $3}')
        done
    fi
    cp tests/tunnel-lab.sh "$root/vm-splittun/lab"
    gcc -O2 -Wall -Werror tests/link-fixture.c -o "$root/usr/local/bin/link-fixture"
fi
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
    /sbin/modprobe -S "$version" --show-depends --all nf_tables nft_socket nft_fib_inet nft_masq nft_ct nft_chain_nat veth "$tunnel" "${extra[@]}" |
        awk '/^insmod /{print $2}' | sort -u
)
(cd "$root"; find . -print0 | cpio --quiet --null -o -H newc | gzip > "$build/initramfs.gz")
log="$build/serial.log"
# TCG only. No disk, network adapter, host shares, or host capabilities.
timeout 360 qemu-system-x86_64 -machine accel=tcg -m 1536 -smp 2 -nographic -no-reboot -nic none \
    -kernel "$kernel" -initrd "$build/initramfs.gz" -append 'console=ttyS0 quiet loglevel=3 panic=5 rdinit=/init' | tee "$log"
grep -q 'SPLITTUN_VM_OK' "$log"
