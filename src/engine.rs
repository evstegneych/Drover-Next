mod profile;
mod worker;
use crate::locale::tr;
use crate::proxy::Proxy;
use crate::relay::{Route, SERVICE};
use crate::setup::{dns_uses_rule, exclusive_endpoint, remove_rule};
use crate::tr_format;
pub use profile::Request;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null;
use std::time::{Duration, Instant};
pub use worker::dispatch;

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use windows_service::service::{Service, ServiceAccess, ServiceStartType, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{
    ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_OPEN_REPARSE_POINT, GetFileVersionInfoSizeW, GetFileVersionInfoW, MoveFileExW,
    OPEN_ALWAYS, ReplaceFileW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, SERVICE_AUTO_START, SERVICE_DEMAND_START, SERVICE_DISABLED,
    SERVICE_NO_CHANGE,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFilesX64, SHGetKnownFolderPath};
use windows_sys::core::w;

use crate::setup::{
    configure, configured_address, has_other_rules, rule_enabled, set_rule_enabled,
};

pub const ENGINE: &str = "ProxiFyreService";
const DOWNLOAD: &str = "https://github.com/wiresock/proxifyre/releases/download/v2.10.0/ProxiFyre-2.10.0-win-x64-setup.exe";
const SHA256: &str = "b8e2dcbb63845fe951e20849d649fba51b3c9b049b02f49d844a902975cd09e7";
const INSTALLER_SIZE: u64 = 3_023_638;
pub const DEFAULT_PROXY: &str = "127.0.0.1:10808";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ServiceStatus {
    #[default]
    Unknown,
    Missing,
    Stopped {
        automatic: bool,
    },
    Running {
        automatic: bool,
    },
    Paused,
    Transitioning,
}

fn service_status(config: &serde_json::Value) -> Result<ServiceStatus> {
    let manager = manager()?;
    let service = match manager.open_service(
        ENGINE,
        ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG,
    ) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            return Ok(ServiceStatus::Missing);
        }
        Err(error) => {
            return Err(error).context(tr(
                "Не удалось прочитать состояние службы",
                "Could not read service status",
            ));
        }
    };
    let automatic = service.query_config()?.start_type == ServiceStartType::AutoStart;
    Ok(match service.query_status()?.current_state {
        ServiceState::Stopped => ServiceStatus::Stopped { automatic },
        ServiceState::Running if rule_enabled(config) == Some(true) => {
            ServiceStatus::Running { automatic }
        }
        ServiceState::Running => ServiceStatus::Paused,
        _ => ServiceStatus::Transitioning,
    })
}

#[derive(Default)]
pub struct Snapshot {
    pub status: ServiceStatus,
    pub proxy: Option<Proxy>,
    pub route: Option<Route>,
    pub repair: bool,
    pub shared: bool,
    pub limited: bool,
    pub rule: bool,
    pub installed: bool,
    pub relay_running: bool,
}
impl Snapshot {
    pub fn running(&self) -> bool {
        matches!(self.status, ServiceStatus::Running { .. })
    }
    pub fn load(root: &Path) -> Result<Self> {
        let file = program_files()?.join("ProxiFyre/app-config.json");
        let config = configuration_bytes(&file)?
            .as_deref()
            .map(parse_config)
            .transpose()?
            .unwrap_or_default();
        let status = service_status(&config)?;
        let shared = has_other_rules(&config);
        let rule = rule_enabled(&config).is_some();
        let address = configured_address(&config);
        let stored = worker::read_panel()?;
        let installed = stored.is_some();
        let relay_running = installed && service_pid(SERVICE).is_ok();
        let route = stored.filter(|r| Some(r.address()) == address);
        let proxy = route
            .as_ref()
            .map(|r| r.proxy.clone())
            .or_else(|| address.map(Proxy::socks));
        let repair = rule
            && (route.as_ref().is_none_or(|r| {
                (!matches!(r.version.as_str(), "0.2.0" | "0.2.1")
                    && r.version != env!("CARGO_PKG_VERSION"))
                    || !exclusive_endpoint(&config, r.address())
            }) || crate::setup::needs_update(&config, root)
                || (matches!(status, ServiceStatus::Running { .. }) && !relay_running));
        let limited = config["bypassLan"].as_bool() == Some(true)
            || config["excludes"].as_array().is_some_and(|a| !a.is_empty());
        Ok(Self {
            status,
            proxy,
            route,
            repair,
            shared,
            limited,
            rule,
            installed,
            relay_running,
        })
    }
}

