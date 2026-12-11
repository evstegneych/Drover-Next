//! Windows owner tables. Only read on new relay connections and while diagnostics is open.
use crate::locale::tr;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP_STATE_ESTAB, MIB_TCP6ROW_OWNER_PID,
    MIB_TCPROW_OWNER_PID, MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
    UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

#[derive(Clone, Copy)]
struct Connection {
    owner: u32,
    local: SocketAddr,
    remote: SocketAddr,
}

#[derive(Default)]
pub struct Connections {
    pub to_proxy: usize,
    pub to_other_system_proxy: usize,
    pub external: usize,
}

// These three Windows tables consist of a DWORD count, then packed groups of DWORDs
// or address octets. Keep the allocation aligned, check both lengths even on success,
// and copy individual integer-only rows rather than trusting a flexible array length.
fn table<T: Copy>(udp: bool, v6: bool, mut visit: impl FnMut(T)) -> Result<()> {
    let family = if v6 { AF_INET6 } else { AF_INET } as u32;
    let mut size = 16384_u32;
    for _ in 0..4 {
        ensure!(
            size <= 64 * 1024 * 1024,
            tr("Слишком много подключений", "Too many connections")
        );
        let mut buffer = vec![0u32; (size as usize).div_ceil(4)];
        let ptr = buffer.as_mut_ptr().cast();
        let code = unsafe {
            if udp {
                GetExtendedUdpTable(ptr, &mut size, 0, family, UDP_TABLE_OWNER_PID, 0)
            } else {
                GetExtendedTcpTable(
                    ptr,
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_CONNECTIONS,
                    0,
                )
            }
        };
        if code == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        if code != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(code as i32).into());
        }
        let count = buffer[0] as usize;
        ensure!(
            count <= (buffer.len() - 1) * 4 / size_of::<T>(),
            tr("Повреждена таблица соединений", "Invalid connection table")
        );
        for i in 0..count {
            let item = unsafe { buffer.as_ptr().add(1).cast::<T>().add(i).read_unaligned() };
            visit(item);
        }
        return Ok(());
    }
    anyhow::bail!(tr(
        "Список подключений изменился. Повтори проверку",
        "Connections changed. Try again"
    ))
}

fn v4(address: u32, port: u32) -> SocketAddr {
    SocketAddr::new(
        Ipv4Addr::from(address.to_ne_bytes()).into(),
        u16::from_be(port as u16),
    )
}

fn v6(address: [u8; 16], port: u32) -> SocketAddr {
    SocketAddr::new(
        Ipv6Addr::from(address).to_canonical(),
        u16::from_be(port as u16),
    )
}

fn tcp(include_v6: bool, mut visit: impl FnMut(Connection)) -> Result<()> {
    table(false, false, |row: MIB_TCPROW_OWNER_PID| {
        if row.dwState == MIB_TCP_STATE_ESTAB as u32 {
            visit(Connection {
                owner: row.dwOwningPid,
                local: v4(row.dwLocalAddr, row.dwLocalPort),
                remote: v4(row.dwRemoteAddr, row.dwRemotePort),
            });
        }
    })?;
    if include_v6 {
        table(false, true, |row: MIB_TCP6ROW_OWNER_PID| {
            if row.dwState == MIB_TCP_STATE_ESTAB as u32 {
                visit(Connection {
                    owner: row.dwOwningPid,
                    local: v6(row.ucLocalAddr, row.dwLocalPort),
                    remote: v6(row.ucRemoteAddr, row.dwRemotePort),
                });
            }
        })?;
    }
    Ok(())
}

pub fn owns_tcp(pid: u32, local: SocketAddr, peer: SocketAddr) -> Result<bool> {
    let mut found = false;
    tcp(false, |conn| {
        found |= conn.owner == pid && conn.local == local && conn.remote == peer;
    })?;
    Ok(found)
}

pub fn owns_udp(pid: u32, local: SocketAddr) -> Result<bool> {
    let mut found = false;
    let mut ambiguous = false;
    table(true, false, |row: MIB_UDPROW_OWNER_PID| {
        let addr = v4(row.dwLocalAddr, row.dwLocalPort);
        if addr.port() == local.port() && (addr.ip().is_unspecified() || addr.ip() == local.ip()) {
            if row.dwOwningPid == pid {
                found = true;
            } else {
                ambiguous = true;
            }
        }
    })?;
    Ok(found && !ambiguous)
}

pub fn observe(pids: &[u32], proxy: SocketAddr, system: &[SocketAddr]) -> Result<Connections> {
    let mut result = Connections::default();
    if !pids.is_empty() {
        tcp(true, |conn| {
            if !pids.contains(&conn.owner) {
                return;
            }
            if equivalent(conn.remote, proxy) {
                result.to_proxy += 1;
            } else if system.iter().any(|addr| equivalent(conn.remote, *addr)) {
                result.to_other_system_proxy += 1;
            } else if !conn.remote.ip().is_loopback() {
                result.external += 1;
            }
        })
        .context(tr(
            "Не удалось получить подключения Discord",
            "Could not read Discord connections",
        ))?;
    }
    Ok(result)
}

fn equivalent(a: SocketAddr, b: SocketAddr) -> bool {
    a.port() == b.port() && a.ip().to_canonical() == b.ip().to_canonical()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tables_identify_exact_local_sockets() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let socket = std::net::TcpStream::connect(addr).unwrap();
        let _peer = listener.accept().unwrap();
        let pid = std::process::id();
        assert!(owns_tcp(pid, socket.local_addr().unwrap(), addr).unwrap());
        assert!(!owns_tcp(0, socket.local_addr().unwrap(), addr).unwrap());
        assert!(observe(&[pid], addr, &[]).unwrap().to_proxy > 0);
        assert!(observe(&[], addr, &[]).unwrap().to_proxy == 0);
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(owns_udp(pid, udp.local_addr().unwrap()).unwrap());
        assert!(!owns_udp(0, udp.local_addr().unwrap()).unwrap());
    }
}
