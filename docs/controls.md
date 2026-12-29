# SplitTun 0.10.0: security controls and evidence

[Русский](controls.ru.md) · [Operator guidance](../SECURITY.md) · [Source revision](https://github.com/General-Beck/splittun/commit/539c9a2c37ec4c1911836a1831e3fde9721774d3)

This is a mapping of intended controls to implementation and existing functional tests. It is not a vulnerability assessment, a penetration test or a guarantee about a live machine. The baseline is the 0.10.0 source revision, not an older installed package.

## Who can change routing?

- **Local operators.** The [systemd socket](../systemd/splittun.socket) uses `root:splittun`, mode `0660`. Treat group membership as permission to change outgoing routing for the whole host.
- **Daemon.** The [service unit](../systemd/splittun.service) limits the main process to `CAP_NET_ADMIN`, enables `NoNewPrivileges` and `ProtectSystem=strict`, and sets private state and runtime directories to `0700`. The optional ZeroTier preparation step is separate from the main process. These are shipped settings, not an inspection of local systemd overrides.
- **Web operators.** The Web process runs as a regular user. A key grants routing control and access to configured application launches in that user's context. Use only trusted operators, a restricted network and a firewall. This is not a read-only dashboard.

## What was checked?

| Control | Implementation | Evidence and scope |
|---|---|---|
| Explicit remote access | [Web server](../src/web.rs), [device binding and TLS](../src/web_net.rs) | Default HTTP listens on loopback. Network mode uses HTTPS, selected addresses and devices. [HTTPS tests](../tests/https.sh) exercise certificate selection, key-file permissions, Host, Origin and access keys. [Guest tests](../tests/kernel-vm.sh) cover remote IPv4 and IPv6 via the selected interface in the native VM. |
| Operator intent | [Daemon](../src/service.rs), [Web](../web/app.js) | Save and apply require the current revision. [Demo tests](../tests/demo.sh) distinguish draft and active policy. [UI tests](../ports/profile.cjs) cover group launch and catalog refresh. |
| Bounded state and IPC | [Model](../src/model.rs), [state and IPC](../src/service.rs) | Request limit 256 KiB, reply limit 2 MiB, state file limit 1 MiB. Persistence uses a temporary file, sync and rename. [Large-status test](../ports/status-limit.sh) covers a reply above 256 KiB. |
| Routing and recovery | [Engine](../src/engine.rs), [cleanup](../src/service.rs), [package guard](../debian/prerm) | [Drift tests](../ports/drift.sh) exercise missing selectors, interrupted cleanup and restart. [Package tests](../tests/deb-guest.sh) cover removal while cleanup is pending. No claim of a host-wide kill switch. |
| Delivery | [CI](../.github/workflows/ci.yml), [CD](../.github/workflows/release.yml) | The [baseline CI run](https://github.com/General-Beck/splittun/actions/runs/52578181063) passed tests and all three build jobs. The [manual CD run](https://github.com/General-Beck/splittun/actions/runs/52578945697) verified the artifacts without publishing. Checksums check file integrity, not independent publisher identity. |

## Operational checklist

1. Keep a second management path. Grant access only to trusted users. Do not expose the UI to the public Internet.
2. For remote use, prefer a trusted certificate. For an ephemeral certificate, compare its SHA-256 fingerprint over a trusted channel before entering the key. Do not send key-bearing URLs, credentials or raw state to issue trackers.
3. Inspect `splittun status` and `splittun preview` before applying. A change applies the shared draft, not only the last edit. Check app profiles and local reachability afterwards.
4. Before removal, ensure returning to system routes is safe. Run `splittun disable` and verify `active: null` and `cleanup_pending: false`. Stopping the service alone is not a rollback.

The source check reused existing test evidence. It did not inspect the live firewall, host access permissions, local trust store, external VPN services or a real graphical login session.
