use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;
use tokio_util::sync::PollSender;
use tun2proxy::{Args, CancellationToken};

pub struct PacketDevice {
    packets: mpsc::Receiver<Vec<u8>>,
    replies: PollSender<Vec<u8>>,
}

impl PacketDevice {
    pub fn new(packets: mpsc::Receiver<Vec<u8>>, replies: mpsc::Sender<Vec<u8>>) -> Self {
        Self {
            packets,
            replies: PollSender::new(replies),
        }
    }
}

impl AsyncRead for PacketDevice {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(packet) = ready!(self.packets.poll_recv(cx)) {
            if packet.len() > output.remaining() {
                return Poll::Ready(Err(io::Error::other("IP packet exceeds device buffer")));
            }
            output.put_slice(&packet);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for PacketDevice {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        packet: &[u8],
    ) -> Poll<io::Result<usize>> {
        ready!(self.replies.poll_reserve(cx)).map_err(io::Error::other)?;
        self.replies
            .send_item(packet.to_vec())
            .map_err(io::Error::other)?;
        Poll::Ready(Ok(packet.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

pub async fn run(
    device: PacketDevice,
    proxy: SocketAddr,
    stop: CancellationToken,
) -> anyhow::Result<()> {
    let mut options = Args::default();
    options.proxy(format!("socks5://{proxy}").parse()?);
    options.ipv6_enabled(true);
    options.tcp_mss = Some(1360);
    tun2proxy::run(device, 9216, options, stop).await?;
    Ok(())
}
