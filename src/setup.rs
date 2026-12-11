use crate::locale::tr;
use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

const RULE_ID: &str = "drover-next-discord";

pub fn configured_address(config: &Value) -> Option<SocketAddr> {
    let rule = config["proxies"]
        .as_array()?
        .iter()
        .find(|rule| rule["id"].as_str() == Some(RULE_ID))?;
    rule["socks5ProxyEndpoint"].as_str()?.parse().ok()
}

pub fn rule_enabled(config: &Value) -> Option<bool> {
    let rule = config["proxies"]
        .as_array()?
        .iter()
        .find(|rule| rule["id"].as_str() == Some(RULE_ID))?;
    Some(match &rule["enabled"] {
        Value::Bool(value) => *value,
        Value::String(value) => !value.trim().eq_ignore_ascii_case("false"),
        _ => true,
    })
}

pub fn has_other_rules(config: &Value) -> bool {
    config["proxies"].as_array().is_some_and(|rules| {
        rules
            .iter()
            .any(|rule| rule["id"].as_str() != Some(RULE_ID))
    })
}

pub fn set_rule_enabled(config: &mut Value, enabled: bool) {
    if let Some(rule) = config["proxies"].as_array_mut().and_then(|rules| {
        rules
            .iter_mut()
            .find(|rule| rule["id"].as_str() == Some(RULE_ID))
    }) {
        rule["enabled"] = Value::Bool(enabled);
    }
}

pub fn configure(existing: Option<Value>, root: &Path, proxy: SocketAddr) -> Result<Value> {
    let path = root.to_str().context(tr(
        "Путь Discord содержит неподдерживаемые символы",
        "Discord path contains unsupported characters",
    ))?;
    let path = path.trim_end_matches(['\\', '/']);
    ensure!(
        root.is_absolute()
            && root
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("Discord"))
            && !path.contains(['*', '?']),
        tr(
            "Укажи абсолютный путь к папке Discord",
            "Provide an absolute path to the Discord folder"
        )
    );
    ensure!(
        matches!(proxy.ip(), std::net::IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast())
            && proxy.port() != 0,
        tr(
            "ProxiFyre требуется IPv4-адрес SOCKS5",
            "ProxiFyre needs an IPv4 SOCKS5 endpoint"
        )
    );

    let mut config =
        existing.unwrap_or_else(|| json!({"logLevel":"Error", "bypassLan":false, "proxies":[]}));
    // LAN bypass is global. Never change it for unrelated rules.
    if rule_enabled(&config).is_some() && !has_other_rules(&config) {
        config["bypassLan"] = json!(false);
    }
    let object = config.as_object_mut().context(tr(
        "Настройки ProxiFyre должны быть объектом JSON",
        "ProxiFyre configuration must be a JSON object",
    ))?;
    let proxies = object
        .entry("proxies")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context(tr(
            "Список прокси ProxiFyre должен быть массивом JSON",
            "ProxiFyre proxies must be a JSON array",
        ))?;
    let apps = [format!(r"{path}\**")];
    proxies.retain(|rule| rule["id"].as_str() != Some(RULE_ID));
    proxies.insert(
        0,
        json!({
            "id": RULE_ID,
            "appNames": apps,
            "socks5ProxyEndpoint": proxy.to_string(),
            "socks5Transport": "TCP",
            "supportedProtocols": ["TCP", "UDP"],
            "supportedAddressFamilies": ["IPv4", "IPv6"],
        }),
    );
    Ok(config)
}

pub fn needs_update(config: &Value, root: &Path) -> bool {
    let Some(proxy) = configured_address(config) else {
        return rule_enabled(config).is_some();
    };
    let Ok(mut expected) = configure(Some(config.clone()), root, proxy) else {
        return true;
    };
    if let Some(flag) = config["proxies"][0].get("enabled") {
        expected["proxies"][0]["enabled"] = flag.clone();
    }
    expected != *config
}

pub fn remove_rule(config: &mut Value) -> Result<()> {
    ensure!(
        !dns_uses_rule(config),
        tr(
            "Сначала выбери другой прокси для DNS в ProxiFyre",
            "Select another DNS proxy in ProxiFyre first"
        )
    );
    if let Some(rules) = config["proxies"].as_array_mut() {
        rules.retain(|rule| rule["id"].as_str() != Some(RULE_ID));
    }
    Ok(())
}

pub fn dns_uses_rule(config: &Value) -> bool {
    config["dns"]["mode"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("proxy"))
        && config["dns"]["proxyId"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(RULE_ID))
}

pub fn exclusive_endpoint(config: &Value, address: SocketAddr) -> bool {
    config["proxies"].as_array().is_some_and(|rules| {
        rules
            .iter()
            .filter(|rule| {
                rule["socks5ProxyEndpoint"]
                    .as_str()
                    .and_then(|s| s.parse::<SocketAddr>().ok())
                    == Some(address)
            })
            .count()
            == 1
    }) && !dns_uses_rule(config)
}
