# SplitTun 0.13.0~rc1-1 installation

[Русский](INSTALL.ru.md) · [Project](https://github.com/General-Beck/splittun)

## Pick one edition

Use Ubuntu 26.04 on amd64 or arm64, or Ubuntu 24.04 on riscv64. Check `dpkg --print-architecture` and `cat /etc/os-release`. Pick the CLI package for a minimal machine. It includes TUI and Web but has no desktop recommendations, tray, launcher or icon helper. It still needs systemd, cgroup v2, iproute2, nftables and standard system utilities. The desktop variant includes all interfaces. They conflict because they install the same executable, socket and service.

**Release candidate.** The binary reports `0.13.0-rc1`. Check the package revision with `dpkg-deb -f "$deb" Version`. Monitoring and failback timers are off on a fresh installation. Use **App groups → Failback timers** in Web or **m → F3** in the TUI. Either explicit startup flag locks both timers. Older versions may discard stored timers when writing state. See [routing and monitoring](docs/vpn.md#primary-route-stabilization).

**Compatibility.** Back up the state and retain the previous DEB. Remove unsupported daemon arguments before rolling back. Version 0.12.0 drops the monitoring preferences on its next write. Restore a matching state backup together with the package on rollback. Never overwrite live state while the daemon is running.

## Before installation

```bash
package=splittun-cli   # or splittun
deb="./${package}_0.13.0~rc1-1_$(dpkg --print-architecture).deb"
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

The first command installs files and creates the group. Setup grants host-wide policy control, then enables the socket and service. Use a trusted non-root account. A preserved active policy is restored on startup. Sign out and back in. Check `splittun status`, then `splittun networks`. Review `splittun preview` before `splittun apply`. Both editions support `splittun web` and `splittun tui`. Only Desktop provides `splittun tray`.

## Web access from another computer

Both editions support `splittun tui` over SSH and `splittun web` on loopback. The tray always uses loopback. To allow HTTPS from a trusted LAN or VPN, run as a non-root operator and choose one of these commands:

```bash
splittun web --list-interfaces
splittun web --choose
splittun web -i eth0 -i zt0 --port 9177
```

Replace the example names with your actual devices. The picker takes comma-separated numbers. Explicit selection replaces the default: include `-i lo` for local HTTPS too. Only IPv4 is enabled unless you add `--ipv6` (excludes IPv6 link-local). The server binds to the selected devices and all their eligible addresses at startup, never a wildcard. Check the printed URLs. A missing device or failed bind cancels startup. Restart after an address change. No firewall changes are made. Restrict the port to trusted clients and keep it off the public Internet.

Open the printed HTTPS URL on the client. For the temporary self-signed certificate, compare its SHA-256 fingerprint with the server terminal over a trusted channel **before entering the access key**. Do not proceed on a mismatch. For a permanent deployment use a trusted PEM chain with the selected IPs in its SANs and the matching unencrypted private key:

```bash
mkdir -p -m 700 "$HOME/.config/splittun"
splittun web -i zt0 --key-file "$HOME/.config/splittun/web.key" \
  --tls-cert /path/to/fullchain.pem --tls-key /path/to/private.pem
```

HTTPS prints a fresh access key only to an interactive terminal. For unattended use, `--key-file` creates or reads a private operator-owned file (0600, 64 hex digits) and does not print the key. Read it privately on the server, not in a shared log. The Web key is separate from the TLS private key. The browser keeps it in session storage. Sign out to clear it. To revoke access, stop the server and start it with a fresh key file. Anyone with the key can manage host routing and launch configured apps as the Web process user.

## Connection names and automatic failover

Open **Interfaces → Name connections** to give devices friendly labels. Then choose **App groups → Edit** and set the action on primary route loss. A label is not an identity check: the group stays bound to the exact Linux device name, even if it disappears and comes back. If the client recreates a device with a different name, select it again. SplitTun never guesses which similarly named tunnel to trust.

| Action | When the primary is unavailable |
|---|---|
| Block (default) | No fallback. Keep the primary's available routes, including corporate subnets. Missing destinations stay blocked. |
| Backup | Use the selected secondary device. If neither exit qualifies, block traffic. |
| System | Explicitly allow the host's normal routing, which may send traffic outside the VPN. |

For Backup and System, a qualifying exit needs a usable IPv4 or IPv6 default, a pair of covering /1 routes, or a configured on-link IPv4 gateway. A subnet-only tunnel does not qualify for automatic failover. The decision is per group, not per IP family. A missing family on the selected VPN does not silently switch to another network. Direct-network rules retain priority.

The daemon checks opted-in groups every five seconds and returns to the primary automatically. The regular policy refresh still runs every 30 seconds. This is route detection, not a remote health probe. A stalled peer with intact local routes may not trigger a switch. Reconnect applications after a path change if necessary.

```bash
splittun connections
splittun connection-name awg0 Office
splittun connection-name wg1 Standby
splittun group-save Work @Office --allow eth0 --allow zt0 --backup @Standby
splittun preview
```

Use real names. `group-save` replaces the direct network list; include every network you want to keep. Omit the fallback options on an existing group to retain its setting. Use `--on-loss block` to remove the backup or `--on-loss system` to permit normal host routing. Check the entire draft before `splittun apply`.

In the TUI press **g**, use the left/right arrows to select a candidate backup and press **p** for groups. On an existing group, **b** assigns that backup, **x** chooses blocking and uppercase **S** permits system routes. These keys only edit the draft.

### Which way will my app go?

Use `splittun connections` or refresh the Web view for the installed exit. For a running managed app, use **Networks → Check an active route** or run:

```bash
splittun profile firefox.desktop
splittun route firefox.desktop 192.0.2.8
```

Replace the example IP with the actual remote destination. The lookup uses ordered rules, the app cgroup and the active routing mark. It reports the policy decision, kernel interface, gateway and table when available. It is not a packet capture or a reachability test. The query does not change routes.

### Why did a group switch?

Use **History** on a Web group or press **h** on the main TUI screen. The active exit and its reason are separate from the draft. Press **t** on an app rule and enter an IP to look up the active route. Waiting for the app or its cgroup is not a policy block. A lookup error is not a failed connection, and a route found does not prove the server responds. Diagnostics neither launch apps nor send test traffic.

```bash
splittun connections
splittun events
splittun events --limit 20 --json
splittun events --group Work --before 42
```

The daemon keeps 100 committed exit changes across all groups in memory. The first observation, previews and failed installs produce no events. Read newest first by sequence, not by UTC timestamp. Each page has at most 20 items; pass its lowest sequence to `--before` for older entries. Restarting the daemon clears history and restarts numbering. Older daemons still show the exits they support; update and restart the daemon for history.

`primary_ready` describes an available primary route, not a health check. A change to backup or system routes can follow `link_down`, `route_missing` or `gateway_offlink`. If neither configured exit qualifies, `backup_unavailable` indicates blocking. Returning to the same configured primary after fallback is `primary_restored`.

## Update or switch editions

Back up existing state and retain the previous DEB. To update within an edition, install the new package and restart the active daemon before starting 0.12 clients. The package itself does not automatically restart the running service.

```bash
sudo test ! -f /var/lib/splittun/state.json || sudo install -m 600 /var/lib/splittun/state.json "/root/splittun-backup-$(date +%Y%m%d-%H%M%S).json"
sudo apt install "$deb"
sudo systemctl restart splittun.service
splittun --version
splittun status
```

To switch editions, first disable any desktop autostart, close the tray and follow the removal procedure. Disable the policy only when it is safe to return to system routing. Install the other edition and run setup again. Review the preserved draft manually before reapplying. The manual migration helper is for an identical full desktop build, not an edition switch.

## Removal and rollback

For a same-edition rollback, use a maintenance window and a separate console. Record the current socket and service state, then stop both units before installing the previous verified DEB and restoring its matching state backup. Keep the state file private (root, mode 0600). Restore the previous unit state and compare revision, active rules, draft and new connections; do not apply the draft. Stopping the service alone does not remove active rules or prevent socket activation.

Run `splittun autostart off` on Desktop, then close the tray. Run `sudo /usr/bin/splittun disable` if activated. Verify that `active` is null and `cleanup_pending` is false. If cleanup is pending, check `sudo journalctl -u splittun.service -b`, resolve the issue and run `splittun refresh`. Check routes and nftables before `sudo apt remove splittun-cli` (or `splittun`). Configuration and the operator group remain on disk. For rollback, keep the service stopped while restoring a compatible backup and the previous package. Never use a live state file for demo tests.

## Without installation

Unpack the binary archive into a new directory. Run `./splittun about` and `./splittun --help`. For a temporary service that does not change the kernel's routing policy:

```bash
d=$(mktemp -d)
echo "$d"
./splittun --socket "$d/demo.sock" demo --state "$d/state.json"
```

From a second terminal run `./splittun --socket /path/to/demo.sock status` using the printed directory. Stop demo with Ctrl+C.
