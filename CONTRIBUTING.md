# Contributing to SplitTun

[Русский](CONTRIBUTING.ru.md)

Use Linux, stable Rust (1.88 or newer), Cargo, rustfmt, Clippy, GCC, jq, curl, openssl, iproute2, nftables, util-linux, dpkg-dev, Node.js and npm. Packaging also uses desktop-file-utils. Demo tests need one active interface other than lo. Run tests as a normal user.

The TUI monitor test uses Python 3.11 or newer (standard library only) to drive a pseudoterminal and a private Unix socket. Python is not required to run SplitTun.

```bash
npm install --prefix target/ui --no-save --ignore-scripts jsdom@26.1.0
bash tests/check.sh
```

The suite checks formatting, both Cargo configurations, CLI localization, Rust tests, demo communication and Web UI behavior. Real systemd user session tests are opt-in. Do not run guest scripts directly. Real networking tests belong in disposable VMs only; see [PORTS.md](PORTS.md).

Add tests for success, failure and recovery for routing changes. Test divergent draft and active states for UI changes. Keep both English and Russian messages synchronized. Do not include actual host details, secrets, local credentials or built packages. Contributions are under [Apache-2.0](LICENSE).

## GitHub Actions

SplitTun CI checks both editions on pushes and pull requests and retains packages for 14 days. After successful CI on main for the exact commit, a manual SplitTun CD run on main only verifies and bundles the artifacts. To rehearse offline, put the three CI downloads under `inbox/{amd64,arm64,riscv64}` and run `bash ports/release-bundle.sh inbox target/rehearsal` with a fresh output path.

Publication requires an exact version tag push, matching Cargo and Debian versions, a changelog distribution other than `UNRELEASED`, and bilingual notes in `docs/releases/<Cargo version>.md`. Stable tags are `vX.Y.Z`. A Debian version such as `0.13.0~rc1-1` maps to `v0.13.0-rc1`, a prerelease that must not replace Latest. Development versions are rejected. Do not push any tag during preparation.
