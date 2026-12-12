use crate::locale::tr;
use std::io;

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr::null_mut;

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, ERROR_SUCCESS, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::core::w;

const INTERNET_SETTINGS: *const u16 =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
const PERSONALIZE: *const u16 = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

pub fn apps_use_light_theme() -> Option<bool> {
    registry_dword(PERSONALIZE, w!("AppsUseLightTheme"))
        .ok()
        .flatten()
        .map(|value| value != 0)
}

pub fn system_proxy() -> Result<Option<String>> {
    if registry_dword(INTERNET_SETTINGS, w!("ProxyEnable"))?.unwrap_or(0) == 0 {
        return Ok(None);
    }
    registry_text(HKEY_CURRENT_USER, INTERNET_SETTINGS, w!("ProxyServer"))
}

pub fn uses_pac() -> Result<bool> {
    Ok(registry_text(HKEY_CURRENT_USER, INTERNET_SETTINGS, w!("AutoConfigURL"))?.is_some())
}

pub(crate) fn registry_text(
    hive: windows_sys::Win32::System::Registry::HKEY,
    sub: *const u16,
    key: *const u16,
) -> Result<Option<String>> {
    let mut size = 0;
    let code = unsafe {
        RegGetValueW(
            hive,
            sub,
            key,
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    registry_result(code)?;
    if size == 0 || size > 65536 {
        return Ok(None);
    }
    let mut value = vec![0u16; (size as usize).div_ceil(2)];
    registry_result(unsafe {
        RegGetValueW(
            hive,
            sub,
            key,
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    })?;
    let text = wide_string(&value);
    Ok((!text.trim().is_empty()).then_some(text))
}

fn registry_dword(key: *const u16, name: *const u16) -> Result<Option<u32>> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    registry_result(code)?;
    Ok(Some(value))
}

fn registry_result(code: u32) -> Result<()> {
    if code != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(code as i32)).context(tr(
            "Не удалось прочитать системный прокси Windows",
            "Could not read the Windows proxy settings",
        ));
    }
    Ok(())
}

pub(crate) fn process_images() -> Result<Vec<(u32, PathBuf)>> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context(tr(
            "Не удалось прочитать процессы Windows",
            "Could not read the Windows process list",
        ));
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut next = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    let mut images = Vec::new();
    while next != 0 {
        let name = wide_string(&entry.szExeFile);
        let mut other = 0;
        if (name.eq_ignore_ascii_case("Discord.exe")
            || name.eq_ignore_ascii_case("discord_media.exe"))
            && unsafe { ProcessIdToSessionId(entry.th32ProcessID, &mut other) } != 0
            && other == session
            && let Some(path) = process_image(entry.th32ProcessID)
        {
            images.push((entry.th32ProcessID, path));
        }
        next = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(error).context(tr(
            "Не удалось дочитать процессы Windows",
            "Could not finish reading the Windows process list",
        ));
    }
    Ok(images)
}

fn process_image(pid: u32) -> Option<PathBuf> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut path = vec![0u16; 32768];
    let mut length = path.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    };
    if ok == 0 {
        return None;
    }
    Some(PathBuf::from(
        String::from_utf16(&path[..length as usize]).ok()?,
    ))
}

fn wide_string(value: &[u16]) -> String {
    String::from_utf16_lossy(
        &value[..value
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(value.len())],
    )
}
