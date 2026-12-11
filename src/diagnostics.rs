use crate::locale::tr;
use crate::proxy::{Protocol, Proxy, Target, datagram, runtime};
use crate::tr_format;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use native_tls::TlsConnector;

const TIMEOUT: Duration = Duration::from_secs(4);
const MAX_HEADERS: u64 = 16 * 1024;
const STUN_COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

#[derive(Clone, Copy)]
enum Kind {
    Login,
    V6,
    Https(&'static str),
    Gateway,
    Stun,
}

#[derive(Clone, Copy)]
pub struct Check {
    pub title: &'static str,
    title_en: &'static str,
    pub host: &'static str,
    pub transport: &'static str,
    kind: Kind,
}

pub const CHECKS: [Check; 7] = [
    Check {
        title: "Подключение к прокси",
        title_en: "Proxy connection",
        host: "",
        transport: "SOCKS5",
        kind: Kind::Login,
    },
    Check {
        title: "Сообщения",
        title_en: "Messages",
        host: "discord.com",
        transport: "HTTPS",
        kind: Kind::Https("/api/v10/gateway"),
    },
    Check {
        title: "Связь в реальном времени",
        title_en: "Real-time connection",
        host: "gateway.discord.gg",
        transport: "WSS",
        kind: Kind::Gateway,
    },
    Check {
        title: "Медиафайлы",
        title_en: "Media",
        host: "cdn.discordapp.com",
        transport: "HTTPS",
        kind: Kind::Https("/embed/avatars/0.png"),
    },
    Check {
        title: "Обновления Discord",
        title_en: "Discord updates",
        host: "updates.discord.com",
        transport: "HTTPS",
        kind: Kind::Https(
            "/distributions/app/manifests/latest?channel=stable&platform=win&arch=x64",
        ),
    },
    Check {
        title: "Поддержка голоса",
        title_en: "Voice support",
        host: "stun.cloudflare.com:3478",
        transport: "UDP",
        kind: Kind::Stun,
    },
    Check {
        title: "Доступ по IPv6",
        title_en: "IPv6 connectivity",
        host: "2606:4700:4700::1111",
        transport: "TLS",
        kind: Kind::V6,
    },
];

impl Check {
    pub fn localized_title(self) -> &'static str {
        tr(self.title, self.title_en)
    }
    pub fn is_ipv6(self) -> bool {
        matches!(self.kind, Kind::V6)
    }
    pub fn supported(self, protocol: Protocol) -> bool {
        !matches!(self.kind, Kind::Stun) || protocol == Protocol::Socks5
    }
    pub fn run(self, proxy: &Proxy) -> Result<Duration> {
        let start = Instant::now();
        match self.kind {
            Kind::Login => runtime()?.block_on(proxy.check_login())?,
            Kind::Https(path) => check_https(proxy, self.host, Some(path))?,
            Kind::Gateway => check_https(proxy, self.host, None)?,
            Kind::Stun => udp_check(proxy, "stun.cloudflare.com", 3478)?,
            Kind::V6 => {
                // A literal IPv6 destination cannot silently resolve to IPv4.
                let check = |ip: &str, host: &str| -> Result<()> {
                    let address = SocketAddr::new(ip.parse()?, 443);
                    let stream = tunnel(proxy, &Target::Ip(address))?;
                    TlsConnector::new()?.connect(host, stream)?;
                    Ok(())
                };
                if check(self.host, "one.one.one.one").is_err() {
                    check("2001:4860:4860::8888","dns.google")
                        .context(tr("Оба IPv6-адреса недоступны. Если Discord работает по IPv4, ничего менять не нужно", "Both IPv6 destinations failed. If Discord works over IPv4, no changes are needed"))?;
                }
            }
        }
        Ok(start.elapsed())
    }
}

pub fn run_check(proxy: SocketAddr, check: Check) -> Result<Duration> {
    check.run(&Proxy::socks(proxy))
}

fn tunnel(proxy: &Proxy, target: &Target) -> Result<TcpStream> {
    let stream = runtime()?.block_on(proxy.connect(target))?.into_std()?;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}
