# SplitTun for Windows 11 x64

Version 0.13.0-win.preview.2 is an unsigned, portable Rust console application based on [SplitTun 392fc89](https://github.com/General-Beck/splittun/commit/392fc89c259db69c2b5fdaa74d196a1397030309). This is a Windows preview, not a feature-equivalent build of the Linux daemon. Test active sessions only inside an isolated, disposable Windows 11 VM with a snapshot and local console.

## Local Web profile editor

1. Extract the archive. Run `.\splittun-win.exe --lang en web` in a non-elevated terminal, or select 6 in the interactive menu. The browser opens automatically. If needed, paste the complete private URL from the console, including its fragment. Keep the console open.
2. Select one active adapter. Refresh after changes. Offline adapters cannot be selected. The editor tracks the interface by GUID and does not substitute a different adapter.
3. Search by name or path and select up to 16 EXEs. The list combines visible desktop windows and registered App Paths. Protected or packaged apps may be missing. Use Add EXE, then Browse or paste the absolute path to a local executable, not a shortcut.
4. Optional IPv4 network entries are system-wide. Leave networks empty for an EXE-only guard. Select Review profile and download the validated JSON. Open JSON imports existing Windows profiles. Drafts are not saved automatically.
5. Press Enter in the console to stop Web. Use menu item 3 to preview the downloaded file. Starting a session remains a separate console operation with explicit confirmation.

The editor binds only to 127.0.0.1 on a random port, with a new key per run. Reloading requires the original console link because the URL fragment is removed after opening. Do not share this link or profiles containing private paths. Static files are embedded in the executable; there is no external dependency, remote listener, browser-based activation or application launcher.

## Read-only first run

Extract the entire ZIP. Double-click splittun-win.exe and select L for English. No elevation is required to explore the menu. Option 5 is an offline example. Option 1 lists Windows interfaces. Choose 2 to create a new JSON profile and 3 to check it against this computer. Use an existing active adapter; SplitTun does not install a VPN.

```powershell
.\splittun-win.exe --lang en demo
.\splittun-win.exe --lang en list --json
.\splittun-win.exe --lang en check example.json
.\splittun-win.exe --lang en new lab.json
.\splittun-win.exe --lang en preview lab.json
```

The example GUID and executable are placeholders. The example is for offline validation only. The optional verify.ps1 script checks hashes and reads the adapter list without starting a session. If scripts are restricted, do not change execution policy. Run the read-only commands above instead.

## Scope of each setting

- **Applications:** a temporary Windows Filtering Platform session blocks new outbound IPv4 and IPv6 connections with a different next-hop interface for the specified EXE paths. It does not force Windows to route traffic to a VPN. All users running the same EXE may be affected, including local connections. Existing connections, separately named child processes, system DNS and proxy services are not covered reliably. Close target applications before activation and before ending a session.
- **Networks:** private IPv4 destinations /16 through /32 use a system-wide route via the selected adapter and next hop. Routes affect all applications, even when the profile also contains EXE paths. Metric 427, requested lifetime 600 seconds. Use 0.0.0.0 only for an on-link destination, not to auto-detect a gateway. A supplied gateway must be directly connected. Conflicting routes are rejected.
- **Limits:** at most 16 local EXE paths on fixed drives, no reparse points, and 16 non-overlapping prefixes. Enter no EXE paths for routes only, or leave the network list empty for an application guard only. Never include management or VPN endpoint addresses.

## Temporary lab session

In an isolated VM, start an elevated terminal and run `.\splittun-win.exe --lang en session lab.json`. Review the adapter, EXE paths and routes. Press Enter to cancel or type the exact APPLY confirmation. Start the target app as a regular user only after activation succeeds. Close it before pressing Ctrl+C in SplitTun. A normal shutdown attempts to remove only matching routes created in this session. If a cleanup warning appears, inspect Get-NetRoute -AddressFamily IPv4 instead of clearing the route table.

If the program terminates unexpectedly, WFP protections end and routes may remain until expiry. System routes can resume after expiry. The application guard is independent and normally remains until Ctrl+C. This preview is not a persistent kill switch. It does not edit DNS, the default route or startup settings. No remote Web server, tray, service, automatic failover, domain policies or Linux profile import is included.

## Build and references

The source archive contains windows/ and the shared src/i18n.rs. On a Windows machine with the x64 MSVC Rust toolchain, Visual Studio C++ tools, Clippy and rustfmt, see windows/build.ps1. The supplied executable was cross-compiled for x86_64-pc-windows-gnu. Native Windows networking is not validated by Wine tests.

Microsoft documentation: [filter conditions](https://learn.microsoft.com/en-us/windows/win32/fwp/filtering-conditions-available-at-each-filtering-layer), [next-hop interface](https://learn.microsoft.com/en-us/windows/win32/fwp/filtering-condition-identifiers-), [dynamic WFP session](https://learn.microsoft.com/en-us/windows/win32/api/fwpmu/nf-fwpmu-fwpmengineopen0), [route API](https://learn.microsoft.com/en-us/windows/desktop/api/netioapi/nf-netioapi-createipforwardentry2) and [route lifetime](https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-mib_ipforward_row2).
