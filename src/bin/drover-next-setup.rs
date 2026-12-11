#![windows_subsystem = "windows"]

use drover_next::locale::tr;
use drover_next::tr_format;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;

use anyhow::{Context, Result, bail, ensure};
use drover_next::engine;
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MessageBoxW, SW_SHOWNORMAL,
};
use windows_sys::core::w;

fn main() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|s| s == "--relay-service")
    {
        let _ = engine::dispatch();
        return;
    }
    drover_next::locale::Language::load();
    match entry() {
        Ok(true) => message(
            tr("Готово", "Done"),
            tr(
                "Drover Next установлен. Открывай Discord или Phoenix как обычно. INCY должен быть включён.",
                "Drover Next is installed. Keep INCY running and open Discord or Phoenix as usual.",
            ),
            MB_ICONINFORMATION,
        ),
        Ok(false) => {}
        Err(error) => {
            message(
                tr("Установка Drover Next", "Drover Next setup"),
                &format!("{error:#}"),
                MB_ICONERROR,
            );
            std::process::exit(1);
        }
    }
}

fn entry() -> Result<bool> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").context(tr(
        "Не найден локальный каталог пользователя",
        "Could not find the local user directory",
    ))?)
    .join("Discord");
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if unsafe { IsUserAnAdmin() } == 0 {
        ensure!(
            args.is_empty(),
            tr(
                "Для установки нужны права администратора",
                "Setup requires administrator privileges"
            )
        );
        ensure!(
            root.is_dir(),
            tr_format!(
                "Discord не найден в {}",
                "Discord was not found in {}",
                root.display()
            )
        );
        let exe = wide(std::env::current_exe()?.as_os_str());
        let arguments = wide(OsStr::new(&format!(r#"--admin "{}""#, root.display())));
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                w!("runas"),
                exe.as_ptr(),
                arguments.as_ptr(),
                null_mut(),
                SW_SHOWNORMAL,
            )
        };
        ensure!(
            result as isize > 32,
            tr(
                "Windows не запустила установщик с повышенными правами",
                "Windows could not start the installer as administrator"
            )
        );
        return Ok(false);
    }
    let root = match args.as_slice() {
        [] => root,
        [command, root] if command == "--admin" => PathBuf::from(root),
        _ => bail!(tr(
            "Неизвестные параметры установщика",
            "Unknown setup options"
        )),
    };
    ensure!(
        root.is_dir(),
        tr_format!(
            "Discord не найден в {}",
            "Discord was not found in {}",
            root.display()
        )
    );
    engine::enable(&root, engine::DEFAULT_PROXY.parse()?)?;
    Ok(true)
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn message(title: &str, body: &str, icon: u32) {
    let title = wide(OsStr::new(title));
    let body = wide(OsStr::new(body));
    unsafe { MessageBoxW(null_mut(), body.as_ptr(), title.as_ptr(), icon) };
}
