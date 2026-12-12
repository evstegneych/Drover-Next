//! Manual Windows checks. Run only on a host with a configured Discord route.
//! No calls, credentials or Discord user sessions are needed.
#![cfg(windows)]

use anyhow::{Context, Result, ensure};
use drover_next::engine::Snapshot;
use drover_next::observation::Live;
use drover_next::proxy::Protocol;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn standard_root() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("Discord")
}

#[test]
#[ignore = "reads the active service counters and Discord's TCP table"]
fn read_live_status() -> Result<()> {
    let root = drover_next::engine::saved_selection()?.map_or_else(standard_root, |s| s.root);
    let snapshot = Snapshot::load(&root)?;
    let proxy = snapshot.proxy.context("no configured proxy")?;
    let live = Live::read(&root, &proxy)?;
    println!(
        "Running: {}. Repair: {}. Discord: {}. TCP to target: {}. Other system proxy: {}. External sockets: {}.",
        live.running,
        live.needs_update,
        live.discord_open,
        live.sockets.to_proxy,
        live.sockets.to_other_system_proxy,
        live.sockets.external
    );
    let Some(route) = snapshot.route else {
        println!("Legacy rule: only direct Discord socket evidence is available.");
        return Ok(());
    };
    let t = route.traffic()?;
    println!(
        "Forwarded TCP bytes: {}/{} · UDP packets: {}/{} · voice packets: {}/{} · failed opens: {}",
        t.sent.tcp_bytes,
        t.received.tcp_bytes,
        t.sent.udp_packets,
        t.received.udp_packets,
        t.sent.voice_packets,
        t.received.voice_packets,
        t.failures
    );
    Ok(())
}

#[test]
#[ignore = "copies this test to a temporary Discord subfolder, tests real routing, removes the copy"]
fn transparent_forwarding() -> Result<()> {
    let directory = standard_root();
    ensure!(
        drover_next::engine::saved_selection()?.is_none_or(|s| s.root == directory),
        "Transparent smoke test requires the default installation folder"
    );
    let snapshot = Snapshot::load(&directory)?;
    ensure!(
        snapshot.running() && !snapshot.repair,
        "Enable the current rule first"
    );
    let route = snapshot.route.context("no relay")?;
    let before = route.traffic()?;
    with_probe(&directory, route.proxy.protocol, |mut command| {
        let result = command.status()?;
        let after = route.traffic()?;
        println!(
            "TCP bytes before {}/{} after {}/{}. UDP packets before {}/{} after {}/{}. Failed opens before {} after {}.",
            before.sent.tcp_bytes,
            before.received.tcp_bytes,
            after.sent.tcp_bytes,
            after.received.tcp_bytes,
            before.sent.udp_packets,
            before.received.udp_packets,
            after.sent.udp_packets,
            after.received.udp_packets,
            before.failures,
            after.failures
        );
        ensure!(
            result.success(),
            "The temporary client did not receive a valid response"
        );
        ensure!(
            after.sent.tcp_bytes > before.sent.tcp_bytes
                && after.received.tcp_bytes > before.received.tcp_bytes,
            "No TCP evidence"
        );
        if route.proxy.protocol == Protocol::Socks5 {
            ensure!(
                after.sent.udp_packets > before.sent.udp_packets
                    && after.received.udp_packets > before.received.udp_packets,
                "No UDP evidence"
            );
        }
        Ok(())
    })
}

#[test]
#[ignore = "old rule smoke test, no service config changes, only for an exclusive ProxiFyre rule"]
fn legacy_forwarding() -> Result<()> {
    use drover_next::{connections, engine};
    let directory = standard_root();
    ensure!(
        drover_next::engine::saved_selection()?.is_none_or(|s| s.root == directory),
        "Transparent smoke test requires the default installation folder"
    );
    let snapshot = Snapshot::load(&directory)?;
    ensure!(
        snapshot.running() && snapshot.route.is_none() && !snapshot.shared,
        "Needs an active 0.1.1 config"
    );
    let proxy = snapshot.proxy.context("no proxy")?;
    let pid = engine::service_pid(engine::ENGINE)?;
    with_probe(&directory, Protocol::Socks5, |mut command| {
        let baseline = connections::observe(&[pid], proxy.endpoint, &[])?.to_proxy;
        let mut child = command.env("DROVER_HOLD", "1").spawn()?;
        let mut peak = baseline;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            peak = peak.max(connections::observe(&[pid], proxy.endpoint, &[])?.to_proxy);
            std::thread::sleep(Duration::from_millis(100));
        };
        println!("ProxiFyre TCP connections to upstream: baseline {baseline}, peak {peak}");
        ensure!(
            status.success() && peak > baseline,
            "Proxy path was not observed"
        );
        Ok(())
    })
}

fn with_probe(
    directory: &std::path::Path,
    protocol: Protocol,
    run: impl FnOnce(Command) -> Result<()>,
) -> Result<()> {
    let dir = directory.join(format!("drover-qa-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let exe = dir.join("drover-transport-check.exe");
    let result = (|| -> Result<()> {
        std::fs::copy(std::env::current_exe()?, &exe)?;
        let mut command = Command::new(&exe);
        command.args(["--exact", "routed_client", "--ignored", "--nocapture"]);
        if protocol == Protocol::Socks5 {
            command.env("DROVER_TEST_UDP", "1");
        }
        run(command)
    })();
    if exe.exists() {
        std::fs::remove_file(exe)?;
    }
    std::fs::remove_dir(dir)?;
    result
}

#[test]
#[ignore = "child of transparent_forwarding only"]
fn routed_client() -> Result<()> {
    if !std::env::current_exe()?.starts_with(standard_root()) {
        return Ok(());
    }
    let wait = Duration::from_secs(5);
    let remote = |name: &str, port: u16| -> Result<_> {
        (name, port)
            .to_socket_addrs()?
            .find(|v| v.is_ipv4())
            .context("no IPv4 address")
    };
    let tcp = (|| -> Result<()> {
        let stream = TcpStream::connect_timeout(&remote("discord.com", 443)?, wait)?;
        stream.set_read_timeout(Some(wait))?;
        stream.set_write_timeout(Some(wait))?;
        let mut tls = native_tls::TlsConnector::new()?.connect("discord.com", stream)?;
        tls.write_all(b"HEAD /api/v10/gateway HTTP/1.1\r\nHost: discord.com\r\nConnection: close\r\nUser-Agent: DroverNext-TransportCheck/0.2\r\n\r\n")?;
        let mut line = String::new();
        BufReader::new(tls).read_line(&mut line)?;
        println!("Discord API: {}", line.trim());
        ensure!(
            line.split_whitespace().nth(1) == Some("200"),
            "Discord API request failed"
        );
        Ok(())
    })();
    if std::env::var_os("DROVER_TEST_UDP").is_some() {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_read_timeout(Some(wait))?;
        socket.connect(remote("stun.cloudflare.com", 3478)?)?;
        let mut query = [0; 20];
        query[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        getrandom::fill(&mut query[8..]).map_err(|_| anyhow::anyhow!("random transaction id"))?;
        let mut buf = [0; 1024];
        socket.send(&query)?;
        let size = socket.recv(&mut buf)?;
        ensure!(
            size >= 20 && buf[..2] == [1, 1] && buf[4..20] == query[4..],
            "Unexpected UDP response"
        );
        println!("UDP: STUN transaction confirmed");
        if std::env::var_os("DROVER_HOLD").is_some() {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    tcp
}
