<img src="desktop/splittun.svg" width="64" height="64" alt="">

# SplitTun

**Choose which apps use a VPN without losing access to your local network.** SplitTun is a Linux daemon that routes outgoing traffic by application, group, destination network or domain. It uses existing interfaces, so you keep your current VPN client and system DNS.

[Русский](README.ru.md) · [Installation](ports/INSTALL.md) · [VPN compatibility](docs/vpn.md) · [Security controls](docs/controls.md) · [Builds](PORTS.md) · [Apache-2.0](LICENSE)

## One browser, three paths

Suppose Firefox needs the VPN for public sites, a direct route to the home NAS and a private connection to a ZeroTier server. Create a profile called `Work` and select the three interfaces. SplitTun tracks their connected subnets, so you do not need to maintain a list of local hosts.

![Firefox in Work uses awg0 for the Internet, eth0 for LAN and zt0 for ZeroTier. Unmatched apps keep their system routes.](docs/routing.en.svg)

- **For an app or group:** select a primary exit and the networks it can reach directly. Apps not matched by any rule keep the system routes.
- **For a destination:** send an IPv4 or IPv6 subnet or an exact domain through a chosen interface. Domain rules match resolved addresses, not URL paths.
- **Before changing the network:** edit a shared draft, inspect the proposed routes, then apply it. A saved draft does not change live traffic.

SplitTun does not create VPN connections, authenticate to a provider or replace a firewall. If your VPN has already changed the system default route, unmatched programs still follow that route.

## Try it

The illustrations use example interface names and a single application. Expand a guide to see the controls. Replace `awg0`, `eth0`, `zt0` and `firefox.desktop` with values from `splittun networks` and `splittun apps`.

<details open>
<summary><strong>Web: assign Firefox to Work</strong></summary>

