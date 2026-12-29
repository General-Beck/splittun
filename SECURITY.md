# Operating SplitTun safely

[Русский](SECURITY.ru.md)

Membership in the splittun group grants control of host-wide outgoing traffic. Grant it only to trusted operators. By default Web listens on loopback. Prefer SSH forwarding or use [HTTPS on selected trusted interfaces](ports/INSTALL.md) and restrict ingress with your firewall. Check the temporary certificate fingerprint over a trusted channel before entering a key. Never share a Web URL containing a key or login code, state.json, browser profiles, raw logs or complete routing dumps.

For reproducible bugs, include `splittun about`, Ubuntu version, interface type, expected and actual behavior. Use synthetic addresses and a standalone example. Do not report confidential issues in public tickets. Contact a maintainer privately or use GitHub Private Vulnerability Reporting if enabled.

Before removing the package, ensure that reverting to system routes will not break the only SSH path. Run `splittun disable` and verify that `active` is null and `cleanup_pending` is false. Stopping the daemon alone does not remove the active policy.
