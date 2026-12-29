#!/bin/bash
set -euo pipefail
[[ ${SPLITTUN_QEMU_TEST:-} == 1 && -f /vm-splittun/isolated && $$ != 1 ]] || exit 99
export HOME=/root LC_ALL=C
ln -s /proc/self/fd/0 /dev/stdin
ln -s /proc/self/fd/1 /dev/stdout
ln -s /proc/self/fd/2 /dev/stderr
uname -m
uname -r
dpkg --print-architecture
if [[ -e /vm-splittun/package.deb ]]; then
    bash /vm-splittun/deb-guest
    dpkg --force-depends -i /vm-splittun/package.deb
    package=$(dpkg-deb -f /vm-splittun/package.deb Package)
    [[ $(dpkg-query -W -f='${Architecture}' "$package") == "$(dpkg --print-architecture)" ]]
    ln -sf /usr/bin/splittun /usr/local/bin/splittun
fi
bash /vm-splittun/network
echo 'PASS: guest package architecture and network suite'
