//! Live results describe the installed rule. Active tests always use the form
//! and are intentionally excluded from the service's counters.
use anyhow::Result;
use std::net::SocketAddr;
use std::path::Path;

use crate::connections::{self, Connections};
use crate::dashboard::proxy_candidates;
use crate::engine::Snapshot;
use crate::proxy::{Protocol, Proxy};
use crate::traffic::Traffic;
use crate::windows_status::{system_proxy, uses_pac};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemProxy {
    #[default]
    Off,
    Same,
    Different(SocketAddr),
    Dynamic,
    Unknown,
}

impl SystemProxy {
    pub fn classify(raw: Option<&str>, pac: bool, expected: SocketAddr) -> Self {
        if pac {
            return Self::Dynamic;
        }
        let Some(settings) = raw else {
            return Self::Off;
        };
        let candidates = proxy_candidates(settings);
        if candidates.is_empty() {
            return Self::Unknown;
        }

        for candidate in candidates {
            let Some(addr) = candidate.address() else {
                return Self::Unknown;
            };
            if addr != expected {
                return Self::Different(addr);
            }
        }
        Self::Same
    }
}

#[derive(Default)]
pub struct Live {
    pub discord_open: bool,
    pub other_install: bool,
    pub unverified: bool,
    pub system: SystemProxy,
    pub saved: Option<SocketAddr>,
    pub protocol: Protocol,
    pub different: bool,
    pub running: bool,
    pub needs_update: bool,
    pub limited: bool,
    pub traffic: Option<Traffic>,
    pub sockets: Connections,
}

impl Live {
    pub fn read(root: &Path, form: &Proxy) -> Result<Self> {
        let snapshot = Snapshot::load(root)?;
        let saved = snapshot.proxy.as_ref().map(|p| p.endpoint);
        let target = saved.unwrap_or(form.endpoint);
        let different = snapshot.proxy.as_ref().is_some_and(|p| p != form);
        let raw = system_proxy();
        let pac = uses_pac();
        let system = match (&raw, pac) {
            (Ok(value), Ok(auto)) => SystemProxy::classify(value.as_deref(), auto, target),
            _ => SystemProxy::Unknown,
        };
        let others = raw
            .unwrap_or_default()
            .into_iter()
            .flat_map(|s| proxy_candidates(&s))
            .filter_map(|c| c.address())
            .collect::<Vec<_>>();
        let detected = crate::discord::Detection::scan(Some(crate::discord::Selection {
            root: root.to_path_buf(),
            manual: true,
        }))?;
        let pids = detected.pids;
        let sockets = connections::observe(&pids, target, &others)?;
        let traffic = if snapshot.running() && !snapshot.repair {
            snapshot
                .route
                .as_ref()
                .and_then(|route| route.traffic().ok())
        } else {
            None
        };
        Ok(Self {
            discord_open: !pids.is_empty(),
            other_install: detected.elsewhere,
            unverified: detected.unverified,
            system,
            saved,
            protocol: snapshot
                .proxy
                .as_ref()
                .map_or(form.protocol, |p| p.protocol),
            different,
            running: snapshot.running(),
            needs_update: snapshot.repair,
            limited: snapshot.limited,
            traffic,
            sockets,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flags_an_alternate_http_route_even_if_socks_matches() {
        let addr = "127.0.0.1:10808".parse().unwrap();
        assert_eq!(SystemProxy::classify(None, false, addr), SystemProxy::Off);
        assert_eq!(
            SystemProxy::classify(
                Some("http=localhost:10808;https=127.0.0.1:10808"),
                false,
                addr
            ),
            SystemProxy::Same
        );
        assert_eq!(
            SystemProxy::classify(
                Some("socks=127.0.0.1:10808;http=127.0.0.1:8000"),
                false,
                addr
            ),
            SystemProxy::Different("127.0.0.1:8000".parse().unwrap())
        );
        assert_eq!(
            SystemProxy::classify(None, true, addr),
            SystemProxy::Dynamic
        );
        assert_eq!(
            SystemProxy::classify(Some("http=foo.invalid:8000"), false, addr),
            SystemProxy::Unknown
        );
    }
}