Run `splittun web` as a regular operator and open the private local URL from the terminal. For remote access, see [HTTPS on selected interfaces](ports/INSTALL.md#web-access-from-another-computer).

![Illustrated Web walkthrough: create Work, select Firefox, assign it, review the plan and launch after applying.](docs/walkthrough.en.svg)

1. **App groups → + New group.** Enter `Work`, choose `awg0` and check `eth0` and `zt0` under **Direct access**. Select **Save draft**.
2. **Choose apps.** Check Firefox, select `Work` as the target and click **Assign**. For a single app without a group, use **Networks** next to the app instead.
3. **Preview → Apply.** Review the entire draft, including other operators’ edits. After confirmation, close any existing unmanaged Firefox instance, then use **Launch all** on the group. Existing processes do not move automatically.

</details>

<details>
<summary><strong>TUI: configure a single app over SSH</strong></summary>

Start `splittun tui`. Use this sequence to assign an interface directly rather than creating a group:

| Task | Keys |
|---|---|
| Choose applications | <kbd>g</kbd>, then <kbd>↑</kbd> / <kbd>↓</kbd> and <kbd>Space</kbd> |
| Select the primary exit | <kbd>←</kbd> / <kbd>→</kbd> |
| Mark direct networks | <kbd>n</kbd>, arrows, <kbd>Space</kbd>, then <kbd>Esc</kbd> |
| Save to draft and return | <kbd>Enter</kbd>, then <kbd>Esc</kbd> |
| Preview, return, then apply when ready | <kbd>p</kbd>, <kbd>Esc</kbd>, <kbd>a</kbd> and confirm |

Application launch uses the operator's systemd user session. For a server with no desktop entries, use network or domain rules instead.

</details>

<details>
<summary><strong>CLI: create the same group and check the result</strong></summary>

```bash
splittun networks
splittun apps
splittun group-save Work awg0 --allow eth0 --allow zt0
splittun group-add Work firefox.desktop
splittun preview
```

Stop here to leave the active policy unchanged. After reviewing the full plan, close any unmanaged Firefox instances and run:

```bash
splittun apply
splittun group-run Work
splittun profile firefox.desktop
```

Check the active primary interface and both direct networks. To remove **all** active SplitTun rules, use `splittun disable` only if returning to system routes is safe for your connection.

</details>

<details>
<summary><strong>Demo: explore the UI without applying kernel routes</strong></summary>

With the binary installed, start an isolated demo as a regular user. This uses its own socket and state file, reads actual interface names and leaves kernel routing untouched.

```bash
d=$(mktemp -d)
printf 'Run in another terminal: splittun --socket %q web\n' "$d/demo.sock"
splittun --socket "$d/demo.sock" demo --state "$d/state.json"
```

Copy the printed command into a second terminal. You can replace `web` with `tui`. Confirm the UI shows demo mode. The demo does not launch applications. Stop both processes with Ctrl+C.

</details>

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

### How do I prevent frequent switches back to the primary?

Since 0.13.0-rc1, open **App groups → Failback timers** in Web and choose **Save timers**. In the TUI press **m → F3** (or **m → f**), type the first number, press **Tab** and type the second. Press **Enter** to review and **Enter** again to save. **Esc** cancels before confirmation.

For example, **30 and 15** keep each group on its explicit, usable backup for at least 30 seconds and require a stable primary route for 15 seconds before returning. The timers overlap. Use whole seconds from 0 to 3600. Zero disables that condition; both default to zero.

The settings are global but each group has its own clocks. Changes persist separately from the draft and take effect at the next route check without restarting the daemon. Monitoring need not be enabled. Explicitly passing either `--failback-delay` or `--primary-stable` locks both fields.

Losing the backup never waits for these timers. This option does not authorize system routing or enable remote probes. During a hold, `splittun connections` shows both remaining times. See the [systemd example, limits and VM test](docs/vpn.md#primary-route-stabilization).

### Which way will my app go?

Use `splittun connections` or refresh the Web view for the installed exit. For a running managed app, use **Networks → Check an active route** or run:

```bash
splittun profile firefox.desktop
splittun route firefox.desktop 192.0.2.8
```

Replace the example IP with the actual remote destination. The lookup uses ordered rules, the app cgroup and the active routing mark. It reports the policy decision, kernel interface, gateway and table when available. It is not a packet capture or a reachability test. The query does not change routes.

### When was a group checked?

Run `splittun tui` and press **m** on the main screen. The group monitor shows active assignments, the selected exit, status and last check time in UTC. If monitoring is off, this view says so without enabling it. Monitoring is always off in demo mode.

The TUI reads the daemon report every five seconds while this screen is open. Use **↑/↓** to select a group, **PgUp/PgDn** to move eight positions, or **Home/End** for the first and last groups. Press **r** to read the report again or **Esc**, **m** or **q** to return to the rules and stop polling. Selection follows the group across reordering. This view neither applies drafts nor sends network probes.

Open **App groups** in Web. Each card shows the active assignment's status and **Last check** (the daemon's date and time in UTC). A pending check has no timestamp. If data goes stale, the card keeps the time but no longer presents the old result as current.

With [route monitoring](docs/vpn.md) enabled, the visible tab reads the same report as `splittun health` every five seconds. This does not trigger checks or change routes. “Local route present” does not mean a remote server responded. Monitoring is off by default.

### How do I view health history or pause one group?

In the TUI press **m**, select a group and press **h** for its health history. Press **F2** to pause or resume monitoring, then **Enter** to confirm or **Esc** to cancel. In Web use **Health history** and **Pause monitoring** on the group card.

```bash
splittun health-events --group Full --limit 10
splittun health-events --before 42 --json
splittun group-monitor Full off
splittun group-monitor Full on
```

Replace `Full` with an active group name. Pausing observations does not stop a tunnel, apply a draft or change rules. The resume command only works when the daemon already runs with `--monitor-routes`. See [retention, preferences and downgrade notes](docs/vpn.md#health-history-and-pause).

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

## Choose an edition

**Stable:** [SplitTun 0.12.0](https://github.com/General-Beck/splittun/releases/tag/v0.12.0). The quick start below uses this version. See the [stable release notes](docs/releases/0.12.0.md#english) or [build from source](PORTS.md).

**Prerelease:** [SplitTun 0.14.0-rc1](https://github.com/General-Beck/splittun/releases/tag/v0.14.0-rc1) adds custom executables and systemd services in Web and TUI; see the [release notes](docs/releases/0.14.0-rc1.md#english). It also ships [experimental Windows and macOS clients](docs/desktop.md).

| Install one package | Interfaces | Use case |
|---|---|---|
| `splittun-cli` | Daemon, CLI, TUI and Web | Servers and SSH sessions. No tray, graphical launcher, desktop recommendations or icon helper. |
| `splittun` | Daemon, CLI, TUI, Web and tray | Linux desktop with optional login launch and app groups. |

Both packages provide `/usr/bin/splittun`, `splittun-setup` and the same systemd units. They share the state format and cannot be installed together. Targets: Ubuntu 26.04 amd64 and arm64, Ubuntu 24.04 riscv64 (RV64GC, LP64D).

[Changelog](CHANGELOG.md) · [Operator guidance](SECURITY.md) · [Third-party notices](NOTICE.md)

## Quick start

Use a matching DEB and SHA256SUMS from the same build. For [Releases](https://github.com/General-Beck/splittun/releases), download both files. For per-architecture CI archives, rename the included `SHA256SUMS-ARCH` to `SHA256SUMS`. Choose `package=splittun` for the desktop edition instead. Check your OS, verify the checksum and read the simulated APT changes before installing.

```bash
package=splittun-cli
deb="./${package}_0.12.0-1_$(dpkg --print-architecture).deb"
grep -F "  ${deb#./}" SHA256SUMS | sha256sum -c -
apt -s install "$deb"
sudo apt install "$deb"
splittun about
```

Installing the package does not start SplitTun on a fresh system. On first activation, the following command creates a trusted operator by adding the named user to the splittun group and starts the socket and service. It can restore a previous policy. Keep an independent connection available on remote hosts.

```bash
sudo /usr/sbin/splittun-setup "$USER"
# Sign out and back in to refresh group membership.
splittun status
splittun networks
```

For an existing installation, [back up the state and follow the upgrade instructions](ports/INSTALL.md). Restart the daemon before using the 0.12 client. Do not apply a pending draft just to upgrade.

## Launch requirements

Desktop entry commands need installed application entries; launching through a cgroup needs a systemd user session, not the tray. To run an arbitrary command, use `splittun prepare NAME`, add its printed cgroup to an app rule, review and apply the draft, then use `splittun run NAME -- COMMAND`.

## Controls

- **CLI:** `splittun --help`, `splittun about --json`, `splittun config`, `splittun import examples/rules.json`, `splittun preview`, `splittun apply`, `splittun refresh`, `splittun disable`. Import replaces the shared draft. Adapt the example before using it.
- **Web (both editions):** `splittun web` prints a loopback URL containing an access key. Keep the full URL private. For remote use, forward the port over SSH. Open About from the header or tray.
- **TUI (both editions):** `splittun tui`. Press g to select applications, Space to mark, arrows to select the exit, n for direct networks, Esc to return and Enter to save. Press p on the main screen to preview, a to apply, F1 or ? for About.
- **Tray (desktop):** `splittun tray`, `splittun autostart on` and `splittun app-autostart on firefox.desktop`. Tray startup and automatic application launch are independent choices. Use off to undo either.
- **Language:** `splittun --lang en status`, `splittun --lang ru --help` or set `SPLITTUN_LANG=en` or `ru`. The default follows the locale, falling back to English. The Web interface has its own language selector.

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

## Policy and safety

The first enabled match wins. Network rules use IPv4 or IPv6 CIDR; domain rules resolve exact names to addresses and cannot distinguish sites sharing an address. App rules select a cgroup v2 path. A group can name up to twelve additional direct networks. Automatic networks follow connected prefixes, not default routes. Inactive VPNs, application-created scopes and external firewall rules can affect the result. This is not a system-wide kill switch.

SplitTun uses nftables table `inet splittun_managed`, rule priorities 8000–8127, route tables 42100–42227 and protocol 242. It checks the active policy approximately every 30 seconds. Stopping the daemon is not the same as disabling the policy. If `cleanup_pending` is true, resolve the problem and retry `splittun refresh` before removal. Read [operational guidance](SECURITY.md) and [installation and rollback notes](ports/INSTALL.md).

## Development

```bash
cargo build --release --locked --no-default-features  # CLI + daemon + TUI + Web
cargo build --release --locked                        # Desktop
bash build-deb.sh dist cli
bash build-deb.sh dist desktop
```

See [contributing](CONTRIBUTING.md) for tests, [cross builds](PORTS.md) for ARM64 and RISC-V, and [third-party notices](NOTICE.md).
