use super::*;
use crate::proxy::Credentials;
use tokio::net::TcpListener;

async fn fixture(proxy: Proxy) -> (Proxy, Arc<Relay>, tokio::task::JoinHandle<Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let mut relay = Relay::new(Route::new(proxy, endpoint.port()).unwrap());
    relay.client = Some(std::process::id());
    let relay = Arc::new(relay);
    let worker = tokio::spawn(relay.clone().listen(listener));
    (Proxy::socks(endpoint), relay, worker)
}

#[tokio::test]
async fn http_adapter_passes_both_directions_and_refuses_udp() {
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = Proxy {
        endpoint: http.local_addr().unwrap(),
        protocol: Protocol::Http,
        credentials: Some(Credentials {
            user: "alice".into(),
            password: "secret".into(),
        }),
    };
    let (client, relay, worker) = fixture(proxy).await;
    assert!(client.associate().await.is_err());
    let upstream = tokio::spawn(async move {
        let (mut client, _) = http.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(client.read_u8().await.unwrap());
        }
        let header = String::from_utf8(head).unwrap();
        assert!(header.starts_with("CONNECT 192.0.2.1:443 HTTP/1.1"));
        assert!(header.contains("Proxy-Authorization: Basic YWxpY2U6c2VjcmV0"));
        client
            .write_all(b"HTTP/1.1 200 OK\r\n\r\nwelcome")
            .await
            .unwrap();
        let mut data = [0; 3];
        client.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"ack");
    });
    let mut stream = client
        .connect(&Target::Ip("192.0.2.1:443".parse().unwrap()))
        .await
        .unwrap();
    let mut response = [0; 7];
    stream.read_exact(&mut response).await.unwrap();
    assert_eq!(&response, b"welcome");
    stream.write_all(b"ack").await.unwrap();
    upstream.await.unwrap();
    let stats = relay.counts.read();
    assert_eq!(stats.sent.tcp_bytes, 3);
    assert_eq!(stats.received.tcp_bytes, 7);
    assert_eq!(stats.sent.udp_packets, 0);
    worker.abort();
}

#[tokio::test]
async fn udp_counts_voice_separately_and_isolates_test_traffic() {
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (client, relay, worker) = fixture(Proxy::socks(control.local_addr().unwrap())).await;
    let upstream = tokio::spawn(async move {
        let (mut client, _) = control.accept().await.unwrap();
        let mut hello = [0; 3];
        client.read_exact(&mut hello).await.unwrap();
        client.write_all(&[5, 0]).await.unwrap();
        let mut req = [0; 10];
        client.read_exact(&mut req).await.unwrap();
        assert_eq!(&req[..4], &[5, 3, 0, 1]);
        reply(&mut client, 0, peer.local_addr().unwrap().port())
            .await
            .unwrap();
        loop {
            let mut buf = [0; 1500];
            let (n, dest) = peer.recv_from(&mut buf).await.unwrap();
            peer.send_to(&buf[..n], dest).await.unwrap();
        }
    });
    let (_control, socket) = client.associate().await.unwrap();
    let mut frame = vec![0, 0, 0, 1, 192, 0, 2, 1, 2, 1];
    frame.extend([0; 32]);
    for i in 0..4 {
        if i != 0 {
            frame[10..12].copy_from_slice(&[0x80, 120]);
            frame[13] = i;
            frame[14..18].copy_from_slice(&(960u32 * u32::from(i)).to_be_bytes());
        }
        socket.send(&frame).await.unwrap();
        let mut reply = [0; 128];
        let n = timeout(Duration::from_secs(2), socket.recv(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&reply[..n], frame);
    }
    let stats = relay.counts.read();
    assert_eq!(stats.sent.udp_packets, 4);
    assert_eq!(stats.received.udp_packets, 4);
    assert_eq!(stats.sent.voice_packets, 2);
    assert_eq!(stats.received.voice_packets, 2);
    assert_eq!(stats.sent.tcp_bytes, 0);
    worker.abort();
    upstream.abort();
}

#[tokio::test]
async fn unauthorized_local_peer_cannot_use_relay() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    let mut relay = Relay::new(
        Route::new(
            Proxy::socks("127.0.0.1:10808".parse().unwrap()),
            endpoint.port(),
        )
        .unwrap(),
    );
    relay.client = Some(0);
    let worker = tokio::spawn(Arc::new(relay).listen(listener));
    assert!(Proxy::socks(endpoint).check_login().await.is_err());
    worker.abort();
}

