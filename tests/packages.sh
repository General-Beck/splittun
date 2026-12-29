#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
out=$(realpath "${1:-dist}")
arch=${2:-$(dpkg --print-architecture)}
ver=$(dpkg-parsechangelog -SVersion)
t=$(mktemp -d)
trap 'rm -rf -- "$t"' EXIT
for pkg in splittun splittun-cli; do
    deb=$out/${pkg}_${ver}_${arch}.deb
    [[ $(dpkg-deb -f "$deb" Architecture) == "$arch" && $(dpkg-deb -f "$deb" Package) == "$pkg" ]]
    dpkg-deb -R "$deb" "$t/$pkg"
    (cd "$t/$pkg"; md5sum -c --quiet DEBIAN/md5sums)
    cmp LICENSE "$t/$pkg/usr/share/doc/$pkg/LICENSE"
    [[ -x $t/$pkg/usr/bin/splittun && -x $t/$pkg/usr/sbin/splittun-setup ]]
    [[ -f $t/$pkg/usr/lib/systemd/system/splittun.service ]]
    if [[ $pkg == splittun-cli ]]; then
        [[ -z $(dpkg-deb -f "$deb" Recommends) && ! -e $t/$pkg/usr/share/applications && ! -e $t/$pkg/usr/share/icons ]]
        if dpkg-deb -f "$deb" Depends | grep -E 'gtk|xdg-utils|libnotify|python|gdkpixbuf|dbus-user-session'; then exit 1; fi
        if grep -Eq '^==== (ksni|zbus) ' "$t/$pkg/usr/share/doc/$pkg/copyright"; then exit 1; fi
        for dep in axum tokio crossterm tokio-rustls; do grep -q "^==== $dep " "$t/$pkg/usr/share/doc/$pkg/copyright"; done
    else
        [[ -e $t/$pkg/usr/share/applications/splittun.desktop ]]
    fi
done
echo "PASS: package identities, Apache license, payload checksums and CLI dependencies ($arch)"
