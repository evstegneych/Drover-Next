use std::collections::BTreeSet;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use etherparse::{NetSlice, SlicedPacket, TransportSlice};

const ROOT_EXECUTABLES: &[&str] = &[
    "Discord.exe",
    "Update.exe",
    "updater_bootstrap.exe",
    "updater_launcher.exe",
];
const CLIENT_EXECUTABLES: &[&str] = &[
    "Discord.exe",
    "discord_media.exe",
    "updater_bootstrap.exe",
    "updater_launcher.exe",
];

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Flow {
    local: SocketAddr,
    peer: SocketAddr,
    protocol: &'static str,
}

impl Flow {
    pub fn from_packet(bytes: &[u8], outbound: bool) -> Option<Self> {
        let packet = SlicedPacket::from_ip(bytes).ok()?;
        let (source, destination) = match packet.net? {
            NetSlice::Ipv4(ip) => (
                ip.header().source_addr().into(),
                ip.header().destination_addr().into(),
            ),
            NetSlice::Ipv6(ip) => (
                ip.header().source_addr().into(),
                ip.header().destination_addr().into(),
            ),
            _ => return None,
        };
        let (source_port, destination_port, protocol) = match packet.transport? {
            TransportSlice::Tcp(tcp) => (tcp.source_port(), tcp.destination_port(), "TCP"),
            TransportSlice::Udp(udp) => (udp.source_port(), udp.destination_port(), "UDP"),
            _ => return None,
        };
        let source = SocketAddr::new(source, source_port);
        let destination = SocketAddr::new(destination, destination_port);
        let (local, peer) = if outbound {
            (source, destination)
        } else {
            (destination, source)
        };
        Some(Self {
            local,
            peer,
            protocol,
        })
    }

    pub fn protocol(&self) -> &'static str {
        self.protocol
    }
}

pub fn discord_executables(root: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let mut paths = BTreeSet::new();
    collect_executables(root, ROOT_EXECUTABLES, &mut paths)?;
    for entry in root.read_dir()? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let version = name
            .strip_prefix("app-")
            .or_else(|| name.strip_prefix("phoenix-"));
        if entry.file_type()?.is_dir()
            && version.is_some_and(|version| {
                version.contains('.')
                    && version
                        .split('.')
                        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
            })
        {
            collect_executables(&entry.path(), CLIENT_EXECUTABLES, &mut paths)?;
        }
    }
    Ok(paths)
}

fn collect_executables(
    dir: &Path,
    names: &[&str],
    paths: &mut BTreeSet<PathBuf>,
) -> io::Result<()> {
    for name in names {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => {
                paths.insert(path);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