pub fn saved_selection() -> Result<Option<crate::discord::Selection>> {
    Ok(worker::read_panel()?.and_then(|route| route.discord))
}

pub fn enable(root: &Path, proxy: SocketAddr) -> Result<()> {
    configure_route(
        root,
        Route::new(Proxy::socks(proxy), profile::choose_port()?)?,
        true,
    )
}

pub fn configure_route(root: &Path, mut route: Route, enable: bool) -> Result<()> {
    let _operation = Operation::acquire()?;
    crate::discord::validate(root)?;
    let selection = route
        .discord
        .get_or_insert_with(|| crate::discord::Selection {
            root: root.to_owned(),
            manual: false,
        });
    ensure!(
        selection.root == root,
        tr("Путь Discord изменился", "Discord path changed")
    );
    route.validate()?;
    configure(None, root, route.address())?;
    let manager = manager()?;
    let program_files = program_files()?;
    let service = match manager.open_service(ENGINE, write_access()) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error))
            if enable && error.raw_os_error() == Some(1060) =>
        {
            install_engine(&program_files)?;
            manager.open_service(ENGINE, write_access()).context(tr(
                "После установки не появилась служба ProxiFyre",
                "ProxiFyre service not found after setup",
            ))?
        }
        Err(error) => {
            return Err(error).context(tr(
                "Не удалось открыть службу ProxiFyre",
                "Could not open the ProxiFyre service",
            ));
        }
    };
    let (_, file) = engine_configuration(&service)?;
    let previous = configuration_bytes(&file)?
        .as_deref()
        .map(parse_config)
        .transpose()?
        .unwrap_or_default();
    ensure!(
        !dns_uses_rule(&previous),
        tr(
            "В настройках ProxiFyre для DNS выбери другой прокси",
            "Choose another DNS proxy in ProxiFyre"
        )
    );
    if let Some(old) = worker::read_panel()? {
        ensure!(
            old.address() != route.proxy.endpoint,
            tr(
                "Выбери адрес внешнего прокси",
                "Enter the upstream proxy address"
            )
        );
    }
    let active = enable
        || (service.query_status()?.current_state == ServiceState::Running
            && rule_enabled(&previous) == Some(true));
    worker::install(&route, active, || {
        update(&service, root, route.address(), enable)
    })
}

pub fn disable() -> Result<()> {
    deactivate(false, false)
}

pub fn uninstall(remove_engine: bool) -> Result<()> {
    deactivate(true, remove_engine)
}

fn deactivate(remove: bool, remove_engine: bool) -> Result<()> {
    let _operation = Operation::acquire()?;
    let service = match manager()?.open_service(ENGINE, write_access()) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(1060) => {
            return worker::deactivate(remove);
        }
        Err(e) => return Err(e.into()),
    };
    let (config, file) = engine_configuration(&service)?;
    let state = service.query_status()?.current_state;
    ensure!(
        matches!(state, ServiceState::Running | ServiceState::Stopped),
        tr(
            "Служба меняет состояние, попробуй ещё раз",
            "The service is changing state. Try again"
        )
    );
    let Some(bytes) = configuration_bytes(&file)? else {
        return worker::deactivate(remove);
    };
    let mut settings = parse_config(&bytes)?;
    let shared = has_other_rules(&settings);
    ensure!(
        !remove_engine || (!shared && rule_enabled(&settings).is_some()),
        tr(
            "Нельзя удалить ProxiFyre. Есть другие правила или нет правила Drover",
            "Cannot uninstall ProxiFyre while other rules exist or the Drover rule is missing"
        )
    );
    ensure!(
        !dns_uses_rule(&settings),
        tr(
            "Для DNS в ProxiFyre выбери другой прокси",
            "Choose another DNS proxy in ProxiFyre"
        )
    );
    let installer = if remove_engine {
        Some(uninstall_package()?)
    } else {
        None
    };
    if rule_enabled(&settings).is_some() {
        if remove {
            remove_rule(&mut settings)?;
        } else {
            set_rule_enabled(&mut settings, false);
        }
        if shared {
            replace_running_config(&service, &file, &bytes, &settings, state)?;
        } else {
            let auto = config.start_type == ServiceStartType::AutoStart;
            if auto {
                set_start_type(&service, SERVICE_DEMAND_START)?;
            }
            let mut stopped = false;
            let result = (|| -> Result<()> {
                if state == ServiceState::Running {
                    stop(&service)?;
                    stopped = true;
                }
                write_config(&file, &serde_json::to_vec_pretty(&settings)?)?;
                Ok(())
            })();
            if let Err(e) = result {
                if auto {
                    set_start_type(&service, SERVICE_AUTO_START)?;
                }
                if stopped {
                    service.start::<OsString>(&[])?;
                }
                return Err(e);
            }
        }
    }
    drop(service);
    worker::deactivate(remove)?;
    if let Some(package) = installer {
        let status = Command::new(&package)
            .args(["/uninstall", "/quiet", "/norestart"])
            .current_dir(package.parent().unwrap())
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        ensure!(
            matches!(status.code(), Some(0 | 3010)),
            tr(
                "Прокси отключён. Заверши удаление ProxiFyre в приложениях Windows",
                "Proxy disabled. Finish removing ProxiFyre in Windows Apps"
            )
        );
    }
    Ok(())
}

