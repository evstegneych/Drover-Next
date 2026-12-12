# Drover Next

[Русский](README.ru.md) · **English**　 |　 Windows 11 x64 · [MIT](LICENSE)

Route Discord Classic and Phoenix through your proxy on Windows.

**[Download EXE for Windows x64](https://github.com/evstegneych/Drover-Next/releases/download/v0.2.1/Drover-Next-v0.2.1-windows-x64.exe)** · [All releases](https://github.com/evstegneych/Drover-Next/releases)

## Quick start

**If your proxy is already enabled in Windows**

1. Open the **Drover Next** file you downloaded.
2. Click **Auto** to fill in the proxy address and port from Windows.
3. Click **Enable** and approve the Windows prompt.

You're ready to open Discord. If it's already running, quit it from the icon next to the clock and reopen it. You can close the Drover window.

> In [version 0.2.1](https://github.com/evstegneych/Drover-Next/releases/tag/v0.2.1), the **Auto** button is called **Use Windows**. The new interface, log and custom install detection are available in source builds.

<p align="center">
  <img src="assets/screenshots/main-en.png" width="510" alt="Drover Next main window with the Auto button">
</p>

## Detailed setup

Bring your own proxy. Drover leaves other apps’ proxy settings unchanged.

- **If Auto can't find your proxy**, enter its IP address and port. For example, a local INCY proxy often uses `127.0.0.1:10808`.
- **For voice calls**, choose SOCKS5 with UDP support. Standard HTTP CONNECT handles chat and files but cannot carry UDP voice traffic.
- **If your proxy requires sign-in**, enter your username and password. Drover supports SOCKS5 authentication and HTTP Basic.
- **To test the address before enabling it**, open **Diagnostics**. If the proxy is already on, click **Apply** to save changes. This may interrupt calls.

First-time setup needs internet access. Drover verifies the [ProxiFyre](https://github.com/wiresock/proxifyre) installer’s SHA-256 checksum and installs the services and network driver. Windows may require a restart.

### Discord on another drive

Drover checks the running client, the saved location, Windows registration and the default folder. It verifies the local Discord executable before applying the rule. If more than one installation is found, open **Settings → Discord → Browse**, select the official `Discord.exe`, then click **Enable** or **Update**. The **Auto** button in this section restores automatic detection. The main window’s **Auto** button fills in the proxy settings.

Updates within the same installation folder are covered. If you move Discord, reopen Drover and update the rule. One installation is selected at a time. Network shares and folders reached through junctions or symbolic links are unsupported.

## Diagnostics and logs

The top section shows Discord activity and potential conflicts with the Windows proxy. The lower section tests the selected server. To check voice traffic, join a channel, speak and wait for a reply. Drover identifies likely voice traffic from packet headers. It never records audio.

<details>
<summary>Show diagnostics</summary>

![Discord diagnostics](assets/screenshots/diagnostics-en.png)

</details>

For support, reproduce the problem and open **Settings → Log** before closing the window. Review the entries, then copy them or save a TXT file. Drover never uploads the log automatically.

## How it works

Windows Packet Filter and ProxiFyre redirect new TCP and UDP connections from the Discord folder to the Drover service. It forwards them to your proxy. Discord files remain unchanged.

IPv4 and IPv6 are supported. The rule excludes system DNS, external browsers and separate PTB and Canary installations. Direct connections are possible when the filter stops or exclusions apply. Windows encrypts saved passwords, but standard SOCKS5 and HTTP Basic send them to the proxy without encryption. [Security details](SECURITY.md)

## Performance

In a 30-second sample on a PC with 16 logical processors, the two services averaged **1.47% CPU** and used **49.61 MiB of private memory** at the end of the sample. In a separate test, the open panel averaged **11.51 MiB**. [Version 0.2.0 measurements in Russian](docs/RELEASE-AUDIT.md)

## Settings and removal

The gear icon opens language selection, logs and uninstall options. You can also remove ProxiFyre if there are no other rules. The shared network driver and Visual C++ runtime stay installed.

<details>
<summary>Show settings</summary>

![Drover Next settings](assets/screenshots/settings-en.png)

</details>

Inspired by the [original DRover](https://github.com/hdrover/discord-drover) by [hdrover](https://github.com/hdrover).

## Building from source

You need Rust 1.100+, the Windows SDK and a resource compiler. To build for Windows x64 with MSVC, run these commands in PowerShell.

```powershell
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo test --locked
cargo build --release --locked --bin drover-next-ui
```

[Release guide in Russian](docs/RELEASE.md) · [Experimental WFP driver in Russian](docs/EXPERIMENTAL-WFP.md) · [Third-party notices](THIRD_PARTY_LICENSES.html)

Drover Next code and logo are available under the [MIT license](LICENSE). ProxiFyre is installed separately under its own license. This project is not affiliated with Discord Inc.
