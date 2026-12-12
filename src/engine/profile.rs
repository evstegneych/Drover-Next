//! Credentials never enter the command line, logs or ProxiFyre JSON.
//! The interactive copy is bound to the current Windows user. The SCM copy
//! uses machine DPAPI plus an explicit service SID DACL (see worker.rs).
use crate::locale::tr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    CryptUnprotectData,
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

use crate::proxy::Proxy;
use crate::relay::Route;

fn crypt(data: &[u8], encrypt: bool, machine: bool) -> Result<Vec<u8>> {
    ensure!(
        !data.is_empty() && data.len() <= 16384,
        tr("Неверный размер настроек", "Invalid settings size")
    );
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                flags
                    | if machine {
                        CRYPTPROTECT_LOCAL_MACHINE
                    } else {
                        0
                    },
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                flags,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error()).context(tr(
            "Windows не смогла прочитать или защитить настройки. Проверь учётную запись",
            "Windows could not access or protect the settings. Check your Windows account",
        ));
    }
    ensure!(
        !output.pbData.is_null(),
        tr("Пустой ответ Windows", "Empty response from Windows")
    );
    // DPAPI owns the original buffer. Erase the decrypted copy before LocalFree.
    unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let value = bytes.to_vec();
        erase(bytes);
        LocalFree(output.pbData.cast());
        Ok(value)
    }
}
fn erase(data: &mut [u8]) {
    for byte in data {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

pub(super) fn seal(route: &Route, machine: bool) -> Result<Vec<u8>> {
    route.validate()?;
    let mut plain = serde_json::to_vec(route)?;
    let result = crypt(&plain, true, machine);
    erase(&mut plain);
    result
}

pub(super) fn decode(bytes: &[u8]) -> Result<Route> {
    let mut plain = crypt(bytes, false, false)?;
    let decoded = serde_json::from_slice::<Route>(&plain);
    erase(&mut plain);
    let route = decoded.map_err(|_| {
        anyhow::anyhow!(tr(
            "Повреждены настройки Drover Next",
            "Invalid Drover Next settings"
        ))
    })?;
    route.validate()?;
    Ok(route)
}

pub(super) fn choose_port() -> Result<u16> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|_| {
        anyhow::anyhow!(tr("Не получилось выбрать порт", "Could not choose a port"))
    })?;
    for bytes in random.as_chunks::<2>().0 {
        // Stay below the default ephemeral range so the auto-starting relay
        // does not compete with outgoing connections at logon.
        let port = 20000 + u16::from_be_bytes([bytes[0], bytes[1]]) % 28000;
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok(port);
        }
    }
    bail!(tr(
        "Нет свободного порта для службы",
        "No free port for the service"
    ))
}

fn request_path(digest: &str) -> Result<PathBuf> {
    ensure!(
        digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()),
        tr("Неверный код настроек", "Invalid settings ID")
    );
    Ok(PathBuf::from(std::env::var_os("LOCALAPPDATA").context(tr(
        "Недоступен профиль Windows",
        "Windows profile unavailable",
    ))?)
    .join("Drover Next")
    .join(format!("{digest}.request")))
}

/// The ordinary user owns and removes the request. The elevated helper only reads
/// the exact encrypted bytes named by the digest. It never writes to the user path.
pub struct Request {
    path: PathBuf,
    pub id: String,
}
impl Request {
    pub fn stage(proxy: Proxy, selection: crate::discord::Selection) -> Result<Self> {
        let mut route = Route::new(proxy, choose_port()?)?;
        route.discord = Some(selection);
        let bytes = seal(&route, false)?;
        let id = format!("{:x}", Sha256::digest(&bytes));
        let path = request_path(&id)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)?;
        let request = Self { path, id };
        file.write_all(&bytes)?;
        Ok(request)
    }
    pub fn read(id: &str) -> Result<Route> {
        let mut bytes = Vec::new();
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(request_path(id)?)
            .context(tr(
                "Подтверди запуск в той же учётной записи Windows",
                "Approve the request with the same Windows account",
            ))?
            .take(16385)
            .read_to_end(&mut bytes)?;
        ensure!(
            format!("{:x}", Sha256::digest(&bytes)) == id,
            tr("Данные настроек изменены", "Settings data has changed")
        );
        let route = decode(&bytes)?;
        ensure!(
            route.version == env!("CARGO_PKG_VERSION"),
            tr(
                "Версия настроек не совпадает",
                "Incompatible settings version"
            )
        );
        Ok(route)
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        if let Some(dir) = self.path.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::Credentials;
    #[test]
    fn encrypted_settings_and_elevation_request() {
        let mut proxy = Proxy::socks("127.0.0.1:10808".parse().unwrap());
        proxy.credentials = Some(Credentials {
            user: "test".into(),
            password: "non-production-password".into(),
        });
        let request = Request::stage(
            proxy.clone(),
            crate::discord::Selection {
                root: PathBuf::from(r"D:\Apps\Мой Discord"),
                manual: true,
            },
        )
        .unwrap();
        let route = Request::read(&request.id).unwrap();
        assert!(route.proxy == proxy);
        assert!(
            route
                .discord
                .as_ref()
                .is_some_and(|s| s.manual && s.root == std::path::Path::new(r"D:\Apps\Мой Discord"))
        );
        for machine in [false, true] {
            let mut data = seal(&route, machine).unwrap();
            assert!(!data.windows(14).any(|w| w == b"non-production"));
            assert!(decode(&data).unwrap().proxy == proxy);
            data[80] ^= 1;
            assert!(decode(&data).is_err());
        }
        let path = request.path.clone();
        drop(request);
        assert!(!path.exists());
        assert!(Request::read("../not-a-request").is_err());
    }
}
