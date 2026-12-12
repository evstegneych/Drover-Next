pub mod dashboard;
pub mod diagnostics;
#[cfg(windows)]
pub mod engine;
pub mod locale;
#[cfg(all(windows, feature = "wfp-experimental"))]
pub mod routing;
pub mod setup;
#[cfg(all(windows, feature = "wfp-experimental"))]
pub mod tunnel;
#[cfg(windows)]
pub mod windows_status;

pub mod proxy;

#[cfg(windows)]
pub mod connections;
#[cfg(windows)]
pub mod discord;
#[cfg(windows)]
pub mod observation;
#[cfg(windows)]
pub mod relay;
pub mod traffic;