// The cached WiX bundle contains the installer engine without its embedded MSI.
// Only invoke the known 2.10.0 bundle after verifying that exact stub.
fn uninstall_package() -> Result<PathBuf> {
    let program_data = known_folder(&windows_sys::Win32::UI::Shell::FOLDERID_ProgramData)?;
    let exe = program_data.join(
        r"Package Cache\{31C751F9-4380-4226-BC3C-1DD90BE13D67}\ProxiFyre-2.10.0-win-x64-setup.exe",
    );
    let mut data = Vec::new();
    File::open(&exe)
        .context(tr(
            "Удали ProxiFyre через список приложений Windows",
            "Uninstall ProxiFyre from Windows Apps",
        ))?
        .take(1_374_296)
        .read_to_end(&mut data)?;
    ensure!(
        format!("{:x}", Sha256::digest(&data))
            == "7bf94687fdb4514da4777075adeefcbc7febad7965f80918fa9e0c86be97bfdc",
        tr(
            "Другая версия установщика. Удали ProxiFyre через список приложений Windows",
            "Different installer version. Uninstall ProxiFyre from Windows Apps"
        )
    );
    Ok(exe)
}

fn update(service: &Service, root: &Path, proxy: SocketAddr, enable: bool) -> Result<()> {
    let (config, file) = engine_configuration(service)?;
    let previous = configuration_bytes(&file)?;
    let old = previous.as_deref().map(parse_config).transpose()?;
    let shared = old.as_ref().is_some_and(has_other_rules);
    let was_enabled = old.as_ref().and_then(rule_enabled).unwrap_or(false);
    let mut updated = configure(old.clone(), root, proxy)?;
    if !enable && !was_enabled {
        set_rule_enabled(&mut updated, false);
    }
    let changed = old.as_ref() != Some(&updated);
    let state = service.query_status()?.current_state;
    ensure!(
        matches!(state, ServiceState::Running | ServiceState::Stopped),
        tr(
            "Служба меняет состояние, попробуй ещё раз",
            "The service is changing state. Try again"
        )
    );
    let was_running = state == ServiceState::Running;
    if changed && was_running {
        stop(service)?;
    }
    let was_disabled = config.start_type == ServiceStartType::Disabled;
    let mut wrote_config = false;
    let mut started = false;
    let result = (|| {
        if changed {
            write_config(&file, &serde_json::to_vec_pretty(&updated)?)?;
            wrote_config = true;
        }
        if enable && was_disabled {
            set_start_type(service, SERVICE_DEMAND_START)?;
        }
        if (enable && !was_running) || (changed && was_running) {
            service.start::<OsString>(&[]).context(tr(
                "Не удалось запустить ProxiFyre",
                "Could not start ProxiFyre",
            ))?;
            started = true;
            wait_for(service, ServiceState::Running)?;
        }
        if enable && !shared && config.start_type != ServiceStartType::AutoStart {
            set_start_type(service, SERVICE_AUTO_START)?;
        }
        Ok(())
    })();
    if result.is_err() {
        if started && service.query_status()?.current_state == ServiceState::Running {
            stop(service)?;
        }
        if wrote_config {
            match previous {
                Some(bytes) => write_config(&file, &bytes)?,
                None => fs::remove_file(&file)?,
            }
        }
        if enable && was_disabled {
            set_start_type(service, SERVICE_DISABLED)?;
        }
        if changed && was_running {
            service.start::<OsString>(&[]).context(tr(
                "Не удалось восстановить предыдущий запуск службы",
                "Could not restore the previous service state",
            ))?;
        }
    }
    result
}

