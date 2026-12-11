use drover_next::dashboard::{DiscordClient, discord_client, proxy_candidates};
use std::path::Path;

#[test]
fn discovers_the_socks_candidate_before_http_and_keeps_mixed_proxy_usable() {
    let candidates = proxy_candidates("http=127.0.0.1:8080;https=wrong;socks=127.0.0.1:10808");
    assert_eq!(
        candidates
            .into_iter()
            .map(|value| (value.host, value.port))
            .collect::<Vec<_>>(),
        vec![("127.0.0.1".into(), 10808), ("127.0.0.1".into(), 8080)]
    );
    assert_eq!(proxy_candidates("127.0.0.1:10808")[0].port, 10808);
    assert!(proxy_candidates("https://example.com/auto.pac;127.0.0.1:0").is_empty());
}

#[test]
fn identifies_discord_and_phoenix_from_versioned_image_paths() {
    assert_eq!(
        discord_client(Path::new(
            r"C:\Users\Me\AppData\Local\Discord\phoenix-2.0.101321\Discord.exe"
        )),
        Some(DiscordClient::Phoenix)
    );
    assert_eq!(
        discord_client(Path::new(
            r"C:\Users\Me\AppData\Local\Discord\APP-1.0.9273\Discord.exe"
        )),
        Some(DiscordClient::Classic)
    );
    assert_eq!(
        discord_client(Path::new(r"C:\Users\Me\AppData\Local\Discord\Discord.exe")),
        Some(DiscordClient::Unknown)
    );
    assert_eq!(
        discord_client(Path::new(
            r"C:\Users\Me\AppData\Local\Discord\phoenix-2.0.101321\Update.exe"
        )),
        None
    );
}

#[test]
fn imports_windows_proxy_without_contacting_it() {
    use drover_next::dashboard::{import_proxy, proxy_address};
    use drover_next::proxy::Protocol;
    assert!(
        import_proxy("socks=127.0.0.1:10808;http=localhost:8080")
            .unwrap()
            .protocol
            == Protocol::Socks5
    );
    assert!(import_proxy("http=127.0.0.1:10808").unwrap().protocol == Protocol::Http);
    assert!(import_proxy("127.0.0.1:10808").unwrap().protocol == Protocol::Socks5);
    assert_eq!(
        import_proxy("socks=[::1]:3133").unwrap().endpoint,
        "[::1]:3133".parse().unwrap()
    );
    assert_eq!(
        proxy_address("::1", "1234").unwrap(),
        "[::1]:1234".parse().unwrap()
    );
    assert!(proxy_address("::", "100").is_err());
    assert!(proxy_address("224.0.0.1", "100").is_err());
    assert!(proxy_address("127.0.0.1", "0").is_err());
    assert!(import_proxy("http://user:password@192.0.2.1:8080").is_err());
}
