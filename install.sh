#!/usr/bin/env bash
set -euo pipefail

variant=${SPLITTUN_VARIANT:-desktop}
[[ $variant == desktop || $variant == cli ]] || exit 2
if [[ ${EUID} -ne 0 ]]; then
    printf 'Run: sudo env SPLITTUN_VARIANT=%s bash install.sh [path-to-binary]\n' "$variant" >&2
    exit 1
fi

base="$(dirname -- "$(realpath -- "${BASH_SOURCE[0]}")")"
bin="${1:-$base/target/release/splittun}"
[[ -x $bin ]] || { printf 'Missing executable: %s\n' "$bin" >&2; exit 1; }
for p in /usr/bin/ip /usr/sbin/nft /usr/bin/timeout /usr/bin/systemd-run; do
    [[ -x $p ]] || { printf 'Missing %s. Install iproute2, nftables, coreutils and systemd.\n' "$p" >&2; exit 1; }
done

if ! getent group splittun >/dev/null; then groupadd --system splittun; fi
install -D -m 0755 "$bin" /usr/local/bin/splittun
install -D -m 0644 "$base/systemd/splittun.socket" /etc/systemd/system/splittun.socket
install -D -m 0644 "$base/systemd/splittun.service" /etc/systemd/system/splittun.service
if [[ $variant == desktop ]]; then
install -D -m 0644 "$base/desktop/splittun.desktop" /usr/local/share/applications/splittun.desktop
install -D -m 0644 "$base/desktop/splittun.svg" /usr/local/share/icons/hicolor/scalable/apps/splittun.svg
fi
systemctl daemon-reload
printf '%s\n' 'Files installed. Service not started. Network unchanged.' \
    'New user: sudo usermod -aG splittun "$USER" (then sign in again).' \
    'To activate: sudo systemctl enable --now splittun.socket splittun.service'
