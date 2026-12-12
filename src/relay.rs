//! Dedicated, loopback-only SOCKS endpoint for the ProxiFyre Discord rule.
//! The client is authenticated by Windows socket ownership, not a user password
//! copied into ProxiFyre's shared plaintext JSON. No fallback to a direct route.
use crate::locale::tr;
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream as BlockingStream};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Semaphore;
use tokio::time::timeout;

use crate::connections;
use crate::engine;
use crate::proxy::{Protocol, Proxy, Target, datagram};
use crate::traffic::{Counters, Direction, Traffic, VoiceDetector};

pub const SERVICE: &str = "DroverNextRelay";
const STATS: u8 = 0x44;
const GREETING_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize, Deserialize)]
pub struct Route {
    pub proxy: Proxy,
    pub port: u16,
    token: [u8; 32],
    pub version: String,
    #[serde(default)]
    pub discord: Option<crate::discord::Selection>,
}

impl Route {
    pub fn new(proxy: Proxy, port: u16) -> Result<Self> {
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|_| {
            anyhow::anyhow!(tr(
                "Не удалось создать ключ диагностики",
                "Could not create a diagnostics key"
            ))
        })?;
        let route = Self {
            proxy,
            port,
            token,
            version: env!("CARGO_PKG_VERSION").into(),
            discord: None,
        };
        route.validate()?;
        Ok(route)
    }
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.port)
    }
    pub fn validate(&self) -> Result<()> {
        self.proxy.validate()?;
        ensure!(
            self.port >= 1024
                && !(self.proxy.endpoint.port() == self.port
                    && self.proxy.endpoint.ip().to_canonical().is_loopback()),
            tr("Выбери другой порт прокси", "Choose a different proxy port")
        );
        Ok(())
    }

    pub fn traffic(&self) -> Result<Traffic> {
        let pid = engine::service_pid(SERVICE)?;
        let d = Duration::from_secs(1);
        let mut socket = BlockingStream::connect_timeout(&self.address(), d)?;
        socket.set_read_timeout(Some(d))?;
        socket.set_write_timeout(Some(d))?;
        ensure!(
            connections::owns_tcp(pid, self.address(), socket.local_addr()?)?,
            tr(
                "Не удалось подтвердить службу Drover",
                "Could not verify the Drover service"
            )
        );
        socket.write_all(&[STATS])?;
        socket.write_all(&self.token)?;
        let mut buf = Vec::new();
        socket.take(4096).read_to_end(&mut buf)?;
        serde_json::from_slice(&buf).context(tr(
            "Нет данных от службы Drover",
            "No data from the Drover service",
        ))
    }
}

// A UDP association may outlive its originating socket for several minutes.
// Keep one reusable datagram buffer per runtime thread, not two per association.
// A pending send owns its buffer until completion, without a lock across await.
thread_local! {
    static SPARE:Cell<Vec<u8>>=const{Cell::new(Vec::new())};
}

struct DatagramBuffer(Vec<u8>);
impl DatagramBuffer {
    fn take() -> Self {
        let mut bytes = SPARE.with(Cell::take);
        bytes.resize(65535, 0);
        Self(bytes)
    }
}
impl Drop for DatagramBuffer {
    fn drop(&mut self) {
        SPARE.with(|slot| slot.set(std::mem::take(&mut self.0)));
    }
}

struct Relay {
    route: Route,
    counts: Counters,
    udp: Semaphore,
    #[cfg(test)]
    client: Option<u32>,
}

impl Relay {
    fn new(route: Route) -> Self {
        Self {
            route,
            counts: Counters::new(),
            udp: Semaphore::new(128),
            #[cfg(test)]
            client: None,
        }
    }

    async fn handshake(
        &self,
        socket: &mut TcpStream,
        peer: SocketAddr,
    ) -> Result<Option<(u32, u8, Target)>> {
        match socket.read_u8().await? {
            STATS => {
                let mut key = [0; 32];
                socket.read_exact(&mut key).await?;
                ensure!(
                    key == self.route.token,
                    tr("Нет доступа к статистике", "Access to counters denied")
                );
                socket
                    .write_all(&serde_json::to_vec(&self.counts.read())?)
                    .await?;
                return Ok(None);
            }
            5 => {}
            _ => bail!(tr("Неизвестный протокол", "Unknown protocol")),
        }
        let listener = self.route.address();
        #[cfg(test)]
        let client = self.client;
        let owner = tokio::task::spawn_blocking(move || -> Result<u32> {
            #[cfg(test)]
            if let Some(pid) = client {
                ensure!(
                    connections::owns_tcp(pid, peer, listener)?,
                    tr("Неверный процесс", "Unexpected process")
                );
                return Ok(pid);
            }
            let pid = engine::service_pid(engine::ENGINE)?;
            ensure!(
                connections::owns_tcp(pid, peer, listener)?,
                tr("Неверный процесс", "Unexpected process")
            );
            Ok(pid)
        })
        .await??;
        let mut methods = [0u8; 255];
        let count = socket.read_u8().await? as usize;
        socket.read_exact(&mut methods[..count]).await?;
        if !methods[..count].contains(&0) {
            socket.write_all(&[5, 255]).await?;
            bail!(tr("Метод не поддерживается", "Unsupported method"));
        }
        socket.write_all(&[5, 0]).await?;
        let mut header = [0; 3];
        socket.read_exact(&mut header).await?;
        ensure!(
            header[0] == 5 && header[2] == 0,
            tr("Некорректный запрос", "Invalid request")
        );
        let target = Target::read(socket).await?;
        Ok(Some((owner, header[1], target)))
    }

