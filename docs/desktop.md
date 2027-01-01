# SplitTun for Windows 11 and macOS (experimental)

[Русский](desktop.ru.md) · [Linux installation](../ports/INSTALL.md)

The Windows and macOS clients ship with 0.14.0-rc1 as experimental builds. They are **not** equivalent to the Linux daemon. They have not yet been network-tested on real Windows 11 or macOS systems. Try them in a disposable VM with a snapshot and a local console.

| | Windows 11 x64 | macOS 13+ (Apple Silicon) |
|---|---|---|
| Installer | `SplitTun-0.14.0-rc1-windows-x64-setup.exe` | `SplitTun-0.14.0-rc1-macos-arm64.pkg` |
| Signature | None | App is ad hoc signed, package unsigned, not notarized |
| Apps and custom paths | Yes | Yes |
| Services | Running services with their own process | Current-user services by executable path |
| HTTPS through a chosen adapter | Only clients set to use the local proxy | Only clients set to use the local proxy |
| Transparent TCP/UDP routing | No | No |

## Tray

Windows adds a notification area icon (`splittun-win.exe tray`, the **SplitTun** Start menu entry) that opens the Web editor or the console. Sessions run in their own console windows, so removing the icon does not stop them. There is no autostart.

macOS adds a menu bar item with the session state, Open, Stop, language and Quit. Closing the window keeps the session running. **Quit** stops it.

## HTTPS mode

SplitTun listens on 127.0.0.1 only. Set the shown proxy address in the selected application or service, never system-wide. It accepts CONNECT to public IPv4 addresses on port 443, checks which process connected and binds the outgoing connection to the chosen adapter. UDP, QUIC, IPv6 and programs that ignore the proxy are not covered. It is not a leak guard. To undo, stop the session and remove the proxy setting from the client.

Windows also keeps a separate WFP mode that blocks selected executables from using other adapters and can add temporary routes for all applications. It does not redirect traffic. See the [Windows guide](../windows/README.en.md).

## Install and remove

Compare the file with `SHA256SUMS` first. A checksum confirms integrity, not the publisher. Do not disable SmartScreen or Gatekeeper globally.

- Windows: the installer works per user, without administrator rights, and installs no driver, service or autostart entry. Remove it from Installed apps.
- macOS: the package places `SplitTun.app` in `/Applications`. Quit the app, then delete it to remove.

## Research components

The source tree contains a WFP callout driver lab (`windows/wfp/`) and a Network Extension prototype (`macos/extension/`). Neither is part of the installers, signed or loaded on a real system. Do not deploy them.
