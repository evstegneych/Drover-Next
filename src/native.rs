use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use tokio::sync::{mpsc, oneshot};
use tun2proxy::CancellationToken;
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::core::w;

use crate::policy::Policy;
use drover_next::routing::Flow;
use drover_next::tunnel::{self, PacketDevice};

pub const MAX_PACKET: usize = 9216;
const HEADER_SIZE: usize = 16;
const ABI_VERSION: u32 = 1;
const fn ioctl(request: u32, access: u32) -> u32 {
    (0x8337 << 16) | (access << 14) | (request << 2)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Route([u8; 12]);

impl Route {
    fn decode(frame: &[u8]) -> Option<(Self, &[u8])> {
        let length = u32::from_le_bytes(frame.get(12..16)?.try_into().ok()?) as usize;
        let packet = frame.get(HEADER_SIZE..)?;
        if length == 0 || length != packet.len() || length > MAX_PACKET {
            return None;
        }
        Some((Self(frame[..12].try_into().ok()?), packet))
    }

    fn encode(self, packet: &[u8]) -> Vec<u8> {
        let mut frame = Vec::with_capacity(HEADER_SIZE + packet.len());
        frame.extend_from_slice(&self.0);
        frame.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        frame.extend_from_slice(packet);
        frame
    }
}

struct Driver(OwnedHandle);

impl Driver {
    fn open() -> Result<Self> {
        // The driver exposes an exclusive device accessible to administrators and LocalSystem.
        let handle = unsafe {
            CreateFileW(
                w!(r"\\.\DroverNextWfp"),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error()).context("open DroverNextWfp control device");
        }
        let driver = Self(unsafe { OwnedHandle::from_raw_handle(handle) });
        let mut version = [0; 4];
        let bytes = driver
            .control(ioctl(0x800, 1), &[], &mut version)
            .context("query WFP driver ABI")?;
        ensure!(
            bytes == 4 && u32::from_le_bytes(version) == ABI_VERSION,
            "incompatible WFP driver ABI"
        );
        Ok(driver)
    }

    fn control(&self, code: u32, input: &[u8], output: &mut [u8]) -> io::Result<usize> {
        let mut count = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.0.as_raw_handle(),
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                output.as_mut_ptr().cast(),
                output.len() as u32,
                &mut count,
                null_mut(),
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(count as usize)
        }
    }
}

pub fn check() -> Result<()> {
    Driver::open()?;
    Ok(())
}

pub async fn run(
    root: PathBuf,
    proxy: SocketAddr,
    stop: CancellationToken,
    ready: oneshot::Sender<()>,
) -> Result<()> {
    let driver = Arc::new(Driver::open()?);
    let mut policy = Policy::new(&root)?;
    let routes = Arc::new(Mutex::new(HashMap::<Flow, (Instant, Route)>::new()));
    let (to_proxy, packets) = mpsc::channel(256);
    let (replies, mut from_proxy) = mpsc::channel::<Vec<u8>>(256);
    let mut capture = tokio::task::spawn_blocking({
        let stop = stop.clone();
        let driver = driver.clone();
        let routes = routes.clone();
        move || -> Result<()> {
            let mut buffer = vec![0; HEADER_SIZE + MAX_PACKET];
            let mut last_prune = Instant::now();
            while !stop.is_cancelled() {
                let count = driver
                    .control(ioctl(0x801, 1), &[], &mut buffer)
                    .context("read WFP packet")?;
                if count == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                let Some((route, packet)) = buffer.get(..count).and_then(Route::decode) else {
                    continue;
                };
                let Some(flow) = Flow::from_packet(packet, true) else {
                    continue;
                };
                {
                    let mut routes = routes.lock().unwrap();
                    let now = Instant::now();
                    if last_prune.elapsed() >= Duration::from_secs(30) || routes.len() >= 8192 {
                        routes.retain(|_, (last_seen, _)| {
                            now.duration_since(*last_seen) < Duration::from_secs(300)
                        });
                        last_prune = now;
                    }
                    if routes.len() >= 8192 && !routes.contains_key(&flow) {
                        continue;
                    }
                    if routes.insert(flow, (now, route)).is_none() {
                        log::info!("Redirecting Discord {} flow to SOCKS5", flow.protocol());
                    }
                }
                if let Err(mpsc::error::TrySendError::Closed(_)) =
                    to_proxy.try_send(packet.to_vec())
                {
                    break;
                }
            }
            Ok(())
        }
    });
    let deliver = tokio::spawn(async move {
        while let Some(packet) = from_proxy.recv().await {
            let Some(flow) = Flow::from_packet(&packet, false) else {
                continue;
            };
            let Some((_, route)) = routes.lock().unwrap().get(&flow).copied() else {
                continue;
            };
            if let Err(error) = driver.control(ioctl(0x802, 2), &route.encode(&packet), &mut []) {
                log::debug!("WFP reply delivery failed: {error}");
            }
        }
    });
    let mut tunnel = tokio::spawn(tunnel::run(
        PacketDevice::new(packets, replies),
        proxy,
        stop.clone(),
    ));
    let _ = ready.send(());
    let mut refresh = tokio::time::interval(Duration::from_millis(400));
    let mut capture_finished = false;
    let mut tunnel_finished = false;
    let result = loop {
        tokio::select! {
            _ = stop.cancelled() => break Ok(()),
            result = &mut capture => {
                capture_finished = true;
                break result.context("WFP capture thread").and_then(|result| result);
            },
            result = &mut tunnel => {
                tunnel_finished = true;
                break result.context("SOCKS5 tunnel task").and_then(|result| result);
            },
            _ = refresh.tick() => {
                if let Err(error) = policy.refresh(&root) {
                    log::warn!("Updating Discord WFP policy failed: {error:#}");
                }
            },
        }
    };
    drop(policy);
    stop.cancel();
    if !capture_finished {
        let _ = capture.await;
    }
    if !tunnel_finished {
        let _ = tunnel.await;
    }
    let _ = deliver.await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_matches_driver_abi_and_rejects_truncation() {
        let route = Route([7, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0]);
        let frame = [7, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0x45, 0];
        assert_eq!(route.encode(&[0x45, 0]), frame);
        assert_eq!(Route::decode(&frame), Some((route, &[0x45, 0][..])));
        assert_eq!(Route::decode(&frame[..17]), None);
        assert_eq!(Route::decode(&frame[..12]), None);
    }
}
