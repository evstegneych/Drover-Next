//! Protocols shared by real forwarding and the on-demand diagnostics.
use crate::locale::tr;
use crate::tr_format;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Protocol {
    #[default]
    Socks5,
    Http,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
        }
    }
}

// Intentionally no Debug/Display: do not put credentials in logs or errors.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub user: String,
    pub password: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proxy {
    pub endpoint: SocketAddr,
    pub protocol: Protocol,
    pub credentials: Option<Credentials>,
}

impl Proxy {
    pub fn socks(endpoint: SocketAddr) -> Self {
        Self {
            endpoint,
            protocol: Protocol::Socks5,
            credentials: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let ip = self.endpoint.ip().to_canonical();
        ensure!(
            !ip.is_unspecified()
                && !ip.is_multicast()
                && ip != Ipv4Addr::BROADCAST
                && self.endpoint.port() != 0,
            tr(
                "Проверь IP-адрес и порт прокси",
                "Check the proxy IP address and port"
            )
        );
        if let Some(auth) = &self.credentials {
            ensure!(
                !auth.user.is_empty() && !auth.password.is_empty(),
                tr("Введи логин и пароль", "Enter both username and password")
            );
            ensure!(
                auth.user.len() <= 255 && auth.password.len() <= 255,
                tr(
                    "Логин и пароль могут занимать до 255 байт каждый",
                    "Username and password must each be 255 bytes or less"
                )
            );
            ensure!(
                !auth
                    .user
                    .chars()
                    .chain(auth.password.chars())
                    .any(char::is_control),
                tr(
                    "В логине или пароле есть управляющие символы",
                    "Remove control characters from the username or password"
                )
            );
            ensure!(
                self.protocol != Protocol::Http || !auth.user.contains(':'),
                tr(
                    "В логине HTTP не должно быть двоеточия",
                    "HTTP usernames cannot contain a colon"
                )
            );
        }
        Ok(())
    }

    async fn open(&self) -> Result<TcpStream> {
        self.validate()?;
        let mut stream = TcpStream::connect(self.endpoint).await.context(tr(
            "Не удалось подключиться к прокси",
            "Could not connect to the proxy",
        ))?;
        stream.set_nodelay(true)?;
        if self.protocol == Protocol::Http {
            return Ok(stream);
        }
        let method = if self.credentials.is_some() { 2 } else { 0 };
        stream.write_all(&[5, 1, method]).await?;
        let mut reply = [0; 2];
        stream
            .read_exact(&mut reply)
            .await
            .context(tr("Нет ответа SOCKS5", "No SOCKS5 response"))?;
        ensure!(
            reply[0] == 5,
            tr(
                "Сервер не отвечает по SOCKS5",
                "Server does not speak SOCKS5"
            )
        );
        if let Some(auth) = &self.credentials {
            ensure!(
                reply[1] == 2,
                tr(
                    "Сервер не принял вход по логину и паролю",
                    "Server rejected password authentication"
                )
            );
            let mut request = vec![1, auth.user.len() as u8];
            request.extend(auth.user.as_bytes());
            request.push(auth.password.len() as u8);
            request.extend(auth.password.as_bytes());
            stream.write_all(&request).await?;
            stream.read_exact(&mut reply).await?;
            ensure!(
                reply == [1, 0],
                tr(
                    "Проверь логин и пароль SOCKS5",
                    "Check your SOCKS5 username and password"
                )
            );
        } else {
            ensure!(
                reply[1] == 0,
                tr(
                    "Прокси требует логин и пароль или другой способ входа",
                    "Proxy requires a password or another authentication method"
                )
            );
        }
        Ok(stream)
    }

    pub async fn check_login(&self) -> Result<()> {
        if self.protocol == Protocol::Http {
            self.connect(&Target::domain("discord.com", 443)?).await?;
        } else {
            timeout(CONNECT_TIMEOUT, self.open())
                .await
                .map_err(timed_out)??;
        }
        Ok(())
    }

    pub async fn connect(&self, target: &Target) -> Result<TcpStream> {
        timeout(CONNECT_TIMEOUT, async {
            let mut stream = self.open().await?;
            match self.protocol {
                Protocol::Socks5 => {
                    let mut request = vec![5, 1, 0];
                    target.encode(&mut request);
                    stream.write_all(&request).await?;
                    read_reply(&mut stream).await?;
                }
                Protocol::Http => {
                    let authority = target.authority();
                    let mut head = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
                    if let Some(auth) = &self.credentials {
                        let token = base64easy::encode(
                            format!("{}:{}", auth.user, auth.password),
                            base64easy::EngineKind::Standard,
                        );
                        head.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
                    }
                    head.push_str("\r\n");
                    stream.write_all(head.as_bytes()).await?;
                    read_connect_response(&mut stream).await?;
                }
            }
            Ok(stream)
        })
        .await
        .map_err(timed_out)?
    }

    pub async fn associate(&self) -> Result<(TcpStream, UdpSocket)> {
        ensure!(
            self.protocol == Protocol::Socks5,
            tr(
                "Для голоса нужен SOCKS5 с поддержкой UDP",
                "Voice requires SOCKS5 with UDP support"
            )
        );
        timeout(CONNECT_TIMEOUT, async {
            let mut stream = self.open().await?;
            let mut request = vec![5, 3, 0];
            Target::Ip(unspecified(self.endpoint.is_ipv4())).encode(&mut request);
            stream.write_all(&request).await?;
            let mut relay = match read_reply(&mut stream).await.context(tr(
                "Прокси не открыл UDP-реле",
                "Proxy did not open a UDP relay",
            ))? {
                Target::Ip(addr) => addr,
                Target::Domain(host, port) => tokio::net::lookup_host((host.as_str(), port))
                    .await?
                    .next()
                    .context(tr(
                        "Не удалось определить адрес UDP-реле",
                        "Could not resolve the UDP relay address",
                    ))?,
            };
            if relay.ip().is_unspecified() {
                relay.set_ip(self.endpoint.ip());
            }
            ensure!(
                relay.port() != 0
                    && !relay.ip().is_multicast()
                    && relay.ip() != Ipv4Addr::BROADCAST,
                tr(
                    "Прокси вернул неверный адрес UDP-реле",
                    "Proxy returned an invalid UDP relay address"
                )
            );
            let socket = UdpSocket::bind(unspecified(relay.is_ipv4())).await?;
            socket.connect(relay).await?;
            Ok((stream, socket))
        })
        .await
        .map_err(timed_out)?
    }
}

fn unspecified(v4: bool) -> SocketAddr {
    let ip = if v4 {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    };
    SocketAddr::new(ip, 0)
}

fn timed_out(_: tokio::time::error::Elapsed) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        tr("Прокси не ответил вовремя", "Proxy timed out"),
    )
}

