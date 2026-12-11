use drover_next::proxy::{Credentials, Protocol, Proxy, Target, datagram};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn server(protocol: Protocol, auth: bool) -> (TcpListener, Proxy) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = Proxy {
        endpoint: listener.local_addr().unwrap(),
        protocol,
        credentials: auth.then(|| Credentials {
            user: "alice".into(),
            password: "secret".into(),
        }),
    };
    (listener, proxy)
}

async fn header(client: &mut TcpStream) -> String {
    let mut buffer = vec![];
    while !buffer.ends_with(b"\r\n\r\n") {
        buffer.push(client.read_u8().await.unwrap());
        assert!(buffer.len() < 2000);
    }
    String::from_utf8(buffer).unwrap()
}

#[tokio::test]
async fn http_connect_validates_basic_and_keeps_first_tunnel_bytes() {
    for auth in [true, false] {
        let (listener, proxy) = server(Protocol::Http, auth).await;
        let worker =
            tokio::spawn(async move {
                let (mut client, _) = listener.accept().await.unwrap();
                let text = header(&mut client).await;
                assert!(text.starts_with(
                    "CONNECT [2001:db8::1]:443 HTTP/1.1\r\nHost: [2001:db8::1]:443\r\n"
                ));
                assert_eq!(
                    text.contains("Proxy-Authorization: Basic YWxpY2U6c2VjcmV0\r\n"),
                    auth
                );
                assert_eq!(text.contains("Proxy-Authorization:"), auth);
                client
                    .write_all(b"HTTP/1.1 200 OK\r\nProxy-agent: local\r\n\r")
                    .await
                    .unwrap();
                tokio::task::yield_now().await;
                client.write_all(b"\nhello").await.unwrap();
            });
        let mut tunnel = proxy
            .connect(&Target::Ip("[2001:db8::1]:443".parse().unwrap()))
            .await
            .unwrap();
        let mut data = [0; 5];
        tunnel.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"hello");
        worker.await.unwrap();
    }
}

#[tokio::test]
async fn http_rejects_bad_credentials_and_never_tries_direct_udp() {
    let (listener, proxy) = server(Protocol::Http, true).await;
    assert!(proxy.associate().await.is_err());
    let worker = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let _ = header(&mut client).await;
        client
            .write_all(b"HTTP/1.1 407 secret\r\n\r\n")
            .await
            .unwrap();
    });
    let error = proxy.check_login().await.unwrap_err();
    assert!(error.to_string().contains("Basic"));
    assert!(!format!("{error:#}").contains("secret"));
    worker.await.unwrap();
}

async fn login(client: &mut TcpStream) {
    let mut hello = [0; 3];
    client.read_exact(&mut hello).await.unwrap();
    assert_eq!(hello, [5, 1, 2]);
    client.write_all(&[5, 2]).await.unwrap();
    let mut creds = [0; 14];
    client.read_exact(&mut creds).await.unwrap();
    assert_eq!(&creds, b"\x01\x05alice\x06secret");
}

#[tokio::test]
async fn socks_password_is_checked_before_connect_and_udp() {
    for command in [1, 3] {
        let (listener, proxy) = server(Protocol::Socks5, true).await;
        let worker = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            login(&mut client).await;
            client.write_all(&[1, 0]).await.unwrap();
            let mut request = [0; 10];
            client.read_exact(&mut request).await.unwrap();
            assert_eq!(&request[..4], &[5, command, 0, 1]);
            client
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 42, 42])
                .await
                .unwrap();
        });
        if command == 1 {
            proxy
                .connect(&Target::Ip("192.0.2.1:80".parse().unwrap()))
                .await
                .unwrap();
        } else {
            proxy.associate().await.unwrap();
        }
        worker.await.unwrap();
    }
}

#[tokio::test]
async fn socks_password_rejection_and_downgrade_are_errors() {
    for downgrade in [true, false] {
        let (listener, proxy) = server(Protocol::Socks5, true).await;
        let worker = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            if downgrade {
                let mut hello = [0; 3];
                client.read_exact(&mut hello).await.unwrap();
                client.write_all(&[5, 0]).await.unwrap();
            } else {
                login(&mut client).await;
                client.write_all(&[1, 1]).await.unwrap();
            }
        });
        assert!(proxy.check_login().await.is_err());
        worker.await.unwrap();
    }
}

#[test]
fn rejects_bad_proxy_and_invalid_udp_frames() {
    let mut proxy = Proxy::socks("0.0.0.0:0".parse().unwrap());
    assert!(proxy.validate().is_err());
    proxy.endpoint = "127.0.0.1:123".parse().unwrap();
    proxy.credentials = Some(Credentials {
        user: "а".repeat(128),
        password: "123".into(),
    });
    assert!(proxy.validate().is_err());
    assert!(Target::domain("test\r\nX: injected", 443).is_err());
    assert!(datagram(&[0, 0, 1, 1, 127, 0, 0, 1, 1, 1]).is_none());
    assert!(datagram(&[0, 0, 0, 4, 0, 0, 0, 0]).is_none());
    assert!(datagram(&[0, 0, 0, 3, 200, 0, 0, 0]).is_none());
}
