# Changelog

[Русский](CHANGELOG.ru.md)

## 0.14.0-rc1 (2027-01-01, prerelease)

- [Release candidate notes](docs/releases/0.14.0-rc1.md#english). Linux: add custom executables and systemd services from Web and TUI; new `splittun run-path`.
- Experimental Windows 11 x64 installer and macOS Apple Silicon package with an opt-in, per-application HTTPS proxy and a tray (menu bar) icon. No transparent routing. See [scope](docs/desktop.md).
- Source only: WFP callout driver lab and Network Extension prototype.

## 0.13.0-rc1 (2026-12-30, prerelease)

- [Release candidate notes](docs/releases/0.13.0-rc1.md#english): opt-in passive group monitoring, UTC observations, pause/resume and separate in-memory health history. No automatic switching on remote timeouts.
- Configure failback timers in Web and TUI (**m → F3**) in either edition. Saving preserves active clocks without applying a draft or enabling monitoring.
- The daemon checks bounds and rejects stale edits. Explicit daemon flags take precedence.

## 0.12.0

- Show active group exits, reasons and the last change separately from the draft. Use `splittun events --limit 20 --json`, Web group history or **h** in the TUI.
- Keep the latest 100 committed changes in daemon memory only. A restart resets history; the first observation is not a transition. No changes to routing precedence, fallback defaults or state format.
- Distinguish pending cgroups, policy blocks, lookup errors and routes found without contacting the destination. Use **t** on an app rule in the TUI.
- Extend isolated tests for repeated IPv4/IPv6 failover, silent peers and upgrade/rollback with distinct active and draft configurations. Log build provenance and artifact digests.

## 0.11.0

- Connection labels, optional group backup and explicit on-loss behavior. Existing groups retain blocking by default.
- Application route lookup in CLI and Web. Configure failover in TUI, Web and CLI.
- Recognize paired /1 routes and outbound ESP policies on XFRM devices. Add isolated guest labs.

## 0.10.0

- Both packages now include TUI and Web. The CLI edition still omits the tray and graphical dependencies.
- Added opt-in, device-bound HTTPS listeners, access-key sign-in, temporary certificates and custom PEM support. Loopback remains the default.
- GitHub Actions builds six packages. Version tags publish artifacts only after successful CI on that commit.

## 0.9.0

- Apache-2.0 for SplitTun. English and Russian CLI, daemon diagnostics, Web, tray, TUI and documentation. Use `--lang en` or `--lang ru`. Restart an older daemon after updating.
- Standalone splittun-cli packages for amd64, arm64 and riscv64. No tray, icon helper, GUI recommendations, Web UI or TUI in this edition.
- Fix P2.1: disallow all local IPv4 addresses as the gateway, including secondary addresses within the same prefix.
- Fix P2.2 and P2.5: block group launch when displayed draft and active assignments diverge. Render a successful save immediately and report catalog reload failures without showing stale rows.
- Fix P2.3 and P2.4: bound TUI selection after list changes, and retry failed systemd scope reloads on the next launch.
- Fix P3.1–P3.3: bounded parallel manual group launch, serialized tray startup and retry of transient icon rendering failures.

## 0.8.2

About in Web, tray and TUI; standalone CLI build metadata; initial GitHub checks.

## 0.8.1

Restore lost IPv4 and IPv6 selectors, bound RPC responses separately from requests and recover unfinished cleanup on restart.

## 0.8.0

Select direct networks by interface instead of entering fixed addresses. Keep host DNS behavior.