async fn read_connect_response(socket: &mut TcpStream) -> Result<()> {
    // Don't consume any tunneled data sent in the same segment as the headers.
    let mut buffer = [0u8; 16384];
    let mut used = 0;
    loop {
        ensure!(
            used < buffer.len(),
            tr(
                "Слишком длинный ответ HTTP-прокси",
                "HTTP proxy response is too long"
            )
        );
        let n = socket.peek(&mut buffer[used..]).await?;
        ensure!(
            n > 0,
            tr(
                "Прокси закрыл соединение до конца ответа",
                "Proxy closed the connection before completing its response"
            )
        );
        let start = used.saturating_sub(3);
        let end = buffer[start..used + n]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|offset| start + offset + 4);
        let limit = end.unwrap_or(used + n);
        socket.read_exact(&mut buffer[used..limit]).await?;
        used = limit;
        if end.is_some() {
            break;
        }
    }
    let status = buffer[..used]
        .split(|b| *b == b'\r')
        .next()
        .unwrap_or_default();
    let mut parts = std::str::from_utf8(status)
        .unwrap_or_default()
        .split_ascii_whitespace();
    ensure!(
        matches!(parts.next(), Some("HTTP/1.0" | "HTTP/1.1")),
        tr("Проверь тип HTTP-прокси", "Check the HTTP proxy type")
    );
    match parts.next().and_then(|code| code.parse::<u16>().ok()) {
        Some(200..=299) => Ok(()),
        Some(407) => bail!(tr(
            "Прокси не принял данные для входа. Поддерживается HTTP Basic",
            "Sign-in rejected. HTTP Basic is supported"
        )),
        Some(code) => bail!(tr_format!(
            "Прокси отклонил соединение (HTTP {code})",
            "Proxy rejected the connection (HTTP {code})"
        )),
        None => bail!(tr(
            "Неверный ответ HTTP-прокси",
            "Invalid HTTP proxy response"
        )),
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum Target {
    Ip(SocketAddr),
    Domain(String, u16),
}

impl Target {
    pub fn domain(host: &str, port: u16) -> Result<Self> {
        ensure!(
            !host.is_empty()
                && host.len() <= 255
                && host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')),
            tr("Неверное имя сервиса", "Invalid service name")
        );
        Ok(Self::Domain(host.to_owned(), port))
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Ip(addr) => addr.port(),
            Self::Domain(_, port) => *port,
        }
    }
    fn authority(&self) -> String {
        match self {
            Self::Ip(addr) => addr.to_string(),
            Self::Domain(host, port) => format!("{host}:{port}"),
        }
    }
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Self::Ip(SocketAddr::V4(addr)) => {
                out.push(1);
                out.extend(addr.ip().octets());
            }
            Self::Ip(SocketAddr::V6(addr)) => {
                out.push(4);
                out.extend(addr.ip().octets());
            }
            Self::Domain(name, _) => {
                out.extend([3, name.len() as u8]);
                out.extend(name.as_bytes());
            }
        }
        out.extend(self.port().to_be_bytes());
    }
    pub async fn read(socket: &mut TcpStream) -> Result<Self> {
        let ip: IpAddr = match socket.read_u8().await? {
            1 => Ipv4Addr::from(socket.read_u32().await?).into(),
            4 => Ipv6Addr::from(socket.read_u128().await?).into(),
            3 => {
                let mut host = vec![0; socket.read_u8().await? as usize];
                socket.read_exact(&mut host).await?;
                return Self::domain(std::str::from_utf8(&host)?, socket.read_u16().await?);
            }
            _ => bail!(tr(
                "Прокси вернул неизвестный тип адреса",
                "Proxy returned an unknown address type"
            )),
        };
        Ok(Self::Ip(SocketAddr::new(ip, socket.read_u16().await?)))
    }
}

