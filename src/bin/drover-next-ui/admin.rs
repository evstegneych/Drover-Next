use anyhow::{Context, Result, bail, ensure};
use drover_next::engine;
use drover_next::locale::tr;
use drover_next::proxy::Proxy;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{ERROR_CANCELLED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{
    IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW, SW_HIDE};
use windows_sys::core::w;

pub enum Action {
    Save(Proxy, bool),
    Disable,
    Uninstall(bool),
}

impl Action {
    pub fn pending(&self) -> &'static str {
        match self {
            Self::Save(_, true) => tr("Включаем прокси…", "Enabling proxy…"),
            Self::Save(_, false) => tr("Сохраняем настройки…", "Saving settings…"),
            Self::Disable => tr("Отключаем прокси…", "Disabling proxy…"),
            Self::Uninstall(_) => tr("Удаляем компоненты…", "Removing components…"),
        }
    }
}

pub fn run(
    action: Action,
    selection: Option<drover_next::discord::Selection>,
) -> Result<&'static str> {
    let request = match &action {
        Action::Save(proxy, _) => Some(engine::Request::stage(
            proxy.clone(),
            selection.context(tr(
                "Выбери Discord.exe в настройках",
                "Select Discord.exe in Settings",
            ))?,
        )?),
        _ => None,
    };
    let (args, message) = match action {
        Action::Save(_, enable) => {
            let verb = if enable { "enable" } else { "apply" };
            let id = &request.as_ref().unwrap().id;
            (
                format!("--service-action {verb} {id}"),
                tr(
                    "Готово. Перезапусти Discord, если он открыт.",
                    "Done. Restart Discord if it is open.",
                ),
            )
        }
        Action::Disable => (
            "--service-action disable".into(),
            tr("Прокси отключён.", "Proxy disabled."),
        ),
        Action::Uninstall(false) => (
            "--service-action remove".into(),
            tr(
                "Настройки и служба Drover удалены.",
                "Drover settings and service removed.",
            ),
        ),
        Action::Uninstall(true) => (
            "--service-action remove-engine".into(),
            tr(
                "Drover и ProxiFyre удалены.",
                "Drover and ProxiFyre removed.",
            ),
        ),
    };
    let executable = wide(std::env::current_exe()?.as_os_str());
    let args = wide(OsStr::new(&args));
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: executable.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut launch) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            bail!(tr(
                "Запрос UAC отменён",
                "Windows permission request cancelled"
            ));
        }
        return Err(error).context(tr(
            "Не удалось запустить команду от администратора",
            "Could not run the command as administrator",
        ));
    }
    ensure!(
        !launch.hProcess.is_null(),
        tr(
            "Windows не вернула процесс команды",
            "Windows did not return a process handle"
        )
    );
    let process = unsafe { OwnedHandle::from_raw_handle(launch.hProcess) };
    if unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error()).context(tr(
            "Не удалось дождаться изменения службы",
            "Could not wait for the service to update",
        ));
    }
    let mut code = 0;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0 {
        return Err(io::Error::last_os_error()).context(tr(
            "Не удалось получить результат команды",
            "Could not retrieve the command result",
        ));
    }
    ensure!(
        code == 0,
        tr("Команда завершилась с ошибкой", "Command failed")
    );
    Ok(message)
}

pub fn elevated_entry(args: &[OsString]) -> Result<()> {
    ensure!(
        unsafe { IsUserAnAdmin() } != 0,
        tr(
            "Для изменения службы нужны права администратора",
            "Administrator privileges are required to change the service"
        )
    );
    match args {
        [op] if op == "disable" => engine::disable(),
        [op] if op == "remove" || op == "remove-engine" => engine::uninstall(op == "remove-engine"),
        [op, id] if op == "enable" || op == "apply" => {
            let route = engine::Request::read(
                id.to_str()
                    .context(tr("Неверный код настроек", "Invalid settings ID"))?,
            )?;
            let root = route
                .discord
                .as_ref()
                .context(tr(
                    "Не выбран клиент Discord",
                    "Discord client not selected",
                ))?
                .root
                .clone();
            engine::configure_route(&root, route, op == "enable")
        }
        _ => bail!(tr("Неизвестная команда службы", "Unknown service command")),
    }
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub fn show_error(text: &str) {
    let text = wide(OsStr::new(text));
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), w!("Drover Next"), MB_ICONERROR) };
}
