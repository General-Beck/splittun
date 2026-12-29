# Contributing to SplitTun

[Русский](CONTRIBUTING.ru.md)

Use Linux, stable Rust (1.88 or newer), Cargo, rustfmt, Clippy, GCC, jq, curl, openssl, iproute2, nftables, util-linux, dpkg-dev, Node.js and npm. Packaging also uses desktop-file-utils. Demo tests need one active interface other than lo. Run tests as a normal user.

```bash
npm install --prefix target/ui --no-save --ignore-scripts jsdom@26.1.0
bash tests/check.sh
```

The suite checks formatting, both Cargo configurations, CLI localization, Rust tests, demo communication and Web UI behavior. Real systemd user session tests are opt-in. Do not run guest scripts directly. Real networking tests belong in disposable VMs only; see [PORTS.md](PORTS.md).

Add tests for success, failure and recovery for routing changes. Test divergent draft and active states for UI changes. Keep both English and Russian messages synchronized. Do not include actual host details, secrets, local credentials or built packages. Contributions are under [Apache-2.0](LICENSE).

## GitHub Actions

SplitTun CI checks both editions on pushes and pull requests and retains the packages for 14 days. After success on main, run SplitTun CD manually to verify and bundle the release without publishing it. Pushing a vX.Y.Z tag matching debian/changelog publishes the verified binaries without rebuilding them. A successful main CI run for that commit must already exist.