fn engine_configuration(
    service: &Service,
) -> Result<(windows_service::service::ServiceConfig, PathBuf)> {
    let engine = program_files()?.join("ProxiFyre");
    let exe = engine.join("ProxiFyre.exe");
    let file = engine.join("app-config.json");
    let config = service.query_config()?;
    ensure!(
        exe.is_file()
            && config
                .executable_path
                .to_string_lossy()
                .trim_matches('"')
                .eq_ignore_ascii_case(&exe.to_string_lossy()),
        tr_format!(
            "Служба ProxiFyre установлена в нестандартный каталог: {}",
            "ProxiFyre is installed in a nonstandard folder: {}",
            config.executable_path.display()
        )
    );
    validate_engine_version(&exe)?;
    Ok((config, file))
}

fn validate_engine_version(executable: &Path) -> Result<()> {
    let path = wide(executable.as_os_str());
    unsafe {
        let length = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
        ensure!(
            length > 0 && length <= 1024 * 1024,
            tr(
                "Не удалось определить версию ProxiFyre",
                "Could not determine the ProxiFyre version"
            )
        );
        let mut bytes = vec![0u8; length as usize];
        let mut info = std::ptr::null_mut();
        let mut size = 0u32;
        ensure!(
            GetFileVersionInfoW(path.as_ptr(), 0, length, bytes.as_mut_ptr().cast()) != 0
                && VerQueryValueW(bytes.as_ptr().cast(), w!("\\"), &mut info, &mut size) != 0
                && !info.is_null()
                && size as usize >= size_of::<VS_FIXEDFILEINFO>(),
            tr(
                "Не удалось прочитать версию ProxiFyre",
                "Could not read the ProxiFyre version"
            )
        );
        let version = info.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let major = version.dwFileVersionMS >> 16;
        let minor = version.dwFileVersionMS & 0xffff;
        ensure!(
            major == 2 && minor >= 10,
            tr(
                "Нужен ProxiFyre версии 2.10.0 или новее в серии 2.x",
                "ProxiFyre 2.10.0 or later in the 2.x series is required"
            )
        );
    }
    Ok(())
}

fn configuration_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context(tr(
            "Не удалось прочитать настройки ProxiFyre",
            "Could not read ProxiFyre settings",
        )),
    }
}

fn replace_running_config(
    service: &Service,
    file: &Path,
    old: &[u8],
    new: &serde_json::Value,
    state: ServiceState,
) -> Result<()> {
    let new = serde_json::to_vec_pretty(new)?;
    if state == ServiceState::Stopped {
        return write_config(file, &new);
    }
    stop(service)?;
    if let Err(error) = write_config(file, &new) {
        service.start::<OsString>(&[]).context(tr(
            "Не удалось восстановить работу службы",
            "Could not restart the service",
        ))?;
        return Err(error);
    }
    let restart = service
        .start::<OsString>(&[])
        .context(tr(
            "Не удалось запустить ProxiFyre",
            "Could not start ProxiFyre",
        ))
        .and_then(|()| wait_for(service, ServiceState::Running));
    if let Err(error) = restart {
        let current = service.query_status()?.current_state;
        if current == ServiceState::Running {
            stop(service)?;
        }
        write_config(file, old)?;
        if service.query_status()?.current_state == ServiceState::Stopped {
            service.start::<OsString>(&[]).context(tr(
                "Не удалось восстановить прежние правила службы",
                "Could not restore the previous service rules",
            ))?;
        }
        return Err(error).context(tr(
            "Не удалось применить правила службы",
            "Could not apply the service rules",
        ));
    }
    Ok(())
}

fn parse_config(bytes: &[u8]) -> Result<serde_json::Value> {
    serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).context(tr(
        "Конфигурация ProxiFyre повреждена",
        "Invalid ProxiFyre configuration",
    ))
}

pub fn service_pid(name: &str) -> Result<u32> {
    manager()?
        .open_service(name, ServiceAccess::QUERY_STATUS)?
        .query_status()?
        .process_id
        .context(tr("Служба не запущена", "Service is not running"))
}

fn manager() -> Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT).context(tr(
        "Не удалось открыть диспетчер служб Windows",
        "Could not open Windows Service Control Manager",
    ))
}

