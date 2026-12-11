# Security and privacy

Report security issues privately through GitHub if the repository has private reporting enabled. Include the Drover Next version and redacted steps to reproduce the issue. Do not send profile files, credentials, personal paths, IP addresses or raw logs.

## Scope of the Windows build

- ProxiFyre 2.10.0 and Windows Packet Filter perform process-based routing. The official ProxiFyre installer is verified against the pinned length and SHA-256 digest before execution. The experimental WFP driver is excluded from the panel build.
- The rule covers executables under the local Discord installation directory, including future versions and any other executable placed there. Keep unrelated executables out of that directory. System DNS, applications outside the directory, pre-existing connections, global exclusions, fragmented packets and downtime can result in direct connections. This is not a kill switch.
- The optional language preference is stored in the current user’s Windows registry under `HKCU\Software\Drover Next`. Selecting System removes the override.
- The GUI runs with normal user permissions. Windows requests elevation to create, change or remove services. The relay uses the Windows LocalService account with its own service SID. Its program and settings live under Program Files. The panel and relay must be updated from a trusted build.
- ProxiFyre connects to a dedicated IPv4 loopback endpoint. The relay checks TCP ownership against the PID reported by the Windows Service Control Manager. The first UDP sender must belong to that same service. Each UDP association is pinned to one local sender and the remote relay. Port ownership checks are point-in-time observations.
- TCP is tunneled via SOCKS5 or HTTP CONNECT. HTTP has no UDP path. The relay declines UDP association requests in that mode. There is no direct upstream fallback in the relay.
- The elevated helper checks a SHA-256 digest of a temporary Windows DPAPI user-encrypted request. A random diagnostic token and the proxy credentials are not passed on the command line. The GUI deletes its request after completion. A crash can leave an encrypted request under the user's local application data.
- The panel copy uses current-user DPAPI. The background copy uses machine DPAPI with a protected DACL granting access only to the Drover service SID, administrators and SYSTEM. The service can operate before logon. Protect local administrator access, Windows credentials and backups. Any application running as the same user may be able to read the user's protected settings.
- Drover does not put the upstream password in ProxiFyre's JSON. Do not add credentials there manually. Login details for ordinary SOCKS5 password authentication and HTTP Basic travel without transport encryption between the relay and the upstream proxy. Prefer a local proxy on loopback or a trusted encrypted network. Use a dedicated password.
- Diagnostics queries Windows socket ownership, static proxy settings and the presence of a PAC URL. It never evaluates PAC scripts or changes Windows proxy settings. Process sockets and relay statistics are separate measurements. A socket at the configured address establishes a connection to that endpoint, not the integrity of the upstream service.
- Counters are maintained in memory for the lifetime of the relay. The application inspects RTP header metadata to identify likely Opus packets. It does not record, play or decode audio, intercept TLS, read Discord account data or save packet contents. False negatives and false positives are possible. Counters are scoped to the rule, not an individual Discord account.
- Opening Diagnostics or repeating a test makes requests through the configured form endpoint to Discord services, Cloudflare STUN and IPv6 TLS endpoints at Cloudflare and, if needed, Google. No Discord account or user messages are used. Third-party components including ProxiFyre have their own logging policies.

## Sharing a support log

The panel keeps at most 128 events in memory. Open **Settings → Log** to preview a snapshot, refresh it, copy it or save it as a TXT file. The report uses fixed event types, relative times, status flags, protocol names and test outcomes. It excludes endpoints, credentials, account names, paths, raw error messages and payloads. Nothing is uploaded automatically. Closing the panel clears the in-memory history. Files and clipboard copies you create remain under your control. This report does not include third-party ProxiFyre logs.

## Removal

Removing Drover deletes its dedicated service and profile files, preserving unrelated files and other ProxiFyre rules. The optional official ProxiFyre uninstaller is restricted to the verified cached bundle when the rule is exclusive. Other versions can be uninstalled through Windows Apps. Shared Windows Packet Filter and Microsoft Visual C++ installations are kept. Delete the standalone panel executable separately once it is closed.