    async fn handle(&self, mut socket: TcpStream, peer: SocketAddr) -> Result<()> {
        socket.set_nodelay(true)?;
        let Some((pid, command, target)) =
            timeout(GREETING_TIMEOUT, self.handshake(&mut socket, peer)).await??
        else {
            return Ok(());
        };
        let proxy = &self.route.proxy;
        match command {
            1 if target.port() != 0 => {
                let upstream = match proxy.connect(&target).await {
                    Ok(upstream) => upstream,
                    Err(error) => {
                        self.counts.failed.fetch_add(1, Relaxed);
                        reply(&mut socket, 4, 0).await?;
                        return Err(error);
                    }
                };
                reply(&mut socket, 0, 0).await?;
                self.counts.open.fetch_add(1, Relaxed);
                let result = self.forward_tcp(socket, upstream).await;
                self.counts.open.fetch_sub(1, Relaxed);
                self.counts.completed.fetch_add(1, Relaxed);
                result
            }
            3 if proxy.protocol == Protocol::Socks5 => {
                let _permit = self.udp.try_acquire()?;
                let local = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                let (control, upstream) = match proxy.associate().await {
                    Ok(pair) => pair,
                    Err(error) => {
                        self.counts.failed.fetch_add(1, Relaxed);
                        reply(&mut socket, 1, 0).await?;
                        return Err(error);
                    }
                };
                reply(&mut socket, 0, local.local_addr()?.port()).await?;
                self.forward_udp(pid, socket, control, local, upstream)
                    .await
            }
            _ => reply(&mut socket, 7, 0).await,
        }
    }

    async fn forward_tcp(&self, client: TcpStream, remote: TcpStream) -> Result<()> {
        async fn pump(
            mut input: tokio::net::tcp::ReadHalf<'_>,
            mut output: tokio::net::tcp::WriteHalf<'_>,
            counts: &Counters,
            side: &Direction,
        ) -> Result<()> {
            let mut buf = vec![0; 16384];
            loop {
                let n = input.read(&mut buf).await?;
                if n == 0 {
                    output.shutdown().await?;
                    return Ok(());
                }
                output.write_all(&buf[..n]).await?;
                side.tcp(n, counts.now());
            }
        }
        let (mut client, mut remote) = (client, remote);
        let (cr, cw) = client.split();
        let (rr, rw) = remote.split();
        tokio::try_join!(
            pump(cr, rw, &self.counts, &self.counts.sent),
            pump(rr, cw, &self.counts, &self.counts.received)
        )?;
        Ok(())
    }

    async fn forward_udp(
        &self,
        pid: u32,
        mut client: TcpStream,
        mut control: TcpStream,
        local: UdpSocket,
        remote: UdpSocket,
    ) -> Result<()> {
        let mut sent = VoiceDetector::default();
        let mut received = VoiceDetector::default();
        // Pin the association to a single source owned by the initiating service.
        {
            let mut first = DatagramBuffer::take();
            let (len, addr) =
                timeout(Duration::from_secs(15), local.recv_from(&mut first.0)).await??;
            ensure!(
                addr.ip().is_loopback()
                    && tokio::task::spawn_blocking(move || connections::owns_udp(pid, addr))
                        .await??,
                tr("Неверный отправитель UDP", "Unexpected UDP sender")
            );
            local.connect(addr).await?;
            self.packet(&remote, &first.0[..len], &mut sent, &self.counts.sent)
                .await?;
        }
        loop {
            let (source, destination, detector, side) = tokio::select! {
                _=client.read_u8()=>break,
                _=control.read_u8()=>break,
                ready=local.readable()=>{ready?;(&local,&remote,&mut sent,&self.counts.sent)}
                ready=remote.readable()=>{ready?;(&remote,&local,&mut received,&self.counts.received)}
            };
            let mut buffer = DatagramBuffer::take();
            match source.try_recv(&mut buffer.0) {
                Ok(len) => {
                    self.packet(destination, &buffer.0[..len], detector, side)
                        .await?
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
    async fn packet(
        &self,
        socket: &UdpSocket,
        packet: &[u8],
        detector: &mut VoiceDetector,
        side: &Direction,
    ) -> Result<()> {
        if let Some((_, _, body)) = datagram(packet) {
            socket.send(packet).await?;
            let now = self.counts.now();
            side.udp(detector.observe(body, now), now);
        }
        Ok(())
    }
    async fn listen(self: Arc<Self>, listener: TcpListener) -> Result<()> {
        let limit = Arc::new(Semaphore::new(256));
        loop {
            let permit = limit.clone().acquire_owned().await?;
            let (socket, peer) = listener.accept().await?;
            let server = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = server.handle(socket, peer).await;
            });
        }
    }
}

async fn reply(socket: &mut TcpStream, code: u8, port: u16) -> Result<()> {
    let [a, b] = port.to_be_bytes();
    socket
        .write_all(&[5, code, 0, 1, 127, 0, 0, 1, a, b])
        .await?;
    Ok(())
}

pub async fn serve(
    route: Route,
    ready: impl FnOnce() -> Result<()>,
    stop: tokio::sync::oneshot::Receiver<()>,
) -> Result<()> {
    route.validate()?;
    let listener = TcpListener::bind(route.address()).await?;
    ready()?;
    tokio::select! {
        result=Arc::new(Relay::new(route)).listen(listener)=>result,
        _=stop=>Ok(()),
    }
}

#[cfg(test)]
mod tests;