fn write_access() -> ServiceAccess {
    ServiceAccess::QUERY_STATUS
        | ServiceAccess::QUERY_CONFIG
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::START
        | ServiceAccess::STOP
}

fn program_files() -> Result<PathBuf> {
    known_folder(&FOLDERID_ProgramFilesX64)
}
fn known_folder(folder: &windows_sys::core::GUID) -> Result<PathBuf> {
    let mut raw = std::ptr::null_mut();
    let result = unsafe { SHGetKnownFolderPath(folder, 0, std::ptr::null_mut(), &mut raw) };
    if result < 0 || raw.is_null() {
        unsafe { CoTaskMemFree(raw.cast()) };
        bail!(tr_format!(
            "Не удалось получить системный каталог Program Files (0x{:08x})",
            "Could not locate Program Files (0x{:08x})",
            result as u32
        ));
    }
    let path = unsafe {
        let length = (0..).take_while(|offset| *raw.add(*offset) != 0).count();
        let value = OsString::from_wide(std::slice::from_raw_parts(raw, length));
        CoTaskMemFree(raw.cast());
        PathBuf::from(value)
    };
    Ok(path)
}

fn set_start_type(service: &Service, start_type: u32) -> Result<()> {
    // Keep every SCM property except the startup type.
    let result = unsafe {
        ChangeServiceConfigW(
            service.raw_handle(),
            SERVICE_NO_CHANGE,
            start_type,
            SERVICE_NO_CHANGE,
            null(),
            null(),
            std::ptr::null_mut(),
            null(),
            null(),
            null(),
            null(),
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error()).context(tr(
            "Не удалось изменить автозапуск службы",
            "Could not update service startup settings",
        ));
    }
    Ok(())
}

fn stop(service: &Service) -> Result<()> {
    service.stop().context(tr(
        "Не удалось остановить службу",
        "Could not stop the service",
    ))?;
    wait_for(service, ServiceState::Stopped)
}

struct Operation {
    _lock: File,
}

impl Operation {
    fn acquire() -> Result<Self> {
        let path = program_files()?.join("DroverNext.service.lock");
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            match protected_file(&path, OPEN_ALWAYS) {
                Ok(lock) => return Ok(Self { _lock: lock }),
                Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                    if Instant::now() >= deadline {
                        bail!(tr(
                            "Другая операция со службой ещё выполняется",
                            "Another service operation is in progress"
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                Err(error) => {
                    return Err(error).context(tr(
                        "Не удалось взять блокировку службы",
                        "Could not lock the service",
                    ));
                }
            }
        }
    }
}

fn protected_file(path: &Path, disposition: u32) -> io::Result<File> {
    secured_file(path, disposition, w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)"))
}
fn secured_file(path: &Path, disposition: u32, acl: *const u16) -> io::Result<File> {
    let name = wide(path.as_os_str());
    unsafe {
        let mut descriptor = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl,
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // The serialized operation lock should not leave a file after uninstall.
        let locking = disposition == OPEN_ALWAYS;
        let handle = CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE | if locking { DELETE } else { 0 },
            0,
            &attributes,
            disposition,
            FILE_ATTRIBUTE_NORMAL
                | FILE_FLAG_OPEN_REPARSE_POINT
                | if locking {
                    FILE_FLAG_DELETE_ON_CLOSE
                } else {
                    0
                },
            std::ptr::null_mut(),
        );
        let opened = if handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(File::from(OwnedHandle::from_raw_handle(handle)))
        };
        LocalFree(descriptor);
        opened
    }
}

