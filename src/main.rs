mod native;
mod policy;

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tun2proxy::CancellationToken;
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::ServiceControlHandlerResult;
use windows_service::{define_windows_service, service_control_handler, service_dispatcher};

const SERVICE: &str = "DroverNext";
const PROXY: &str = "127.0.0.1:10808";

define_windows_service!(service_entry, service_main);

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    let argv: Vec<_> = args.collect();
    match command.as_deref().and_then(|value| value.to_str()) {
        Some("driver-check") if argv.is_empty() => {
            native::check()?;
            println!("Drover Next WFP driver opened successfully");
        }
        Some("probe") if argv.len() <= 1 => {
            let proxy = parse_proxy(argv.first())?;
            runtime()?.block_on(probe(proxy))?;
            println!("SOCKS5 CONNECT and UDP ASSOCIATE accepted at {proxy}");
        }
        Some("service") => service_dispatcher::start(SERVICE, service_entry)?,
        Some("run") => {
            let (root, proxy) = configuration(&argv)?;
            logger(None)?;
            runtime()?.block_on(async {
                let stop = CancellationToken::new();
                let signal = tokio::spawn({
                    let stop = stop.clone();
                    async move {
                        let _ = tokio::signal::ctrl_c().await;
                        stop.cancel();
                    }
                });
                let (ready, waiting) = oneshot::channel();
                let notification = tokio::spawn(async move {
                    if waiting.await.is_ok() {
                        log::info!("WFP capture ready. SOCKS5 upstream: {proxy}");
                    }
                });
                let result = native::run(root, proxy, stop, ready).await;
                signal.abort();
                let _ = notification.await;
                result
            })?;
        }
        _ => {
            eprintln!("Usage: drover-next run <Discord-directory> [SOCKS5-ip:port]");
            eprintln!("       drover-next probe [SOCKS5-ip:port]");
            eprintln!("       drover-next driver-check");
        }
    }
    Ok(())
}

fn executable_dir() -> Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .context("find executable directory")?
        .to_owned())
}

fn parse_proxy(value: Option<&OsString>) -> Result<SocketAddr> {
    value
        .map_or(PROXY, |value| value.to_str().unwrap_or_default())
        .parse()
        .context("expected SOCKS5 address as IP:port")
}

fn configuration(args: &[OsString]) -> Result<(PathBuf, SocketAddr)> {
    let [path, rest @ ..] = args else {
        bail!("provide the installation directory for Discord")
    };
    if rest.len() > 1 {
        bail!("expected a Discord directory and at most one SOCKS5 address");
    }
    let root = PathBuf::from(path);
    if !root.is_absolute() || !root.is_dir() {
        bail!(
            "Discord directory is not an existing absolute path: {}",
            root.display()
        );
    }
    Ok((root, parse_proxy(rest.first())?))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()?)
}

async fn probe(proxy: SocketAddr) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(8), async {
        for request in [
            vec![
                5, 1, 0, 3, 11, b'd', b'i', b's', b'c', b'o', b'r', b'd', b'.', b'c', b'o', b'm',
                1, 187,
            ],
            vec![5, 3, 0, 1, 0, 0, 0, 0, 0, 0],
        ] {
            let mut socket = TcpStream::connect(proxy).await?;
            socket.write_all(&[5, 1, 0]).await?;
            let mut greeting = [0; 2];
            socket.read_exact(&mut greeting).await?;
            if greeting != [5, 0] {
                bail!("SOCKS5 endpoint requires authentication or refused SOCKS5");
            }
            socket.write_all(&request).await?;
            let mut header = [0; 4];
            socket.read_exact(&mut header).await?;
            if header[..3] != [5, 0, 0] {
                bail!(
                    "SOCKS5 command {} refused with status {}",
                    request[1],
                    header[1]
                );
            }
            let addr_len = match header[3] {
                1 => 4,
                3 => socket.read_u8().await? as usize,
                4 => 16,
                _ => bail!("invalid SOCKS5 address type"),
            };
            socket.read_exact(&mut vec![0; addr_len + 2]).await?;
        }
        Ok(())
    })
    .await
    .context("SOCKS5 probe timed out")?
}

fn service_main(_scm_args: Vec<OsString>) {
    let dir = executable_dir();
    if let Ok(dir) = &dir {
        let _ = logger(Some(&dir.join("drover-next.log")));
    }
    if let Err(error) = run_service() {
        log::error!("{error:#}");
    }
}

fn run_service() -> Result<()> {
    let stop = CancellationToken::new();
    let handler = service_control_handler::register(SERVICE, {
        let stop = stop.clone();
        move |event| match event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop.cancel();
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    })?;
    handler.set_service_status(status(ServiceState::StartPending, 0))?;
    let result = (|| {
        let (root, proxy) = configuration(&std::env::args_os().skip(2).collect::<Vec<_>>())?;
        runtime()?.block_on(async {
            let (ready, waiting) = oneshot::channel();
            let mut worker = tokio::spawn(native::run(root, proxy, stop.clone(), ready));
            if waiting.await.is_err() {
                return worker.await.context("WFP startup task")?;
            }
            log::info!("WFP capture ready. SOCKS5 upstream: {proxy}");
            if let Err(error) = handler.set_service_status(status(ServiceState::Running, 0)) {
                stop.cancel();
                let _ = worker.await;
                return Err(error.into());
            }
            tokio::select! {
                result = &mut worker => result.context("WFP service task")?,
                _ = stop.cancelled() => {
                    let _ = handler.set_service_status(status(ServiceState::StopPending, 0));
                    worker.await.context("WFP shutdown task")?
                }
            }
        })
    })();
    if let Err(error) = &result {
        log::error!("Service stopped: {error:#}");
    }
    handler.set_service_status(status(
        ServiceState::Stopped,
        if result.is_ok() { 0 } else { 1 },
    ))?;
    result
}

fn status(state: ServiceState, exit: u32) -> ServiceStatus {
    let pending = matches!(
        state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if state == ServiceState::Running {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: if exit == 0 {
            ServiceExitCode::Win32(0)
        } else {
            ServiceExitCode::ServiceSpecific(exit)
        },
        checkpoint: u32::from(pending),
        wait_hint: if pending {
            Duration::from_secs(15)
        } else {
            Duration::ZERO
        },
        process_id: None,
    }
}

struct Logger(Option<Mutex<File>>);

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info
            && (metadata.target().starts_with("drover_next")
                || metadata.level() <= log::Level::Warn)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let message = format!("{now} {} {}\n", record.level(), record.args());
        match &self.0 {
            Some(file) => {
                let _ = file.lock().unwrap().write_all(message.as_bytes());
            }
            None => eprint!("{message}"),
        }
    }

    fn flush(&self) {}
}

fn logger(file: Option<&Path>) -> Result<()> {
    let file = file
        .map(|path| OpenOptions::new().append(true).create(true).open(path))
        .transpose()?;
    log::set_boxed_logger(Box::new(Logger(file.map(Mutex::new))))?;
    log::set_max_level(log::LevelFilter::Info);
    Ok(())
}
