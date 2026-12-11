use crate::locale::tr;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceSidType, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::ServiceControlHandlerResult;
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_control_handler, service_dispatcher};
use windows_sys::Win32::Storage::FileSystem::{CREATE_NEW, FILE_ATTRIBUTE_REPARSE_POINT};
use windows_sys::Win32::System::Services::{SERVICE_AUTO_START, SERVICE_DEMAND_START};
use windows_sys::core::w;

use super::{profile, program_files, set_start_type, stop, wait_for, write_access};
use crate::relay::{self, Route, SERVICE};

const BINARY: &str = "DroverRelay.exe";
const PANEL: &str = "panel.dat";
const SETTINGS: &str = "relay.dat";
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
const FILES: [&str; 3] = [BINARY, PANEL, SETTINGS];

fn folder() -> Result<PathBuf> {
    let dir = program_files()?.join("Drover Next");
    if let Ok(meta) = dir.symlink_metadata() {
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            tr(
                "Проверь каталог установки Drover Next",
                "Check the Drover Next installation folder"
            )
        );
    }
    Ok(dir)
}

pub(super) fn read_panel() -> Result<Option<Route>> {
    super::configuration_bytes(&folder()?.join(PANEL))?
        .as_deref()
        .map(profile::decode)
        .transpose()
}

fn service_access() -> ServiceAccess {
    write_access() | ServiceAccess::DELETE
}

fn existing(dir: &Path) -> Result<Option<Service>> {
    let service = match super::manager()?.open_service(SERVICE, service_access()) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(1060) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let config = service.query_config()?;
    let expected = format!(r#""{}" --relay-service"#, dir.join(BINARY).display());
    ensure!(
        config
            .executable_path
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected)
            && config
                .account_name
                .is_some_and(|n| n.eq_ignore_ascii_case(ACCOUNT)),
        tr(
            "Служба DroverNextRelay имеет другую конфигурацию. Операция отменена",
            "DroverNextRelay has a different configuration. Operation cancelled"
        )
    );
    Ok(Some(service))
}

fn create(dir: &Path) -> Result<Service> {
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let info = ServiceInfo {
        name: SERVICE.into(),
        display_name: "Drover Next · Discord".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand,
        error_control: ServiceErrorControl::Normal,
        executable_path: dir.join(BINARY),
        launch_arguments: vec!["--relay-service".into()],
        dependencies: vec![],
        account_name: Some(ACCOUNT.into()),
        account_password: None,
    };
    let service = manager.create_service(&info, service_access())?;
    let result = (|| -> Result<()> {
        service.set_config_service_sid_info(ServiceSidType::Unrestricted)?;
        service.set_description(tr(
            "Передаёт трафик правила Discord в выбранный прокси. Управляется из Drover Next.",
            "Forwards traffic from the Discord rule to the selected proxy. Managed by Drover Next.",
        ))?;
        service.update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(3600)),
            reboot_msg: None,
            command: None,
            actions: Some(vec![
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(3),
                },
                ServiceAction {
                    action_type: ServiceActionType::Restart,
                    delay: Duration::from_secs(10),
                },
                ServiceAction {
                    action_type: ServiceActionType::None,
                    delay: Duration::ZERO,
                },
            ]),
        })?;
        Ok(())
    })();
    if let Err(e) = result {
        service.delete()?;
        return Err(e);
    }
    Ok(service)
}
fn start(service: &Service) -> Result<()> {
    service.start::<OsString>(&[]).context(tr(
        "Не удалось запустить службу Drover Next",
        "Could not start the Drover Next service",
    ))?;
    wait_for(service, ServiceState::Running).context(tr(
        "Проверь доступ к порту и настройкам службы Drover Next",
        "Check access to the Drover Next service port and settings",
    ))
}

fn stage(dir: &Path, route: &Route) -> Result<()> {
    let output = |name: &str| dir.join(format!("{name}.new"));
    let mut exe = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(output(BINARY))?;
    io::copy(&mut File::open(std::env::current_exe()?)?, &mut exe)?;
    exe.sync_all()?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(output(PANEL))?;
    file.write_all(&profile::seal(route, false)?)?;
    file.sync_all()?;
    // sc.exe showsid DroverNextRelay. Do not grant the shared LocalService group
    // or interactive users read access to a machine-scope DPAPI blob.
    let mut file = super::secured_file(
        &output(SETTINGS),
        CREATE_NEW,
        w!(
            "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GR;;;S-1-5-80-2243831717-2611420332-3806087386-1757484666-1619535563)"
        ),
    )?;
    file.write_all(&profile::seal(route, true)?)?;
    file.sync_all()?;
    Ok(())
}

