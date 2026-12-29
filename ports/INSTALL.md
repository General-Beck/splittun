# SplitTun 0.9.0 installation

[Русский](INSTALL.ru.md) · [Project](https://github.com/General-Beck/splittun)

## Pick one edition

Use Ubuntu 26.04 on amd64 or arm64, or Ubuntu 24.04 on riscv64. Check `dpkg --print-architecture` and `cat /etc/os-release`. Pick the CLI package for a minimal machine. It has no desktop recommendations and does not include a tray, Web server, TUI, launcher or icon helper. It still needs systemd, cgroup v2, iproute2, nftables and standard system utilities. The desktop variant includes all interfaces. They conflict because they install the same executable, socket and service.

## Before installation

```bash
package=splittun-cli   # or splittun
deb="./${package}_0.9.0-1_$(dpkg --print-architecture).deb"
grep -F "  ${deb#./}" SHA256SUMS | sha256sum -c -
dpkg-deb -I "$deb"
apt -s install "$deb"
test -f /sys/fs/cgroup/cgroup.controllers
ip -4 rule show
ip -6 rule show
sudo nft list tables
```

Stop if the digest, OS or architecture does not match. Review APT removals. Keep an alternate connection for remote work. Do not use reserved priorities 8000–8127, tables 42100–42227, protocol 242 or nft table inet splittun_managed for other policies.

## Fresh install

```bash
sudo apt install "$deb"
splittun about
sudo /usr/sbin/splittun-setup "$USER"
```

The first command installs files and creates the group. Setup grants host-wide policy control, then enables the socket and service. Use a trusted non-root account. A preserved active policy is restored on startup. Sign out and back in. Check `splittun status`, then `splittun networks`. Review `splittun preview` before `splittun apply`. Desktop clients can use `splittun web`, `splittun tui` and `splittun tray`.

## Update or switch editions

Back up existing state and retain the previous DEB. To update within an edition, install the new package and restart the active daemon before starting 0.9 clients. The package itself does not automatically restart the running service.

```bash
sudo test ! -f /var/lib/splittun/state.json || sudo install -m 600 /var/lib/splittun/state.json "/root/splittun-backup-$(date +%Y%m%d-%H%M%S).json"
sudo apt install "$deb"
sudo systemctl restart splittun.service
splittun --version
splittun status
```

To switch editions, first disable any desktop autostart, close the tray and follow the removal procedure. Disable the policy only when it is safe to return to system routing. Install the other edition and run setup again. Review the preserved draft manually before reapplying. The manual migration helper is for an identical full desktop build, not an edition switch.

## Removal and rollback

Run `splittun autostart off` on Desktop, then close the tray. Run `sudo /usr/bin/splittun disable` if activated. Verify that `active` is null and `cleanup_pending` is false. If cleanup is pending, check `sudo journalctl -u splittun.service -b`, resolve the issue and run `splittun refresh`. Check routes and nftables before `sudo apt remove splittun-cli` (or `splittun`). Configuration and the operator group remain on disk. For rollback, keep the service stopped while restoring a compatible backup and the previous package. Never use a live state file for demo tests.

## Without installation

Unpack the binary archive into a new directory. Run `./splittun about` and `./splittun --help`. For a temporary service that does not change the kernel's routing policy:

```bash
d=$(mktemp -d)
echo "$d"
./splittun --socket "$d/demo.sock" demo --state "$d/state.json"
```

From a second terminal run `./splittun --socket /path/to/demo.sock status` using the printed directory. Stop demo with Ctrl+C.
