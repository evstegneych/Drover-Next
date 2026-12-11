#![cfg(all(windows, feature = "wfp-experimental"))]

use std::time::Duration;

use drover_next::tunnel::{PacketDevice, run};
use etherparse::{PacketBuilder, SlicedPacket, TransportSlice};
use std::net::ToSocketAddrs;
use tokio::sync::mpsc;
use tun2proxy::CancellationToken;

#[tokio::test]
#[ignore = "requires the local INCY SOCKS5 listener on 10808"]
async fn sends_udp_datagrams_through_incy() {
    let (to_proxy, packets) = mpsc::channel(16);
    let (replies, mut from_proxy) = mpsc::channel(16);
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(
        PacketDevice::new(packets, replies),
        "127.0.0.1:10808".parse().unwrap(),
        stop.clone(),
    ));

    let query =
        b"\xd1\x23\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01";
    let builder = PacketBuilder::ipv4([192, 0, 2, 1], [1, 1, 1, 1], 64).udp(51500, 53);
    let mut packet = Vec::new();
    builder.write(&mut packet, query).unwrap();
    to_proxy.send(packet).await.unwrap();

    let reply = tokio::time::timeout(Duration::from_secs(8), from_proxy.recv())
        .await
        .unwrap()
        .unwrap();
    let Some(TransportSlice::Udp(udp)) = SlicedPacket::from_ip(&reply).unwrap().transport else {
        panic!("expected a UDP reply");
    };
    assert_eq!(udp.destination_port(), 51500);
    assert_eq!(&udp.payload()[..2], &[0xd1, 0x23]);
    assert_eq!(udp.payload()[2] & 0x80, 0x80);
    stop.cancel();
    worker.await.unwrap().unwrap();
}

#[tokio::test]
#[ignore = "requires INCY and access to Cloudflare's public STUN endpoint"]
async fn relays_bidirectional_udp_on_a_non_dns_port() {
    let remote = ("stun.cloudflare.com", 3478)
        .to_socket_addrs()
        .unwrap()
        .find_map(|address| match address.ip() {
            std::net::IpAddr::V4(ip) => Some(ip.octets()),
            _ => None,
        })
        .expect("resolve the STUN endpoint over IPv4");
    let (to_proxy, packets) = mpsc::channel(16);
    let (replies, mut from_proxy) = mpsc::channel(16);
    let stop = CancellationToken::new();
    let worker = tokio::spawn(run(
        PacketDevice::new(packets, replies),
        "127.0.0.1:10808".parse().unwrap(),
        stop.clone(),
    ));

    let request = b"\x00\x01\x00\x00\x21\x12\xa4\x42drover-test!";
    let builder = PacketBuilder::ipv4([192, 0, 2, 1], remote, 64).udp(51501, 3478);
    let mut packet = Vec::new();
    builder.write(&mut packet, request).unwrap();
    to_proxy.send(packet).await.unwrap();

    let reply = tokio::time::timeout(Duration::from_secs(8), from_proxy.recv())
        .await
        .unwrap()
        .unwrap();
    let Some(TransportSlice::Udp(udp)) = SlicedPacket::from_ip(&reply).unwrap().transport else {
        panic!("expected a STUN UDP reply");
    };
    assert_eq!(udp.destination_port(), 51501);
    assert_eq!(&udp.payload()[..2], &[0x01, 0x01]);
    assert_eq!(&udp.payload()[4..20], &request[4..20]);
    stop.cancel();
    worker.await.unwrap().unwrap();
}
