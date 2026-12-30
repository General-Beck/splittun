#!/bin/bash
set -euo pipefail
[[ ${SPLITTUN_QEMU_TEST-} == 1 && $$ != 1 && -f /vm-splittun/package.deb ]] || exit 99
trap 'echo "FAIL: line $LINENO"' ERR
export LC_ALL=C HOME=/root
printf 'root:x:0:0:root:/root:/bin/bash\n' >/etc/passwd
printf 'root:x:0:\n' >/etc/group
printf 'passwd: files\ngroup: files\n' >/etc/nsswitch.conf
printf 'SYS_GID_MIN 100\nSYS_GID_MAX 999\n' >/etc/login.defs
pkg=/vm-splittun/package.deb
package=$(dpkg-deb -f "$pkg" Package)
version=$(dpkg-deb -f "$pkg" Version)
rust_version() {
    local v=${1%-*}
    printf '%s' "${v//\~/-}"
}
[[ $package == splittun || $package == splittun-cli ]]
# The initramfs contains tools but no distribution package database.
# APT dependency resolution is checked separately on the Ubuntu host.
if [[ -s /vm-splittun/previous.deb ]]; then
    dpkg --force-depends -i /vm-splittun/previous.deb
    previous=$(dpkg-deb -f /vm-splittun/previous.deb Version)
    [[ $(splittun --version) == "splittun $(rust_version "$previous")" ]]
    mkdir -p /var/lib/splittun
    saved='{"revision":17,"draft":{"rules":[]},"active":null}'
    printf '%s\n' "$saved" >/var/lib/splittun/state.json
    dpkg --force-depends -i "$pkg"
    [[ $(splittun --version) == "splittun $(rust_version "$version")" ]]
    [[ $(cat /var/lib/splittun/state.json) == "$saved" ]]
    [[ $(grep -c '^splittun:' /etc/group) == 1 ]]
    echo "PASS: upgrade $previous to $version preserves previous state and group"
    # No service manager is running: preserve the disabled socket and service.
    fixture=/vm-splittun/state-0.11.json
    state=/var/lib/splittun/state.json
    [[ $(dpkg-deb -f /vm-splittun/previous.deb Package) == "$package" ]]
    check_offline() {
        [[ $(splittun --version) == "splittun $(rust_version "$1")" ]]
        [[ ! -S /run/splittun.sock && ! -L /etc/systemd/system/sockets.target.wants/splittun.socket ]]
        [[ ! -L /etc/systemd/system/multi-user.target.wants/splittun.service ]]
        [[ $(grep -c '^splittun:' /etc/group) == 1 ]]
        cmp "$state" "$fixture"
    }
    dpkg --force-depends -i /vm-splittun/previous.deb
    busybox cp "$fixture" "$state"
    busybox cp "$state" /vm-splittun/saved
    check_offline "$previous"
    dpkg --force-depends -i "$pkg"
    check_offline "$version"
    echo "PASS: $package populated upgrade $previous to $version, active/draft preserved byte for byte"
    dpkg --force-depends -i /vm-splittun/previous.deb
    check_offline "$previous"
    busybox cp /vm-splittun/saved "$state"
    check_offline "$previous"
    echo "PASS: $package rollback $version to $previous and offline state restore"
    dpkg --force-depends -i "$pkg"
    check_offline "$version"
    echo "PASS: $package populated re-upgrade $version, offline units unchanged"
    printf '%s\n' "$saved" >"$state"
    dpkg --remove "$package"
fi
dpkg --force-depends -i "$pkg"
getent group splittun
[[ $(/usr/bin/splittun --version) == "splittun $(rust_version "$version")" ]]
[[ -x /usr/sbin/splittun-setup && ! -e /usr/local/bin/splittun ]]
grep -Fxq 'ExecStart=/usr/bin/splittun daemon' /usr/lib/systemd/system/splittun.service
if [[ $package == splittun-cli ]]; then
    [[ ! -e /usr/share/applications/splittun.desktop && ! -e /usr/share/icons/hicolor/scalable/apps/splittun.svg ]]
    if /usr/bin/splittun tray --help >/dev/null 2>&1; then exit 1; fi
    echo 'PASS: no tray, icon or desktop launcher in CLI package'
else
    grep -Fxq 'Exec=/usr/bin/splittun tray' /usr/share/applications/splittun.desktop
fi
[[ ! -e /etc/systemd/system/sockets.target.wants/splittun.socket ]]
(cd /; md5sum -c /var/lib/dpkg/info/$package.md5sums)
echo 'PASS: install, group, metadata, binary, edition-specific payload and unit paths'
systemctl --root=/ enable splittun.socket splittun.service
[[ -L /etc/systemd/system/multi-user.target.wants/splittun.service ]]
[[ -L /etc/systemd/system/sockets.target.wants/splittun.socket ]]
systemctl --root=/ disable splittun.socket splittun.service
mkdir -p /var/lib/splittun /usr/local/bin
kept='{"revision":23,"draft":{"rules":[]},"active":null,"cleanup_pending":false}'
printf '%s\n' "$kept" >/var/lib/splittun/state.json
printf 'keep-legacy\n' >/usr/local/bin/splittun
dpkg --force-depends -i "$pkg"
[[ $(grep -c '^splittun:' /etc/group) == 1 ]]
[[ $(cat /usr/local/bin/splittun) == keep-legacy ]]
# Exercise the real prerm with an inactive socket, emulating only systemctl
# in this minimal initramfs. No full systemd instance is running here.
mkdir -p /run/systemd/system /vm-splittun/fixture
printf '%s\n' '#!/bin/sh' 'case "$1" in' 'show) echo "/usr/lib/systemd/system/$5" ;;' 'is-active) exit 3 ;;' 'disable) touch /vm-splittun/disabled ;;' '*) exit 1 ;;' 'esac' >/vm-splittun/fixture/systemctl
chmod +x /vm-splittun/fixture/systemctl
prerm=/var/lib/dpkg/info/$package.prerm
printf '%s\n' "${kept/false/true}" >/var/lib/splittun/state.json
if PATH=/vm-splittun/fixture:$PATH "$prerm" remove; then echo 'FAIL: pending removal allowed'; exit 1; fi
[[ ! -e /vm-splittun/disabled ]]
printf '%s\n' "$kept" >/var/lib/splittun/state.json
PATH=/vm-splittun/fixture:$PATH "$prerm" remove
[[ -f /vm-splittun/disabled ]]
busybox rmdir /run/systemd/system
echo 'PASS P1.3: package removal refused while cleanup pending, allowed when confirmed'
dpkg --remove "$package"
[[ ! -e /usr/bin/splittun && ! -e /usr/lib/systemd/system/splittun.service ]]
[[ $(cat /var/lib/splittun/state.json) == "$kept" ]]
[[ $(cat /usr/local/bin/splittun) == keep-legacy ]]
echo 'PASS: offline systemd enable/disable, reinstall, removal and state preservation'
