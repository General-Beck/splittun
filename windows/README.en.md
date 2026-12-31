# SplitTun for Windows 11 x64

Preview 5 adds option 8 or `splittun-win.exe diagnose Lab.json 192.0.2.10`. It checks the profile and WFP app IDs and compares the default and adapter-constrained Windows route lookups, including source address, prefix and next hop. The example uses a documentation address. No DNS lookup, packet transmission, filter, driver or route changes. This does not establish reachability or provide transparent redirection.

Version 0.14.0-win.preview.5 is an unsigned, portable Rust console application based on [SplitTun 392fc89](https://github.com/General-Beck/splittun/commit/392fc89c259db69c2b5fdaa74d196a1397030309). This is a Windows preview, not a feature-equivalent build of the Linux daemon. Test active sessions only inside an isolated, disposable Windows 11 VM with a snapshot and local console.

## Installation and HTTPS routing

The unsigned Windows x64 setup installs to %LOCALAPPDATA%\Programs\SplitTun for this user, adds menu shortcuts and registers an uninstaller. No automatic startup, system proxy edits or network activation. For custom installations use Path beside a listed EXE, then Replace or Browse.

In menu item 6 choose HTTPS routing (schema 2), select a connected adapter, EXEs and/or running own-process Windows services with readable paths. The services command lists candidates. Save JSON, stop Web with Enter, then use menu 7 or splittun-win.exe route Lab.json and confirm START. Set the HTTP proxy for HTTPS only in those clients to http://127.0.0.1:18761 or the chosen port. Do not use a global setting. Close clients before stopping with Enter and removing the setting. The listener checks the local TCP owner and EXE path, plus service name and PID for service entries. EXE selection allows all instances of that executable. Do not select shared hosts or interpreters.

Only clients explicitly supporting CONNECT to external IPv4:443 use this route. IP_UNICAST_IF selects the egress; DNS stays system-wide. No TLS decryption, transparent capture, leak protection, UDP, QUIC or raw TCP support. Test only in an isolated VM. The older WFP guard and system routes remain separate, schema 1; machine networks and services are not combined. The following sections cover the editor and WFP mode.

## Local Web profile editor

1. Extract the archive. Run `.\splittun-win.exe --lang en web` in a non-elevated terminal, or select 6 in the interactive menu. The browser opens automatically. If needed, paste the complete private URL from the console, including its fragment. Keep the console open.
2. Select one active adapter. Refresh after changes. Offline adapters cannot be selected. The editor tracks the interface by GUID and does not substitute a different adapter.
3. Select up to 16 applications from the list, or paste an absolute local path such as `C:\Program Files\Example\Client.exe` into Full EXE path. Press Add or Enter. Quoted paths from Explorer and forward slashes are accepted. Browse opens the native file picker. Shortcuts and case-insensitive duplicates are rejected.
4. In WFP mode optional IPv4 network entries apply system-wide. Leave them empty for an EXE-only guard. Enter a profile name such as `Lab`, then click Save JSON to download `Lab.json`. A pending valid path is included even without pressing Enter. This only validates the format. Use Review profile for live checks on this computer. Open JSON reloads existing profiles. The name is a filename, not a new JSON property. No automatic saving.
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