#[tokio::test]
#[ignore = "uses the local INCY endpoint as an upstream for the relay"]
async fn live_relay_through_incy() {
    use crate::diagnostics::CHECKS;
    for protocol in [Protocol::Socks5, Protocol::Http] {
        let upstream = Proxy {
            endpoint: "127.0.0.1:10808".parse().unwrap(),
            protocol,
            credentials: None,
        };
        let (client, relay, worker) = fixture(upstream).await;
        tokio::task::spawn_blocking(move || {
            for check in CHECKS
                .into_iter()
                .filter(|check| check.supported(protocol) && !check.is_ipv6())
            {
                let delay = check
                    .run(&client)
                    .unwrap_or_else(|e| panic!("{}: {e:#}", check.title));
                println!("{} → {}: {delay:?}", protocol.label(), check.title);
            }
        })
        .await
        .unwrap();
        let stats = relay.counts.read();
        assert!(stats.sent.tcp_bytes > 0 && stats.received.tcp_bytes > 0);
        println!(
            "TCP bytes sent/received: {}/{} · UDP packets sent/received: {}/{}",
            stats.sent.tcp_bytes,
            stats.received.tcp_bytes,
            stats.sent.udp_packets,
            stats.received.udp_packets
        );
        assert_eq!(stats.sent.udp_packets > 0, protocol == Protocol::Socks5);
        assert_eq!(stats.received.udp_packets > 0, protocol == Protocol::Socks5);
        assert_eq!(stats.received.voice_packets + stats.sent.voice_packets, 0);
        worker.abort();
    }
}

#[tokio::test]
async fn concurrent_udp_sessions_keep_their_own_packets_and_release_slots() {
    const SESSIONS: usize = 64;
    const ROUNDS: u16 = 64;
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (client, relay, worker) = fixture(Proxy::socks(control.local_addr().unwrap())).await;
    let upstream = tokio::spawn(async move {
        loop {
            let (mut client, _) = control.accept().await.unwrap();
            tokio::spawn(async move {
                let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                let mut hello = [0; 3];
                client.read_exact(&mut hello).await.unwrap();
                client.write_all(&[5, 0]).await.unwrap();
                let mut request = [0; 10];
                client.read_exact(&mut request).await.unwrap();
                reply(&mut client, 0, peer.local_addr().unwrap().port())
                    .await
                    .unwrap();
                let mut buffer = vec![0; 1600];
                loop {
                    tokio::select! {
                        _=client.read_u8()=>break,
                        received=peer.recv_from(&mut buffer)=>{
                            let (n,dest)=received.unwrap();
                            peer.send_to(&buffer[..n],dest).await.unwrap();
                        }
                    }
                }
            });
        }
    });
    let slots = relay.udp.available_permits();
    let mut sessions = Vec::new();
    for _ in 0..SESSIONS {
        sessions.push(client.associate().await.unwrap());
    }
    assert_eq!(relay.udp.available_permits(), slots - SESSIONS);
    let mut tasks = tokio::task::JoinSet::new();
    let start = std::time::Instant::now();
    for (index, (link, socket)) in sessions.into_iter().enumerate() {
        tasks.spawn(async move {
            let _guard = link;
            let mut packet = vec![index as u8; 1200];
            packet[..10].copy_from_slice(&[0, 0, 0, 1, 192, 0, 2, 1, 2, 1]);
            let mut reply = [0; 1250];
            for seq in 0..ROUNDS {
                packet[12..14].copy_from_slice(&seq.to_be_bytes());
                socket.send(&packet).await.unwrap();
                let n = timeout(Duration::from_secs(5), socket.recv(&mut reply))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(&reply[..n], &packet);
            }
        });
    }
    while let Some(done) = tasks.join_next().await {
        done.unwrap();
    }
    let expected = (SESSIONS as u64) * u64::from(ROUNDS);
    let stats = relay.counts.read();
    assert_eq!(stats.sent.udp_packets, expected);
    assert_eq!(stats.received.udp_packets, expected);
    assert_eq!(stats.sent.voice_packets + stats.received.voice_packets, 0);
    println!(
        "{SESSIONS} UDP sessions, {expected} round trips with distinct 1200-byte frames in {:?}",
        start.elapsed()
    );
    timeout(Duration::from_secs(3), async {
        while relay.udp.available_permits() != slots {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("UDP association leaked");
    worker.abort();
    upstream.abort();
}
