use crate::locale::tr;
use crate::proxy::{Protocol, Proxy};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;

use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyCandidate {
    pub host: String,
    pub port: u16,
    pub socks: bool,
    pub explicit: bool,
}

pub fn proxy_candidates(value: &str) -> Vec<ProxyCandidate> {
    let mut candidates: Vec<_> = value
        .split(';')
        .filter_map(|entry| {
            let (kind, endpoint) = entry.split_once('=').unwrap_or(("", entry));
            let (scheme, endpoint) = endpoint
                .trim()
                .split_once("://")
                .unwrap_or(("", endpoint.trim()));
            let kind = kind.trim().to_ascii_lowercase();
            let scheme = scheme.to_ascii_lowercase();
            let supported = |protocol: &str| {
                matches!(
                    protocol,
                    "" | "socks" | "socks5" | "socks5h" | "http" | "https"
                )
            };
            if !supported(&kind) || !supported(&scheme) {
                return None;
            }
            let (host, port) = endpoint.rsplit_once(':')?;
            let host = unbracket(host);
            if host.is_empty()
                || (host.parse::<IpAddr>().is_err()
                    && !host
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-')))
            {
                return None;
            }
            let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
            let socks = kind.starts_with("socks") || scheme.starts_with("socks");
            Some((
                !socks,
                ProxyCandidate {
                    host: host.into(),
                    port,
                    socks,
                    explicit: !kind.is_empty() || !scheme.is_empty(),
                },
            ))
        })
        .collect();
    candidates.sort_by_key(|(priority, _)| *priority);
    let mut unique = Vec::new();
    for (_, candidate) in candidates {
        if !unique.contains(&candidate) {
            unique.push(candidate);
        }
    }
    unique
}

fn unbracket(value: &str) -> &str {
    value
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(value)
}
pub fn proxy_address(host: &str, port: &str) -> Result<SocketAddr> {
    let host = unbracket(host.trim());
    let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
        Ipv4Addr::LOCALHOST.into()
    } else {
        host.parse().context(tr(
            "Укажи IP-адрес, например 127.0.0.1",
            "Enter an IP address, for example 127.0.0.1",
        ))?
    };
    let port = port.trim().parse::<u16>().context(tr(
        "Порт должен быть от 1 до 65535",
        "Enter a port between 1 and 65535",
    ))?;
    ensure!(
        port != 0,
        tr(
            "Порт должен быть от 1 до 65535",
            "Enter a port between 1 and 65535"
        )
    );
    let addr = SocketAddr::new(ip.to_canonical(), port);
    Proxy::socks(addr).validate()?;
    Ok(addr)
}

impl ProxyCandidate {
    pub fn address(&self) -> Option<SocketAddr> {
        proxy_address(&self.host, &self.port.to_string()).ok()
    }
}

pub fn import_proxy(settings: &str) -> Result<Proxy> {
    let entries = proxy_candidates(settings);
    let (entry, ip) = entries
        .iter()
        .find_map(|e| Some((e, e.address()?)))
        .context(tr(
            "В Windows нет подходящего IP-адреса прокси",
            "No suitable proxy IP address in Windows settings",
        ))?;
    let mut proxy = Proxy::socks(ip);
    if !entry.socks && (entry.explicit || ip.port() != 10808) {
        proxy.protocol = Protocol::Http;
    }
    Ok(proxy)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiscordClient {
    Classic,
    Phoenix,
    Unknown,
}

pub fn discord_client(image: &Path) -> Option<DiscordClient> {
    let name = image.file_name()?.to_str()?;
    if !name.eq_ignore_ascii_case("Discord.exe") && !name.eq_ignore_ascii_case("discord_media.exe")
    {
        return None;
    }
    let directory = image.parent()?.file_name()?.to_str()?.to_ascii_lowercase();
    let is_version = |version: &str| {
        version.contains('.')
            && version.split('.').all(|segment| {
                !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit())
            })
    };
    if directory.strip_prefix("phoenix-").is_some_and(is_version) {
        Some(DiscordClient::Phoenix)
    } else if directory.strip_prefix("app-").is_some_and(is_version) {
        Some(DiscordClient::Classic)
    } else {
        Some(DiscordClient::Unknown)
    }
}
