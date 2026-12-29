<img src="desktop/splittun.svg" width="64" height="64" alt="">

# SplitTun

[Русский](README.ru.md) · [Installation](ports/INSTALL.md) · [Builds](PORTS.md) · [Changelog](CHANGELOG.md) · [Apache-2.0](LICENSE)

Route an application's internet traffic through a VPN while keeping your home LAN and ZeroTier network directly accessible. Other applications keep using the system routes. Assign a profile to a group, select interfaces rather than IP addresses, and preview the policy before applying it.

SplitTun is a Rust daemon for Linux with two alternative packages. It uses existing interfaces and the system resolver. It does not install a VPN, replace DNS, or turn off a browser's own DNS over HTTPS.

| Install one package | Interfaces | Use case |
|---|---|---|
| `splittun-cli` | Daemon, CLI, TUI and Web | Servers and SSH sessions. No tray, graphical launcher, desktop recommendations or icon helper. |
| `splittun` | Daemon, CLI, TUI, Web and tray | Linux desktop with optional login launch and app groups. |

Both packages provide `/usr/bin/splittun`, `splittun-setup` and the same systemd units. They share the state format and cannot be installed together. Targets: Ubuntu 26.04 amd64 and arm64, Ubuntu 24.04 riscv64 (RV64GC, LP64D).

## Quick start

Download the matching DEB and SHA256SUMS from [Releases](https://github.com/General-Beck/splittun/releases). Choose `package=splittun` for the desktop edition instead. Check your OS, verify the checksum and read the simulated APT changes before installing.

```bash
package=splittun-cli
deb="./${package}_0.10.0-1_$(dpkg --print-architecture).deb"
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

For an existing installation, [back up the state and follow the upgrade instructions](ports/INSTALL.md). Restart the daemon before using the 0.10 client. Do not apply a pending draft just to upgrade.

## Example: an app group

Use actual interface names and desktop IDs from your computer. This example uses awg0 as the main exit, and eth0 and zt0 for their directly connected networks. Other destinations still go through awg0.

```bash
splittun apps
splittun group-save Work awg0 --allow eth0 --allow zt0
splittun group-add Work firefox.desktop
splittun preview
# Only after reviewing the plan:
splittun apply
splittun group-run Work
splittun profile firefox.desktop
```

Close unmanaged application instances before launching them through SplitTun. Existing processes are not moved retroactively. Desktop entry commands need installed application entries; launching through a cgroup needs a systemd user session, not the tray. To run an arbitrary command, use `splittun prepare NAME`, add its printed cgroup to an app rule, review and apply the draft, then use `splittun run NAME -- COMMAND`.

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