pub fn socks_connect(proxy: SocketAddr, host: &str, port: u16) -> Result<TcpStream> {
    tunnel(&Proxy::socks(proxy), &Target::domain(host, port)?)
}

fn check_https(proxy: &Proxy, host: &str, path: Option<&str>) -> Result<()> {
    let tunnel = tunnel(proxy, &Target::domain(host, 443)?)?;
    let connector = TlsConnector::new().context(tr(
        "Не удалось создать TLS-клиент",
        "Could not create a TLS client",
    ))?;
    let mut tls = connector
        .connect(host, tunnel)
        .context(tr("Ошибка TLS", "TLS error"))?;
    if let Some(path) = path {
        write!(
            tls,
            "HEAD {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: DroverNext-Diagnostics/0.2\r\nConnection: close\r\n\r\n"
        )?;
    } else {
        write!(
            tls,
            "GET /?v=10&encoding=json HTTP/1.1\r\nHost: {host}\r\nUser-Agent: DroverNext-Diagnostics/0.2\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        )?;
    }
    tls.flush()?;
    let mut reader = BufReader::new(tls.take(MAX_HEADERS));
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    ensure!(
        parts
            .next()
            .is_some_and(|version| version.starts_with("HTTP/")),
        tr(
            "Сервис не вернул HTTP-ответ",
            "No HTTP response from the service"
        )
    );
    let code: u16 = parts
        .next()
        .context(tr("В ответе нет HTTP-кода", "Missing HTTP status"))?
        .parse()
        .context(tr("Некорректный HTTP-код", "Invalid HTTP status"))?;
    if path.is_some() {
        ensure!(
            code == 200,
            tr_format!("Сервис вернул HTTP {code}", "Service returned HTTP {code}")
        );
        return Ok(());
    }
    ensure!(
        code == 101,
        tr_format!(
            "Gateway вернул HTTP {code} вместо WebSocket",
            "Gateway returned HTTP {code} instead of a WebSocket upgrade"
        )
    );
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Sec-WebSocket-Accept")
            && value.trim() == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        {
            return Ok(());
        }
    }
    bail!(tr(
        "Gateway не подтвердил WebSocket",
        "Gateway did not confirm the WebSocket upgrade"
    ))
}

pub fn test_udp(proxy: SocketAddr, host: &str, port: u16) -> Result<()> {
    udp_check(&Proxy::socks(proxy), host, port)
}

fn udp_check(proxy: &Proxy, host: &str, port: u16) -> Result<()> {
    runtime()?.block_on(async {
        let (_control, socket) = proxy.associate().await?;
        let mut transaction = [0; 12];
        getrandom::fill(&mut transaction).map_err(|_| {
            anyhow::anyhow!(tr("Не удалось создать запрос", "Could not create request"))
        })?;
        let mut request = vec![0, 0, 0];
        Target::domain(host, port)?.encode(&mut request);
        request.extend([0, 1, 0, 0]);
        request.extend(STUN_COOKIE);
        request.extend(transaction);
        let mut buffer = [0; 4096];
        // One retransmission helps distinguish an occasional lost datagram from no UDP support.
        for _ in 0..2 {
            socket.send(&request).await?;
            let deadline = tokio::time::Instant::now() + TIMEOUT / 2;
            while let Ok(count) = tokio::time::timeout_at(deadline, socket.recv(&mut buffer)).await
            {
                let Some((_, sender_port, body)) = datagram(&buffer[..count?]) else {
                    continue;
                };
                if sender_port == port
                    && body.get(..2) == Some(&[1, 1])
                    && body.len() >= 20
                    && body.len().is_multiple_of(4)
                    && usize::from(u16::from_be_bytes([body[2], body[3]])) == body.len() - 20
                    && body[4..8] == STUN_COOKIE
                    && body[8..20] == transaction
                {
                    return Ok(());
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            tr(
                "Нет ответа STUN через прокси",
                "No STUN reply through the proxy",
            ),
        )
        .into())
    })
}