async fn read_reply(stream: &mut TcpStream) -> Result<Target> {
    let mut header = [0; 3];
    stream.read_exact(&mut header).await?;
    ensure!(
        header[0] == 5 && header[2] == 0,
        tr("Некорректный ответ SOCKS5", "Invalid SOCKS5 reply")
    );
    match header[1] {
        0 => Target::read(stream).await,
        2 => bail!(tr(
            "Назначение запрещено правилами прокси",
            "Destination blocked by proxy rules"
        )),
        3 | 4 => bail!(tr(
            "Сеть или узел недоступны",
            "Network or host unreachable"
        )),
        5 => bail!(tr("Соединение отклонено", "Connection refused")),
        7 => bail!(tr(
            "Прокси не поддерживает эту команду",
            "Proxy does not support this command"
        )),
        8 => bail!(tr(
            "Прокси не поддерживает этот тип адреса",
            "Proxy does not support this address type"
        )),
        code => bail!(tr_format!(
            "Прокси вернул ошибку SOCKS5 {code}",
            "SOCKS5 error {code}"
        )),
    }
}

/// A borrowed SOCKS UDP datagram. Fragmented or incomplete frames are not forwarded.
pub fn datagram(packet: &[u8]) -> Option<(&[u8], u16, &[u8])> {
    if packet.get(..3)? != [0, 0, 0] {
        return None;
    }
    let addr_len = match *packet.get(3)? {
        1 => 4,
        4 => 16,
        3 => {
            let len = usize::from(*packet.get(4)?);
            if len == 0 {
                return None;
            }
            len + 1
        }
        _ => return None,
    };
    let end = 4 + addr_len;
    let port = u16::from_be_bytes(packet.get(end..end + 2)?.try_into().ok()?);
    (port != 0).then_some((&packet[3..end + 2], port, &packet[end + 2..]))
}

pub fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}
