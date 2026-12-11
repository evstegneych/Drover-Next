//! Only typed events enter the journal. Never accept arbitrary error strings,
//! configuration values, endpoints or packet contents at this boundary.
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::time::Instant;

use drover_next::engine::ServiceStatus;
use drover_next::observation::{Live, SystemProxy};
use drover_next::proxy::Protocol;
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetSaveFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows_sys::core::w;

const CAPACITY: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Enable,
    Save,
    Disable,
    Uninstall,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum System {
    Off,
    Same,
    Different,
    Dynamic,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Observation {
    discord: bool,
    system: System,
    proxy_connected: bool,
    other_proxy: bool,
    service_data: bool,
    udp_sent: bool,
    udp_received: bool,
    voice_sent: bool,
    voice_received: bool,
    failed_opens: bool,
}

impl From<&Live> for Observation {
    fn from(live: &Live) -> Self {
        let system = match live.system {
            SystemProxy::Off => System::Off,
            SystemProxy::Same => System::Same,
            SystemProxy::Different(_) => System::Different,
            SystemProxy::Dynamic => System::Dynamic,
            SystemProxy::Unknown => System::Unknown,
        };
        let t = live.traffic.unwrap_or_default();
        let recent = |age: Option<u64>| age.is_some_and(|s| s <= 15);
        Self {
            discord: live.discord_open,
            system,
            proxy_connected: live.sockets.to_proxy > 0,
            other_proxy: live.sockets.to_other_system_proxy > 0,
            service_data: live.traffic.is_some(),
            udp_sent: recent(t.sent.udp_age),
            udp_received: recent(t.received.udp_age),
            voice_sent: recent(t.sent.voice_age),
            voice_received: recent(t.received.voice_age),
            failed_opens: t.failures > 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Service(ServiceStatus),
    Auto(Option<Protocol>),
    Started(Operation),
    Finished(bool),
    Diagnostics(Protocol),
    Check(usize, Outcome),
    LiveUnavailable,
    LiveState(Observation),
}

pub struct Journal {
    start: Instant,
    events: VecDeque<(u64, Event)>,
    last_live: Option<Event>,
}

impl Journal {
    pub fn new(service: ServiceStatus) -> Self {
        let mut log = Self {
            start: Instant::now(),
            events: VecDeque::new(),
            last_live: None,
        };
        log.push(Event::Service(service));
        log
    }
    pub fn push(&mut self, event: Event) {
        if matches!(event, Event::Diagnostics(_)) {
            self.last_live = None;
        }
        if self.events.len() == CAPACITY {
            self.events.pop_front();
        }
        self.events
            .push_back((self.start.elapsed().as_secs(), event));
    }
    pub fn observe(&mut self, live: Option<&Live>) {
        let event = live.map_or(Event::LiveUnavailable, |s| Event::LiveState(s.into()));
        if self.last_live != Some(event) {
            self.last_live = Some(event);
            self.push(event);
        }
    }
    pub fn report(&self) -> String {
        let mut out = format!("Drover Next {} | Windows x64\n", env!("CARGO_PKG_VERSION"));
        for (elapsed, event) in &self.events {
            let _ = write!(out, "+{elapsed:04}s  ");
            let _ = match event {
                Event::Service(s) => writeln!(out, "service {s:?}"),
                Event::Auto(found) => {
                    writeln!(out, "auto {}", found.map_or("unavailable", Protocol::label))
                }
                Event::Started(action) => writeln!(out, "action {action:?}"),
                Event::Finished(ok) => writeln!(
                    out,
                    "action {}",
                    if *ok {
                        "completed"
                    } else {
                        "failed or cancelled"
                    }
                ),
                Event::Diagnostics(protocol) => writeln!(out, "diagnostics {}", protocol.label()),
                Event::Check(i, state) => {
                    let name = ["proxy", "api", "gateway", "media", "updates", "udp", "ipv6"]
                        .get(*i)
                        .unwrap_or(&"other");
                    writeln!(out, "check {name} {state:?}")
                }
                Event::LiveUnavailable => writeln!(out, "live data unavailable"),
                Event::LiveState(s) => writeln!(
                    out,
                    "discord={} windows={:?} connected={} other_proxy={}\n        relay={} errors={} udp_out={} udp_in={}\n        voice_out={} voice_in={}",
                    s.discord,
                    s.system,
                    s.proxy_connected,
                    s.other_proxy,
                    s.service_data,
                    s.failed_opens,
                    s.udp_sent,
                    s.udp_received,
                    s.voice_sent,
                    s.voice_received
                ),
            };
        }
        out
    }
}

pub fn save(report: &str) -> io::Result<bool> {
    let mut buffer = vec![0u16; 32768];
    for (dst, src) in buffer.iter_mut().zip("Drover-Next-log.txt".encode_utf16()) {
        *dst = src;
    }
    // The owner is the active panel on this UI thread. The dialog owns no
    // buffers after it returns. Never add support logs to Windows Recent.
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("TXT (*.txt)\0*.txt\0"),
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrDefExt: w!("txt"),
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | OFN_OVERWRITEPROMPT
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return if unsafe { CommDlgExtendedError() } == 0 {
            Ok(false)
        } else {
            Err(io::Error::other("save dialog"))
        };
    }
    let n = buffer
        .iter()
        .position(|v| *v == 0)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..n]));
    write_report(&path, report)?;
    Ok(true)
}

fn write_report(path: &std::path::Path, report: &str) -> io::Result<()> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    std::fs::write(path, report.replace('\n', "\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_drops_addresses_and_repeated_observations() {
        let mut log = Journal::new(ServiceStatus::Unknown);
        let live = Live {
            saved: Some("192.0.2.12:46789".parse().unwrap()),
            system: SystemProxy::Different("[2001:db8::2]:54321".parse().unwrap()),
            ..Live::default()
        };
        for _ in 0..50 {
            log.observe(Some(&live));
        }
        let report = log.report();
        assert_eq!(log.events.len(), 2);
        assert!(report.contains("Different"));
        for sensitive in ["192.0.2.12", "46789", "2001:db8", "54321"] {
            assert!(!report.contains(sensitive));
        }
    }
    #[test]
    fn exported_text_matches_preview() {
        let log = Journal::new(ServiceStatus::Running { automatic: true });
        let file = std::env::temp_dir().join(format!("drover-log-test-{}.txt", std::process::id()));
        assert!(write_report(&file.with_extension("exe"), &log.report()).is_err());
        write_report(&file, &log.report()).unwrap();
        let data = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(file).unwrap();
        assert_eq!(data.replace("\r\n", "\n"), log.report());
    }

    #[test]
    fn journal_is_bounded_and_does_not_store_raw_results() {
        let mut log = Journal::new(ServiceStatus::Unknown);
        for _ in 0..200 {
            log.push(Event::Check(5, Outcome::Failed));
        }
        assert_eq!(log.events.len(), CAPACITY);
        assert!(!log.report().contains("Unknown"));
        assert!(log.report().contains("udp Failed"));
    }
}
