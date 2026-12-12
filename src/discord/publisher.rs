//! Verify an executable without loading it into the panel or launching it.
use std::fs::OpenOptions;
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME,
};
use windows_sys::Win32::Security::WinTrust::*;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetFileVersionInfoSizeW, GetFileVersionInfoW,
    VerQueryValueW,
};
use windows_sys::core::w;

struct Entry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    created: SystemTime,
    checked: Instant,
    valid: bool,
}
static CACHE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

pub(super) fn verified(path: &Path, fresh: bool) -> bool {
    if !super::local_path(path) {
        return false;
    }
    let Ok(file) = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let (Ok(modified), Ok(created)) = (meta.modified(), meta.created()) else {
        return false;
    };
    // UI polling can observe many processes sharing one (large) binary.
    // Always bypass this bounded cache when applying a configuration.
    if !fresh
        && let Ok(cache) = CACHE.lock()
        && let Some(entry) = cache.iter().find(|e| {
            e.path == path
                && e.modified == modified
                && e.created == created
                && e.size == meta.len()
                && e.checked.elapsed() < Duration::from_secs(if e.valid { 300 } else { 15 })
        })
    {
        return entry.valid;
    }
    let raw: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: raw.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let valid = unsafe {
        let trusted = WinVerifyTrustEx(null_mut(), &mut action, &mut trust) == 0;
        let signer_ok = trusted && is_discord_publisher(&trust);
        trust.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrustEx(null_mut(), &mut action, &mut trust);
        signer_ok
    } && path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| original_name(&raw, name));
    if let Ok(mut cache) = CACHE.lock() {
        cache.retain(|e| e.path != path);
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push(Entry {
            path: path.to_owned(),
            size: meta.len(),
            modified,
            created,
            checked: Instant::now(),
            valid,
        });
    }
    valid
}

// Only inspect the leaf certificate of the verified signer, never a timestamp signer.
unsafe fn is_discord_publisher(trust: &WINTRUST_DATA) -> bool {
    unsafe {
        if trust.hWVTStateData.is_null() {
            return false;
        }
        let data = WTHelperProvDataFromStateData(trust.hWVTStateData);
        if data.is_null() {
            return false;
        }
        let Some(signer) = WTHelperGetProvSignerFromChain(data, 0, 0, 0).as_ref() else {
            return false;
        };
        if signer.csCertChain == 0 || signer.dwError != 0 {
            return false;
        }
        let Some(leaf) = signer.pasCertChain.as_ref() else {
            return false;
        };
        if leaf.pCert.is_null() {
            return false;
        }
        let mut name = [0u16; 128];
        let n = CertGetNameStringW(
            leaf.pCert,
            CERT_NAME_ATTR_TYPE,
            0,
            szOID_ORGANIZATION_NAME.cast(),
            name.as_mut_ptr(),
            name.len() as u32,
        ) as usize;
        n > 1
            && n <= name.len()
            && String::from_utf16_lossy(&name[..n - 1]).eq_ignore_ascii_case("Discord Inc.")
    }
}

fn original_name(path: &[u16], expected: &str) -> bool {
    unsafe {
        let size = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if size == 0 || size > 1024 * 1024 {
            return false;
        }
        let mut buffer = vec![0u8; size as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, size, buffer.as_mut_ptr().cast()) == 0 {
            return false;
        }
        let mut ptr = null_mut();
        let mut len = 0;
        if VerQueryValueW(
            buffer.as_ptr().cast(),
            w!(r"\VarFileInfo\Translation"),
            &mut ptr,
            &mut len,
        ) == 0
            || ptr.is_null()
            || len < 4
        {
            return false;
        }
        let id = ptr.cast::<u32>().read_unaligned();
        let key: Vec<u16> = format!(
            r"\StringFileInfo\{:04x}{:04x}\OriginalFilename",
            id & 0xffff,
            id >> 16
        )
        .encode_utf16()
        .chain([0])
        .collect();
        if VerQueryValueW(buffer.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) == 0
            || ptr.is_null()
            || len == 0
            || len > 256
        {
            return false;
        }
        let value = std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize);
        String::from_utf16_lossy(value)
            .trim_end_matches('\0')
            .eq_ignore_ascii_case(expected)
    }
}
