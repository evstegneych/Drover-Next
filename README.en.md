# Drover Next

[Русский](README.md) · **English**　 |　 Windows 11 x64 · [MIT](LICENSE)

Drover Next routes **Discord Classic and Phoenix** through your proxy. Use it for chat, file transfers and voice channels without changing the Windows system proxy. You can close the window once you're set up.

The [original DRover](https://github.com/hdrover/discord-drover) by [hdrover](https://github.com/hdrover) inspired Drover Next. This independent Rust project uses a Windows network filter. It leaves Discord's files intact and runs outside the client.

**[Download EXE for Windows x64](https://github.com/evstegneych/Drover-Next/releases/download/v0.2.1/Drover-Next-v0.2.1-windows-x64.exe)** · [All releases](https://github.com/evstegneych/Drover-Next/releases)

<p align="center">
  <img src="assets/screenshots/main-en.png" width="520" alt="Drover Next showing SOCKS5 settings for Discord Phoenix">
</p>

## Choosing a proxy

If messages arrive but voice gets stuck on “RTC Connecting”, check whether your proxy supports UDP. For voice channels, choose **SOCKS5 with UDP ASSOCIATE**. Ask your proxy provider whether this feature is enabled.

| Feature | SOCKS5 | HTTP CONNECT |
|---|---|---|
| Chat, media and updates | Yes | Yes, if tunnels are allowed |
| Voice over UDP | Yes, with UDP ASSOCIATE | No |
| No authentication | Yes | Yes |
| Username and password | Yes | HTTP Basic |

Drover Next supports IPv4 and IPv6 addresses. IPv6 connectivity depends on your proxy. You need to supply your own proxy server.

## Quick start

1. Start your proxy and open `Drover-Next-v0.2.1-windows-x64.exe` from **Releases**.
2. Select a protocol and enter the IP address and port, or click **Use Windows**. For example, a local INCY proxy often listens on `127.0.0.1:10808`. Leave both sign-in fields blank if no password is required.
3. Open **Diagnostics** to test the address before saving.
4. Click **Enable** and approve the Windows prompt. On first setup, Drover verifies the [ProxiFyre installer](https://github.com/wiresock/proxifyre/releases/tag/v2.10.0) checksum and installs missing components. You need internet access and may need to restart Windows.
5. If Discord is already running, quit it from the system tray and reopen it.

When upgrading from 0.1.x, click **Update**. Changing the route restarts the services and may interrupt a call.

**Language and theme.** Drover follows the Windows display language by default. It uses Russian on Russian-language systems and English everywhere else. Select the gear icon to override the language. The moon and sun buttons switch themes.

## Checking your connection

The top of **Diagnostics** shows Discord's own connections, service counters and potential conflicts with the Windows proxy. The lower section tests the selected server, Discord services, UDP and IPv6.

To check voice, join a channel, speak and wait for someone to reply. Drover uses RTP header patterns to identify likely voice packets. It never records audio. A successful UDP test through STUN alone cannot confirm that both participants can hear each other.

<p align="center">
  <img src="assets/screenshots/diagnostics-en.png" width="520" alt="Diagnostics in dark mode. Discord and UDP checks passed, IPv6 is unavailable">
</p>

In this example, six of seven checks passed. The proxy could reach Discord over IPv4 even though IPv6 was unavailable.

## How it works

```text
Discord → Windows Packet Filter → ProxiFyre → Drover Next → your proxy
```

[ProxiFyre](https://github.com/wiresock/proxifyre) redirects new TCP and UDP connections from programs under `%LOCALAPPDATA%\Discord`, including nested modules and updaters. The Drover service forwards them to your proxy. This is why the ProxiFyre configuration shows the service's local address.

Discord can also connect to the same proxy through Windows system settings. Those connections are shown separately and do not count toward the Drover service totals. External browsers and separate PTB and Canary folders are outside the rule.

**Limitations.** System DNS stays unchanged. Direct connections are possible when the filter stops, for existing connections, certain fragmented packets and any ProxiFyre exclusions. Drover does not provide a kill switch.

## Performance

The main window runs no network tests. Two services remain active when you close it. During a 30-second sample on a PC with 16 logical processors, they handled about 62,000 UDP packets.

| Component | Private bytes at end of sample | Average CPU across all logical processors |
|---|---:|---:|
| Drover Next service | 2.77 MiB | 0.26% |
| ProxiFyre | 46.84 MiB | 1.21% |
| **Both services** | **49.61 MiB** | **1.47%** |

In a separate one-minute sample, the open panel averaged **11.51 MiB** of private memory. These measurements come from one system running version 0.2.0 and exclude Discord, the upstream proxy and the driver. [Measurement notes in Russian](docs/RELEASE-AUDIT.md)

## Security and removal

Windows encrypts saved credentials. Standard SOCKS5 and HTTP Basic send the password to the proxy without encryption. Use a trusted local proxy or a protected network. [Security details](SECURITY.md)

Open **Settings → Uninstall Drover** to remove the rule, service and settings. If no other rules exist, you can also uninstall ProxiFyre. Windows Packet Filter and the shared Visual C++ runtime remain installed. Close the panel and delete the downloaded EXE.

<details>
<summary>App settings</summary>

![Language selection and removal options](assets/screenshots/settings-en.png)

</details>

## Building from source

You need Rust 1.100+, the Windows SDK and a resource compiler. To build for Windows x64 with MSVC, run these commands in PowerShell.

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo test --locked
cargo build --release --locked --bin drover-next-ui
```

[Release guide in Russian](docs/RELEASE.md) · [Experimental WFP driver in Russian](docs/EXPERIMENTAL-WFP.md) · [Third-party notices](THIRD_PARTY_LICENSES.html)

Drover Next code and logo are available under the [MIT license](LICENSE). ProxiFyre is installed separately under its own license. This project is not affiliated with Discord Inc.
