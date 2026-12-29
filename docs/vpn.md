# VPN compatibility in SplitTun

[Русский](vpn.ru.md) · [README](../README.md)

**SplitTun selects a route, not a VPN protocol.** The VPN client establishes the tunnel, authenticates the peer and manages reconnections. SplitTun reads the resulting Linux interfaces and routes. A device name by itself does not prove that traffic can reach its destination.

## What we can verify

The 0.10.0 guest tests used real kernel tunnels: AmneziaWG in the amd64 test environment, WireGuard in ARM64 and RISC-V guests. These tests cover selected traffic, direct networks and tunnel loss. They do not establish compatibility with every client or provider. See the [guest scenarios](../tests/kernel-vm.sh), [route selection](../src/engine.rs) and [kernel tunnel handling](../src/tunnel.rs).

## Other clients to evaluate

The five integrations below are **candidates, not certified configurations**. Names are examples. Confirm the actual interface and routes on your host.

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

**Evaluation order:** start with routed OpenVPN and OpenConnect, then PPP reconnects and Xray TUN. Test route-based IPsec separately with its own policy and selector fixtures. Native client management, proxy translation and IPsec policy creation are outside this release.
