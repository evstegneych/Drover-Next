use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::thread;
use std::time::Duration;

use drover_next::diagnostics::{CHECKS, run_check, socks_connect, test_udp};

#[test]
#[ignore = "uses the running INCY SOCKS5 proxy on port 10808"]
fn live_discord_checks_through_incy() {
    let proxy = "127.0.0.1:10808".parse().unwrap();
    for check in CHECKS.into_iter().filter(|check| !check.is_ipv6()) {
        let delay =
            run_check(proxy, check).unwrap_or_else(|error| panic!("{}: {error:#}", check.title));
        println!("{}: {delay:?}", check.title);
    }
}

#[test]
fn socks_connect_passes_the_hostname_to_the_proxy_and_consumes_the_bound_address() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut client, _) = proxy.accept().unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut hello = [0; 3];
        client.read_exact(&mut hello).unwrap();
        assert_eq!(hello, [5, 1, 0]);
        client.write_all(&[5, 0]).unwrap();
        let mut request = [0; 19];
        client.read_exact(&mut request).unwrap();
        assert_eq!(&request[..5], &[5, 1, 0, 3, 12]);
        assert_eq!(&request[5..17], b"discord.test");
        assert_eq!(&request[17..], &443u16.to_be_bytes());
        client
            .write_all(b"\x05\x00\x00\x03\x05relay\x01\xbbnext")
            .unwrap();
    });

    let mut tunnel = socks_connect(address, "discord.test", 443).unwrap();
    let mut next = [0; 4];
    tunnel.read_exact(&mut next).unwrap();
    assert_eq!(&next, b"next");
    server.join().unwrap();
}

#[test]
fn stun_uses_the_socks_udp_relay_and_requires_a_reply() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    let relay = UdpSocket::bind("127.0.0.1:0").unwrap();
    relay
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let port = relay.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut control, _) = proxy.accept().unwrap();
        control
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut hello = [0; 3];
        control.read_exact(&mut hello).unwrap();
        control.write_all(&[5, 0]).unwrap();
        let mut request = [0; 10];
        control.read_exact(&mut request).unwrap();
        assert_eq!(&request[..4], &[5, 3, 0, 1]);
        let mut bound = vec![5, 0, 0, 1, 0, 0, 0, 0];
        bound.extend(port.to_be_bytes());
        control.write_all(&bound).unwrap();

        let mut data = [0; 256];
        let (len, sender) = relay.recv_from(&mut data).unwrap();
        let host_len = usize::from(data[4]);
        let body = 7 + host_len;
        assert_eq!(&data[..4], &[0, 0, 0, 3]);
        assert_eq!(&data[5..5 + host_len], b"stun.test");
        assert_eq!(&data[body - 2..body], &3478u16.to_be_bytes());
        assert_eq!(&data[body..body + 2], &[0, 1]);
        assert_eq!(len, body + 20);
        relay.send_to(&data[..len], sender).unwrap(); // An echo is not a STUN response.
        data[body] = 1;
        data[body + 3] = 4;
        relay.send_to(&data[..len], sender).unwrap(); // Truncated attributes.
        data[body + 3] = 0;
        relay.send_to(&data[..len], sender).unwrap();
    });

    assert!(test_udp(address, "stun.test", 3478).is_ok());
    server.join().unwrap();
}

#[test]
fn rejects_proxy_requiring_password() {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = proxy.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut client, _) = proxy.accept().unwrap();
        let mut hello = [0; 3];
        client.read_exact(&mut hello).unwrap();
        client.write_all(&[5, 2]).unwrap();
    });
    assert!(run_check(address, CHECKS[0]).is_err());
    server.join().unwrap();
}

#[test]
#[ignore = "requires an IPv6-capable SOCKS5 upstream"]
fn live_ipv6_through_incy() {
    let proxy = "127.0.0.1:10808".parse().unwrap();
    let test = CHECKS.iter().find(|c| c.is_ipv6()).unwrap();
    run_check(proxy, *test).unwrap();
}

#[test]
#[ignore = "requires the local HTTP CONNECT proxy on port 10808"]
fn live_http_discord_through_incy() {
    use drover_next::proxy::{Protocol, Proxy};
    let mut proxy = Proxy::socks("127.0.0.1:10808".parse().unwrap());
    proxy.protocol = Protocol::Http;
    for check in CHECKS.into_iter().filter(|c| c.supported(proxy.protocol)) {
        let result = check.run(&proxy);
        println!("{}: {result:?}", check.title);
        if !check.is_ipv6() {
            result.unwrap();
        }
    }
}