fn install_engine(program_files: &Path) -> Result<()> {
    let stage = program_files.join(format!("Drover Next Setup {}", std::process::id()));
    match fs::create_dir(&stage) {
        Ok(()) => {}
        Err(error) => {
            return Err(error).with_context(|| {
                tr_format!(
                    "Не удалось создать защищённый каталог установки {}",
                    "Could not create the protected installation folder {}",
                    stage.display()
                )
            });
        }
    }
    let installer = stage.join("ProxiFyre-setup.exe");
    let log = stage.join("ProxiFyre-setup.log");
    let result = (|| {
        let output = Command::new(system_executable("curl.exe")?)
            .args([
                "--disable",
                "--fail",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--silent",
                "--show-error",
                "--max-time",
                "120",
            ])
            .arg("--max-filesize")
            .arg(INSTALLER_SIZE.to_string())
            .arg("--output")
            .arg(&installer)
            .arg(DOWNLOAD)
            .current_dir(&stage)
            .env_remove("CURL_CA_BUNDLE")
            .env_remove("SSL_CERT_FILE")
            .env_remove("SSL_CERT_DIR")
            .env_remove("SSLKEYLOGFILE")
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        ensure!(
            output.status.success(),
            tr_format!(
                "Не удалось скачать ProxiFyre: {}",
                "Could not download ProxiFyre: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        );
        let mut file = File::open(&installer)?;
        ensure!(
            file.metadata()?.len() == INSTALLER_SIZE,
            tr(
                "Размер установщика ProxiFyre не совпал",
                "Installer size mismatch"
            )
        );
        let mut hash = Sha256::new();
        let mut buffer = [0; 32768];
        loop {
            let size = file.read(&mut buffer)?;
            if size == 0 {
                break;
            }
            hash.update(&buffer[..size]);
        }
        ensure!(
            format!("{:x}", hash.finalize()) == SHA256,
            tr(
                "Хеш установщика ProxiFyre не совпал",
                "Installer checksum mismatch"
            )
        );
        drop(file);
        let status = Command::new(&installer)
            .args(["/quiet", "/norestart", "/log"])
            .arg(&log)
            .current_dir(&stage)
            .creation_flags(CREATE_NO_WINDOW)
            .status()?;
        match status.code() {
            Some(0) => Ok(()),
            Some(3010) => bail!(tr(
                "Установка драйвера требует перезагрузки Windows. После неё запусти Drover Next ещё раз.",
                "Restart Windows to complete driver setup, then open Drover Next again."
            )),
            code => bail!(tr_format!(
                "Установка ProxiFyre завершилась с кодом {code:?}. Журнал: {}",
                "ProxiFyre setup returned {code:?}. Log: {}",
                log.display()
            )),
        }
    })();
    let _ = fs::remove_file(&installer);
    if result.is_ok() {
        let _ = fs::remove_file(&log);
        let _ = fs::remove_dir(&stage);
    }
    result
}

fn wait_for(service: &Service, desired: ServiceState) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = service.query_status()?;
        if status.current_state == desired {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline && status.current_state != ServiceState::Stopped,
            tr_format!(
                "Служба ProxiFyre не перешла в состояние {desired:?}: {:?}",
                "ProxiFyre did not reach {desired:?}: {:?}",
                status.exit_code
            )
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn write_config(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("drover-{}.tmp", std::process::id()));
    let replaces_existing = path.try_exists()?;
    let mut file = if replaces_existing {
        protected_file(&temp, CREATE_NEW)?
    } else {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?
    };
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    if !replaces_existing {
        let result = move_new_file(&temp, path);
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        return Ok(result?);
    }
    let backup = path.with_extension(format!("drover-{}.bak", std::process::id()));
    let result = (|| {
        ensure!(
            !backup.try_exists()?,
            tr_format!(
                "Существует резервная копия настроек: {}",
                "A settings backup exists: {}",
                backup.display()
            )
        );
        let destination = wide(path.as_os_str());
        let source = wide(temp.as_os_str());
        let backup_name = wide(backup.as_os_str());
        // ReplaceFileW merges the original security descriptor. The temporary file
        // is private too, so another account cannot read a partially staged update.
        if unsafe {
            ReplaceFileW(
                destination.as_ptr(),
                source.as_ptr(),
                backup_name.as_ptr(),
                0,
                null(),
                null(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            if !path.try_exists()? && backup.try_exists()? {
                move_new_file(&backup, path).with_context(|| {
                    tr_format!(
                        "Не удалось вернуть настройки. Резервная копия: {}",
                        "Could not restore settings. Backup: {}",
                        backup.display()
                    )
                })?;
            }
            return Err(error).context(tr(
                "Не удалось заменить конфигурацию ProxiFyre",
                "Could not replace the ProxiFyre configuration",
            ));
        }
        // On cleanup failure the backup remains protected by the original DACL.
        let _ = fs::remove_file(&backup);
        Ok(())
    })();
    if result.is_err() && path.exists() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn move_new_file(source: &Path, destination: &Path) -> io::Result<()> {
    let source = wide(source.as_os_str());
    let destination = wide(destination.as_os_str());
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn system_executable(name: &str) -> Result<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        length > 0 && length < buffer.len(),
        tr(
            "Не удалось получить системный каталог Windows",
            "Could not find the Windows system directory"
        )
    );
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])).join(name))
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
