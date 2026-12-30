# VPN compatibility in SplitTun

[Русский](vpn.ru.md) · [README](../README.md)

**SplitTun selects a route, not a VPN protocol.** The VPN client establishes the tunnel, authenticates the peer and manages reconnections. SplitTun reads the resulting Linux interfaces and routes. A device name by itself does not prove that traffic can reach its destination.

## Validation scope: 0.11.0 and the 0.12.0 candidate

The [main guest suite](../tests/kernel-vm.sh) verifies group failover, automatic return, direct subnets, gateway changes, recovery after link loss and marked route lookup. It uses AmneziaWG on the native test host and WireGuard in ARM64 and RISC-V guests. The [additional tunnel lab](../tests/tunnel-lab.sh) runs inside a disposable amd64 guest with independent local peers. It does not contact a public VPN service.

| Technology | Scope actually exercised |
|---|---|
| OpenVPN | Real 2.7 client and server, TUN, two IPv4 /1 routes, application-only routing, fallback on disconnect. |
| OpenConnect | Real client and ocserv, test certificates, routed corporate subnet and a separate control app. |
| Xray | Real Linux TUN inbound and a local [Freedom outbound](https://xtls.github.io/en/config/outbounds/freedom.html). No external proxy provider was tested. |
| IPsec | Linux ESP data plane, XFRM interfaces and temporary SAs. No IKE negotiation or strongSwan client test. |
| SSTP | [SoftEther lab](../tests/sstp-lab.sh): Stable 4.44 Build 9807 with sstpc and PPP/IPv4 in an isolated amd64 guest. Desktop 0.11.0 and both 0.12.0 editions passed. The HTTP handshake did not complete with 5.01 Build 9674. |

On XFRM devices the outbound guard checks the selected mark, outbound ESP tunnel policy, interface ID, nonzero request ID and peer. During the postrouting check it clears only SplitTun's mark bits for the matching pending transform. A missing or unrecognized policy does not grant a blanket exception. Keep ordinary transport routes to the VPN peer. The daemon does not create SAs or change the VPN client's policy.

## Choosing an interface

The examples below use illustrative names. Confirm the actual device and route coverage on your host. Application-level failover needs an internet exit. For private-only routes keep the default block mode.

| Client | What to select | What must be true |
|---|---|---|
| [OpenVPN](https://openvpn.net/community-docs/community-articles/openvpn-2-7-manual/) | Prefer a routed TUN such as `tun0`. | The destination must be reachable through routes on the device. A TAP bridge is not the same as a routed IP exit. Check whether the VPN has changed the default route for other apps. |
| [OpenConnect](https://www.infradead.org/openconnect/manual.html) | The tunnel device created by the client. Its name can be selected with `--interface`. | A corporate VPN may provide only internal routes. Select it for the intended subnets, not as a general internet exit unless it actually provides one. |
| [SSTP / sstpc](https://manpages.ubuntu.com/manpages/resolute/en/man8/sstpc.8.html) | The PPP interface managed by pppd, for example `ppp0`. | Verify point-to-point routes and the device name after each reconnect. A remote PPP peer is not necessarily a LAN gateway. |
| [Xray](https://xtls.github.io/en/config/inbounds/tun.html) | A configured TUN inbound with an assigned address and suitable Linux routes. | A SOCKS or HTTP listener alone is not an interface. Avoid conflicting automatic route management. Verify the Xray transport still uses its intended underlying connection. |
| [IPsec / strongSwan](https://docs.strongswan.org/docs/latest/features/routeBasedVpn.html) | A route-based XFRM interface, or VTI where appropriate. | Routes, policies, interface IDs and traffic selectors must agree. A policy-only IPsec association does not give SplitTun a separate exit device. Verify IPv4 and IPv6 separately. |

An exit with only internal routes is still useful. For example, use an internal destination rule rather than routing an entire application through a corporate VPN that has no internet route. Marking a network for direct access changes its path; it is not an application allowlist.

## Check before applying

1. Connect the VPN separately. Keep an independent management connection if working remotely. Inspect the devices and route tables without changing them:

   ```bash
   splittun status
   splittun networks
   ip -br address
   ip -4 route show table all
   ip -6 route show table all
   ```

2. Choose a device that covers the intended destinations. SplitTun uses supported unicast routes. It does not turn a SOCKS port, an IPsec policy or an empty TUN into a default route. The direct-network list deliberately excludes default routes, individual host routes and IPv6 link-local prefixes.
3. Save a draft and run `splittun preview`. Check the expected prefixes, primary exit and warnings. Do not activate a plan with missing routes or an unexpected default.
4. In a disposable test environment, verify the selected app, an unrelated app, local destinations, DNS, tunnel loss and reconnect. Check that the VPN transport itself stays outside the selected path. Record the client and kernel versions before declaring support.

## Read the daemon's observations (0.13 development builds)

Use `splittun health` or `splittun health --json` in either edition. This is a read-only report, separate from `status` and exit events. Reading it does not initiate a check. If a previous daemon does not recognize the request, update and restart that service.

Monitoring is **off by default** and always off in demo mode. The optional daemon argument `--monitor-routes` enables local checks for groups with enabled assignments in the active policy. The daemon still requires its usual socket activation. The packaged service does not enable this option. Ordinary builds contain no active health probes.

One worker checks the installed policy, local route selection and application readiness five seconds after each round. A local route (`route_present`) is not evidence of remote connectivity: the reachability state remains `unknown`. The report distinguishes a blocked exit (`no_route`), an unchecked system exit, a waiting app and an unavailable check. An error does not count as two silent endpoints. Monitoring never selects an exit, updates DNS, writes events or changes policy.

Each row identifies the group, configured primary interface and selected exit. It shows the latest observation, threshold state, consecutive failures and successes, UTC check and last full success times, and age in seconds. Missing timestamps are `null`. Pending or stale rows have `fresh: false`; after 20 seconds without a completed check the state becomes `unknown` and streaks expire. The last observation remains historical. The daemon keeps only the latest sample per assigned group in memory. Applying a policy, changing the path, disabling or restarting invalidates prior results; saving a draft does not.

### Health history and pause

`splittun health-events` reads a separate in-memory journal of up to 100 health changes across all groups. It is not the exit log returned by `splittun events`. Each entry includes a sequence number, UTC timestamp, group and previous and new conditions. Newest entries come first. Filter with `--group Full`, use `--limit 1` for the latest change or `--json` for automation. Pages contain at most 20 entries. Pass the lowest returned sequence to `--before` for the next page. Restarting the daemon clears history and resets numbering.

The first reading establishes a baseline. Repeated results do not add entries. A gap of at least 20 seconds, an explicit policy apply or resumption after a pause starts a new baseline without inventing a transition. An automatic path change clears the current assessment and counters; the journal can still compare the next observation with a fresh previous one. Passive conditions describe the local route, application readiness or a check error. In the VM lab, response assessments change only after their thresholds. The journal never switches exits.

In `--monitor-routes` mode, `splittun group-monitor Full off` immediately pauses observations for the active assignment. `splittun group-monitor Full on` resumes from a pending first check. These commands do not enable global monitoring and are unavailable in demo and lab modes. In the TUI use **m → h** for the selected group's history or **m → F2 → Enter** to change the setting. In Web use the health history and pause buttons on the card. Reading the report does not write preferences.

Pauses are keyed by group name in the optional `paused_groups` field of the daemon state file, outside the routing rules and draft. Applying a configuration that no longer contains a group removes its pause. A rename creates a new group. Exporting rules does not copy preferences. Version 0.12.0 can read this file but drops the unfamiliar field on its next write. Check pauses after a downgrade and re-upgrade.

### Primary route stabilization

Only groups already on an explicitly configured backup interface are affected. Both daemon options accept integer seconds from 0 to 3600. Zero disables that condition. The settings are global but timers are independent for each group.

- `--failback-delay 30`: wait at least 30 seconds from successful installation of the backup.
- `--primary-stable 15`: require at least 15 seconds from the first observation of the recovered primary. A new loss resets only this clock. A failed reconciliation or a sampling gap over 11 seconds breaks continuity.

Both conditions must hold. If the primary returns after 5 seconds, the earliest return in this example is 30 seconds from failover. If it returns after 25 seconds, it is 40 seconds. The clocks are monotonic. Switching occurs on the next successful reconciliation, normally at roughly five-second intervals. Loss between observations may go undetected. This measures the group's local route, not website availability or separate stability for each IP family.

Loss of the primary is not delayed. If the backup fails during a hold, the next successful reconciliation uses a usable primary or blocks external traffic when neither qualifies. Direct networks keep their priority. Block and System modes are never held. A backup could be outside the VPN: only select an interface the group is permitted to use.

In 0.13.0-rc1 use **App groups → Failback timers** in Web or **m → F3** in the TUI. In the TUI switch fields with **Tab**, then press **Enter** to review and again to save. Monitoring may remain off. Reducing thresholds can allow a return at the very next route check. Changes preserve elapsed times and never apply the draft.

The optional `failback_timers` state field is separate from routing rules. Saving 0/0 removes it. Reading `failback_settings` returns `timers` and `locked`. Writing `set_failback` requires the observed pair `expected` and the new pair `timers`, each containing `failback_delay` and `primary_stable`. Reopen the form if another client changed the pair. After a timeout, read back the values before retrying. Older daemons may drop this field on write.

Passing either startup flag explicitly, even with zero, overrides the stored pair. The omitted value defaults to zero. Both fields become read-only and the stored pair is preserved. Example systemd drop-in: inspect `systemctl cat splittun.service` first and keep the actual binary path and any existing options you need. Do not run a second daemon by hand.

```ini
[Service]
ExecStart=
ExecStart=/usr/bin/splittun daemon --failback-delay 30 --primary-stable 15
```

Restarting the service, disabling policy or replacing the route pair resets the clocks. On startup the daemon selects an exit from current routes. Reapplying the same pair and gateways does not bypass a hold. Preview cannot advance the clocks. Removing both flags and restarting restores the stored pair, or 0/0 if absent.

While waiting, `splittun status` reports `failback_pending` and the remaining seconds in `failback.<group>.delay_left` and `stable_left`. These are not a promised switching time. When both reach zero the next reconciliation is still required. Use `splittun connections`, **h** on the TUI main screen or a refreshed Web card. With the independent `--monitor-routes` option, `splittun health`, Web and the selected group in **m** also show remaining times. Pausing observations does not disable protection. Exit history records only committed changes.

Run the separate isolated guest with `FAILBACK_LAB=1 bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"`. Never run `tests/failback-lab.sh` on the host. Two guest-only host routes allow an initial lookup before packet marking after removing the backup default. They do not qualify the backup. This also tests blocking while unmarked connections still have a path.

## Running the labs

Run from the repository on Ubuntu amd64. Use QEMU, an Ubuntu kernel DEB with matching modules, GCC, OpenVPN and OpenSSL. Set `KERNEL_DEB` to the kernel package. `XRAY_BIN` is a verified static Xray executable. `OC_ROOT` and `SSTP_ROOT` are directories of extracted Ubuntu packages and their dependencies. Never run guest-side scripts directly.

```bash
bin=target/package-desktop/release/splittun
TUNNEL_LAB=1 bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
TUNNEL_LAB=1 XRAY_BIN=/path/to/xray OC_ROOT=/path/to/oc-root bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
```

For OpenConnect extract `openconnect`, `ocserv`, `libopenconnect5` and missing libraries. These dependencies are not required for a normal SplitTun installation.

### Optional reachability experiment (amd64 guest only)

This is a test harness, not a SplitTun option. It is off by default. Use the 0.12.0 binary extracted from the DEB, a matching kernel package and modules, QEMU, and the same WireGuard or AmneziaWG tools as the main guest. Run this separately from the other labs:

```bash
mkdir -p target
HEALTH_LAB=1 bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
```

[The guest script](../tests/health-lab.sh) compares a synthetic veth path with a kernel tunnel. The only probe targets are two addresses on the same isolated HTTP peer, `198.51.100.12:8088` and `198.51.100.13:8088`. These are not independent providers. The guest has no external NIC. It runs curl inside the selected application cgroup, explicitly binds the device and checks the response body. A test-only output-interface rule gives bound sockets their initial route to those two addresses before marking. A separate unbound application request checks the actual SplitTun path.

- **No route:** the guest removes the synthetic IPv4 default and refreshes policy. The observer skips HTTP when lookup fails. A separate selected request must be blocked until the test restores the route.
- **One endpoint silent:** the other still replies, so the observer resets both streaks. Three consecutive rounds with both endpoints silent and routes present make reachability unconfirmed. This does not establish a VPN failure. Two consecutive rounds with both replies restore the responding state.
- **Silent tunnel transport:** with both HTTP endpoints restored, the kernel tunnel peer drops only incoming UDP to its tunnel port. The route stays installed. Outer drops increase while decrypted SYNs stop. The observer cannot distinguish this from both endpoints timing out: the same three-failure and two-success thresholds apply. Only the test harness uses the counters to verify the cause.
- **Isolation:** no probe SYN may reach LAN. The test checks status during a pending request, the direct LAN exception, unchanged system defaults and saved policy, and an empty exit history. Observations never change routing. Success ends with `SPLITTUN_VM_OK`.

The ordinary suite tests reconnect separately. It first pauses the guest daemon and confirms blocking before an explicit refresh. It then repeats the reconnect with normal periodic reconciliation. Only the VPN may answer the selected request; the control must still use LAN.

### Replay a saved health log offline

Both editions in this source tree can analyze a saved [guest log](../tests/health-lab.sh) via stdin. This is a historical report, not live VPN status. It sends no packets, contacts no daemon and changes no routes or policies.

```bash
splittun health-replay < health.log
splittun health-replay --json < health.log
```

Each interface starts at `unknown` and counts its own rounds from 1. Two consecutive `both_replied` rounds set `responding`; three consecutive `both_silent` rounds set `unconfirmed`. A single reply (`one_silent`) resets both streaks without changing the threshold state. A missing route (`no_route`) clears both streaks and resets the state to `unknown`. For example, after two full successes and one silent round, the state is still `responding` but the last observation is `both_silent`. Silence alone does not establish a VPN failure.

The language-independent JSON report uses `mode: "offline_replay"` and an `interfaces` map. Each entry lists the threshold state, last observation, streaks, transitions and the last round with two replies (`last_full_success_round`, or `null` if none). A route loss does not erase this history. Round numbers are not timestamps.

Use the original serial log (LF or CRLF) or lines such as `HEALTH vpn0: both_replied`. The parser checks the format of the lab's optional counter and verdict fields but recomputes all results from observations. It ignores other serial output and rejects malformed `HEALTH ` records, logs with no records, input over 1 MiB or more than 64 distinct interfaces.

### Optional daemon experiment (isolated amd64 guest only)

This is separate from `HEALTH_LAB`. Build a dedicated test binary and use the QEMU launcher above. Never start `--monitor-lab` or run guest scripts directly on a host or physical board. Do not combine this run with another lab or an upgrade.

```bash
cargo build --locked --release --features health-lab
DAEMON_HEALTH_LAB=1 bash tests/qemu-ubuntu.sh target/release/splittun "$KERNEL_DEB"
cargo build --locked --release --no-default-features --features health-lab
DAEMON_HEALTH_LAB=1 bash tests/qemu-ubuntu.sh target/release/splittun "$KERNEL_DEB"
```

The [guest scenario](../tests/daemon-health-lab.sh) starts with monitoring off and then verifies passive routing with zero probe SYNs. Only the special build accepts `--monitor-lab`. It also requires the guest marker, test environment and exact guest state path. The only eligible assignment is `/app@demo.service` in `Lab-vpn0` or `Lab-awg0` on its matching primary device. Both marked application paths must agree with the kernel before the worker binds sockets to that device. The guest-only output-interface rule supplies the initial route for the bound sockets. These are daemon sockets, not application traffic.

Each round checks only `198.51.100.12:8088` and `198.51.100.13:8088` on the same isolated peer. It requires HTTP 200 and the expected `vpn` body, allows at most 4 KiB per response and uses a two-second deadline per address. The worker waits a second between rounds. Only connection timeouts count as silence. Thresholds match offline replay; even repeated timeouts cannot identify the cause. The guest checks receiver counters, draft isolation, responsiveness during a timeout, recovery and cessation of probes after disable. No public VPN service is tested.

### SSTP: verified amd64 setup

Extract `sstp-client` and `libsstp-api-0` (tested with 1.0.20-1build2) under `SSTP_ROOT`. The plugin directory must match the host's pppd version (tested with 2.5.2). Obtain the official [SoftEther Stable 4.44 Build 9807 archive](https://github.com/SoftEtherVPN/SoftEtherVPN_Stable/releases/tag/v4.44-9807-rtm) for Linux x64. Pass the path explicitly. Do not run the installer or server on the host.

```bash
archive=softether-vpnserver-v4.44-9807-rtm-2025.04.16-linux-x64-64bit.tar.gz
SSTP_ROOT=/path/to/sstp-root SSTP_STABLE_TGZ="/path/to/$archive" \
  bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
```

The launcher checks the archive against a pinned SHA-256, links the supplied objects with GCC and copies the server into the disposable initramfs. The guest has no external NIC. It creates a certificate for lab.test and verifies the trust chain and hostname. Then pppd starts sstpc on a PTY with `--nolaunchpppd`. The test requires two CONNECT ACKs, an IPv4 address on ppp0, actual HTTP responses over the VPN, automatic fallback to the explicitly selected backup and automatic return. The control app stays on LAN and the system default route does not change. On 0.12.0 the test also checks two exit events. Success ends with `SPLITTUN_VM_OK`.

For comparison only, omit `SSTP_STABLE_TGZ` and also extract `softether-common`, `softether-vpncmd` and `softether-vpnserver` under `SSTP_ROOT`. With 5.01 Build 9674, TLS verification passed but the SSTP HTTP handshake did not complete. This is a negative result, not a passing test. Do not disable certificate verification. This test does not cover other server versions, IPv6 over SSTP or external providers.
