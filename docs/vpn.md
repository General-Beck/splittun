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

## Running the labs

Run from the repository on Ubuntu amd64. Use QEMU, an Ubuntu kernel DEB with matching modules, GCC, OpenVPN and OpenSSL. Set `KERNEL_DEB` to the kernel package. `XRAY_BIN` is a verified static Xray executable. `OC_ROOT` and `SSTP_ROOT` are directories of extracted Ubuntu packages and their dependencies. Never run guest-side scripts directly.

```bash
bin=target/package-desktop/release/splittun
TUNNEL_LAB=1 bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
TUNNEL_LAB=1 XRAY_BIN=/path/to/xray OC_ROOT=/path/to/oc-root bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
```

For OpenConnect extract `openconnect`, `ocserv`, `libopenconnect5` and missing libraries. These dependencies are not required for a normal SplitTun installation.

### SSTP: verified amd64 setup

Extract `sstp-client` and `libsstp-api-0` (tested with 1.0.20-1build2) under `SSTP_ROOT`. The plugin directory must match the host's pppd version (tested with 2.5.2). Obtain the official [SoftEther Stable 4.44 Build 9807 archive](https://github.com/SoftEtherVPN/SoftEtherVPN_Stable/releases/tag/v4.44-9807-rtm) for Linux x64. Pass the path explicitly. Do not run the installer or server on the host.

```bash
archive=softether-vpnserver-v4.44-9807-rtm-2025.04.16-linux-x64-64bit.tar.gz
SSTP_ROOT=/path/to/sstp-root SSTP_STABLE_TGZ="/path/to/$archive" \
  bash tests/qemu-ubuntu.sh "$bin" "$KERNEL_DEB"
```

The launcher checks the archive against a pinned SHA-256, links the supplied objects with GCC and copies the server into the disposable initramfs. The guest has no external NIC. It creates a certificate for lab.test and verifies the trust chain and hostname. Then pppd starts sstpc on a PTY with `--nolaunchpppd`. The test requires two CONNECT ACKs, an IPv4 address on ppp0, actual HTTP responses over the VPN, automatic fallback to the explicitly selected backup and automatic return. The control app stays on LAN and the system default route does not change. On 0.12.0 the test also checks two exit events. Success ends with `SPLITTUN_VM_OK`.

For comparison only, omit `SSTP_STABLE_TGZ` and also extract `softether-common`, `softether-vpncmd` and `softether-vpnserver` under `SSTP_ROOT`. With 5.01 Build 9674, TLS verification passed but the SSTP HTTP handshake did not complete. This is a negative result, not a passing test. Do not disable certificate verification. This test does not cover other server versions, IPv6 over SSTP or external providers.