pub(super) fn install(
    route: &Route,
    active: bool,
    apply: impl FnOnce() -> Result<()>,
) -> Result<()> {
    route.validate()?;
    let dir = folder()?;
    let old = existing(&dir)?;
    let fresh = old.is_none();
    if fresh {
        fs::create_dir(&dir).context(tr(
            "Нужен свободный каталог Program Files\\Drover Next",
            "The Program Files\\Drover Next folder must be available",
        ))?;
    }
    let service = match old {
        Some(service) => service,
        None => match create(&dir) {
            Ok(service) => service,
            Err(e) => {
                let _ = fs::remove_dir(&dir);
                return Err(e);
            }
        },
    };
    let was_running = match service.query_status()?.current_state {
        ServiceState::Stopped => false,
        ServiceState::Running => true,
        _ => bail!(tr(
            "Служба Drover меняет состояние, попробуй ещё раз",
            "The Drover service is changing state. Try again"
        )),
    };
    let old_start = service.query_config()?.start_type;
    let mut saved = Vec::new();
    let mut installed = Vec::new();
    let mut stopped = false;
    let mut started = false;
    for name in FILES {
        ensure!(
            !dir.join(format!("{name}.old")).try_exists()?
                && !dir.join(format!("{name}.new")).try_exists()?,
            tr(
                "Осталась резервная копия службы. Проверь каталог Drover Next",
                "A service backup already exists. Check the Drover Next folder"
            )
        );
    }
    let result = (|| -> Result<()> {
        stage(&dir, route)?;
        if was_running {
            stop(&service)?;
            stopped = true;
        }
        for name in FILES {
            let path = dir.join(name);
            if path.try_exists()? {
                if name == BINARY {
                    wait_for_release(&path)?;
                }
                fs::rename(&path, dir.join(format!("{name}.old")))?;
                saved.push(name);
            }
            fs::rename(dir.join(format!("{name}.new")), &path)?;
            installed.push(name);
        }
        set_start_type(
            &service,
            if active {
                SERVICE_AUTO_START
            } else {
                SERVICE_DEMAND_START
            },
        )?;
        if active {
            start(&service)?;
            started = true;
        }
        apply()
    })();
    for name in FILES {
        let _ = fs::remove_file(dir.join(format!("{name}.new")));
    }
    if let Err(error) = result {
        if started {
            stop(&service)?;
        }
        for name in installed {
            let file = dir.join(name);
            if name == BINARY {
                wait_for_release(&file)?;
            }
            fs::remove_file(file)?;
        }
        for name in saved {
            fs::rename(dir.join(format!("{name}.old")), dir.join(name))?;
        }
        if fresh {
            service.delete()?;
            let _ = fs::remove_dir(&dir);
        } else {
            set_start_type(&service, old_start.to_raw())?;
            if stopped {
                start(&service)?;
            }
        }
        return Err(error);
    }
    for name in saved {
        fs::remove_file(dir.join(format!("{name}.old")))?;
    }
    Ok(())
}

// The SCM may report Stopped while the old image still has open handles.
fn wait_for_release(path: &Path) -> Result<()> {
    for _ in 0..50 {
        if OpenOptions::new().write(true).open(path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!(tr(
        "Windows ещё использует файл службы",
        "Windows is still using the service file"
    ))
}

pub(super) fn deactivate(remove: bool) -> Result<()> {
    let dir = folder()?;
    let Some(service) = existing(&dir)? else {
        return Ok(());
    };
    if service.query_status()?.current_state == ServiceState::Running {
        stop(&service)?;
    }
    set_start_type(&service, SERVICE_DEMAND_START)?;
    if remove {
        if dir.join(BINARY).try_exists()? {
            wait_for_release(&dir.join(BINARY))?;
        }
        remove_owned_files(&dir)?;
        service.delete()?;
        let _ = fs::remove_dir(&dir); // Never recursively delete an install directory.
    }
    Ok(())
}

fn remove_owned_files(dir: &Path) -> Result<()> {
    for name in FILES {
        let path = dir.join(name);
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removal_only_touches_known_files() {
        let dir = std::env::temp_dir().join(format!("drover-qa-remove-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for name in FILES {
            fs::write(dir.join(name), b"test").unwrap();
        }
        let other = dir.join("unrelated.txt");
        fs::write(&other, b"keep").unwrap();
        remove_owned_files(&dir).unwrap();
        remove_owned_files(&dir).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"keep");
        fs::remove_file(other).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

define_windows_service!(worker_main, service_main);

pub fn dispatch() -> Result<()> {
    service_dispatcher::start(SERVICE, worker_main)?;
    Ok(())
}

fn service_main(_: Vec<OsString>) {
    let (send, stop) = tokio::sync::oneshot::channel();
    let mut send = Some(send);
    let Ok(handle) = service_control_handler::register(SERVICE, move |control| {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                if let Some(send) = send.take() {
                    let _ = send.send(());
                }
            }
            ServiceControl::Interrogate => {}
            _ => return ServiceControlHandlerResult::NotImplemented,
        }
        ServiceControlHandlerResult::NoError
    }) else {
        return;
    };
    let status = |state: ServiceState, code: u32| -> Result<()> {
        handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: if code == 0 {
                ServiceExitCode::Win32(0)
            } else {
                ServiceExitCode::ServiceSpecific(code)
            },
            checkpoint: 0,
            wait_hint: Duration::ZERO,
            process_id: None,
        })?;
        Ok(())
    };
    let result = (|| -> Result<()> {
        let route = profile::decode(&fs::read(folder()?.join(SETTINGS))?)?;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(2)
            .build()?;
        rt.block_on(relay::serve(
            route,
            || status(ServiceState::Running, 0),
            stop,
        ))
    })();
    let _ = status(ServiceState::Stopped, u32::from(result.is_err()));
}
