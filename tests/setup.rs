use drover_next::setup::{configure, has_other_rules, rule_enabled, set_rule_enabled};
use serde_json::json;
use std::path::Path;

#[test]
fn fresh_configuration_targets_only_discord_legacy_and_phoenix() {
    let result = configure(
        None,
        Path::new(r"C:\Users\Tester\AppData\Local\Discord"),
        "127.0.0.1:10808".parse().unwrap(),
    )
    .unwrap();
    let rule = &result["proxies"][0];
    let names = rule["appNames"].as_array().unwrap();
    assert_eq!(
        names,
        &vec![json!(r"C:\Users\Tester\AppData\Local\Discord\**")]
    );
    assert_eq!(result["bypassLan"], false);
    assert_eq!(rule["supportedAddressFamilies"], json!(["IPv4", "IPv6"]));
    assert_eq!(rule["socks5ProxyEndpoint"], "127.0.0.1:10808");
    assert_eq!(rule["supportedProtocols"], json!(["TCP", "UDP"]));
    assert!(result.get("dns").is_none());
}

#[test]
fn updating_is_idempotent_and_preserves_existing_proxy_rules() {
    let root = Path::new(r"C:\Users\Tester\AppData\Local\Discord");
    let proxy = "127.0.0.1:10808".parse().unwrap();
    let existing = json!({"proxies": [{"appNames":["browser.exe"],"socks5ProxyEndpoint":"10.0.0.7:3128"}], "excludes":["game.exe"]});
    let result = configure(Some(existing.clone()), root, proxy).unwrap();
    assert_eq!(result["proxies"][1], existing["proxies"][0]);
    assert_eq!(result["excludes"], existing["excludes"]);
    assert_eq!(
        configure(Some(result.clone()), root, proxy).unwrap(),
        result
    );
}

#[test]
fn pausing_discord_leaves_other_service_rules_enabled() {
    let root = Path::new(r"C:\Users\Tester\AppData\Local\Discord");
    let proxy = "127.0.0.1:10808".parse().unwrap();
    let existing = json!({"proxies": [{"id":"other","appNames":["browser.exe"],"socks5ProxyEndpoint":"10.0.0.7:3128"}]});
    let mut result = configure(Some(existing.clone()), root, proxy).unwrap();
    assert!(has_other_rules(&result));
    assert_eq!(rule_enabled(&result), Some(true));
    set_rule_enabled(&mut result, false);
    assert_eq!(rule_enabled(&result), Some(false));
    assert_eq!(result["proxies"][1], existing["proxies"][0]);
    assert_eq!(rule_enabled(&existing), None);
}

#[test]
fn upgrade_detects_old_rules_even_with_same_address() {
    use drover_next::setup::needs_update;
    let root = Path::new(r"C:\Users\Tester\AppData\Local\Discord");
    let proxy = "127.0.0.1:10808".parse().unwrap();
    let mut config = configure(None, root, proxy).unwrap();
    config["proxies"][0]["enabled"] = json!("false");
    assert_eq!(rule_enabled(&config), Some(false));
    assert!(!needs_update(&config, root));
    config["proxies"][0]["appNames"] = json!(["Discord.exe"]);
    config["bypassLan"] = json!(true);
    assert!(needs_update(&config, root));
    assert_eq!(
        configure(Some(config.clone()), root, proxy).unwrap()["bypassLan"],
        false
    );
    config["proxies"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"other"}));
    assert_eq!(
        configure(Some(config), root, proxy).unwrap()["bypassLan"],
        true
    );
    assert!(configure(None, Path::new(r"C:\"), proxy).is_err());
    assert!(configure(None, root, "0.0.0.0:80".parse().unwrap()).is_err());
}

#[test]
fn removal_preserves_foreign_rules_and_global_settings() {
    use drover_next::setup::remove_rule;
    let original = json!({"proxies":[{"id":"other","appNames":["browser.exe"],"socks5ProxyEndpoint":"10.20.30.40:80"}],
        "bypassLan":true,"excludes":["other.exe"],"logLevel":"Info","dns":{"mode":"Proxy","proxyId":"other"}});
    let mut settings = configure(
        Some(original.clone()),
        Path::new(r"C:\Local\Discord"),
        "127.0.0.1:31123".parse().unwrap(),
    )
    .unwrap();
    remove_rule(&mut settings).unwrap();
    assert_eq!(settings, original);
    remove_rule(&mut settings).unwrap();
    assert_eq!(settings, original);
}

#[test]
fn dns_and_shared_routes_block_ambiguous_measurements() {
    use drover_next::setup::{exclusive_endpoint, remove_rule};
    let address = "127.0.0.1:38123".parse().unwrap();
    let mut settings = configure(None, Path::new(r"C:\Local\Discord"), address).unwrap();
    assert!(exclusive_endpoint(&settings, address));
    settings["dns"] = json!({"mode":"Proxy","proxyId":"DROVER-NEXT-DISCORD"});
    let backup = settings.clone();
    assert!(!exclusive_endpoint(&settings, address));
    assert!(remove_rule(&mut settings).is_err());
    assert_eq!(settings, backup);
    settings["dns"] = json!({"mode":"Direct"});
    settings["proxies"].as_array_mut().unwrap().push(
        json!({"id":"other","appNames":["browser.exe"],"socks5ProxyEndpoint":address.to_string()}),
    );
    assert!(!exclusive_endpoint(&settings, address));
}
