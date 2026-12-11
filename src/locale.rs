//! Panel, setup and elevated commands share the Windows user's preference.
//! Only the UI thread changes it. Workers can read it without disk I/O.
use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows_sys::core::w;

const KEY: *const u16 = w!(r"Software\Drover Next");
const VALUE: *const u16 = w!("Language");
static RUSSIAN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Language {
    System = 0,
    Russian = 1,
    English = 2,
}

impl Language {
    fn from_setting(raw: u32) -> Self {
        match raw {
            1 => Self::Russian,
            2 => Self::English,
            _ => Self::System,
        }
    }

    fn is_russian(self, windows_language: u16) -> bool {
        match self {
            Self::System => windows_language & 0x03ff == 0x19, // PRIMARYLANGID, LANG_RUSSIAN
            Self::Russian => true,
            Self::English => false,
        }
    }

    pub fn activate(self) {
        RUSSIAN.store(
            self.is_russian(unsafe { GetUserDefaultUILanguage() }),
            Ordering::Relaxed,
        );
    }

    pub fn load() -> Self {
        Self::read(KEY)
    }
    fn read(key: *const u16) -> Self {
        let mut raw = 0u32;
        let mut len = size_of::<u32>() as u32;
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                VALUE,
                RRF_RT_REG_DWORD,
                null_mut(),
                (&mut raw as *mut u32).cast(),
                &mut len,
            )
        };
        let language = Self::from_setting(if result == ERROR_SUCCESS { raw } else { 0 });
        language.activate();
        language
    }

    pub fn save(self) -> io::Result<()> {
        self.store(KEY)
    }
    fn store(self, key: *const u16) -> io::Result<()> {
        let raw = self as u32;
        let result = unsafe {
            if self == Self::System {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, key, VALUE)
            } else {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key,
                    VALUE,
                    REG_DWORD,
                    (&raw as *const u32).cast(),
                    size_of::<u32>() as u32,
                )
            }
        };
        if result != ERROR_SUCCESS && !(self == Self::System && result == ERROR_FILE_NOT_FOUND) {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        self.activate();
        Ok(())
    }
}

pub fn russian() -> bool {
    RUSSIAN.load(Ordering::Relaxed)
}

pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if russian() { ru } else { en }
}

#[macro_export]
macro_rules! tr_format {
    ($ru:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::locale::russian() {format!($ru $(,$arg)*)} else {format!($en $(,$arg)*)}
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_and_resets_the_user_preference() {
        let path: Vec<u16> = format!("Software\\DroverLanguageTest-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        let key = path.as_ptr();
        for lang in [Language::Russian, Language::English, Language::System] {
            lang.store(key).unwrap();
            assert_eq!(Language::read(key), lang);
        }
        unsafe {
            windows_sys::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, key);
        }
    }

    #[test]
    fn follows_ui_language_unless_overridden() {
        assert!(Language::System.is_russian(0x0419));
        assert!(Language::System.is_russian(0x0819));
        assert!(!Language::System.is_russian(0x0409));
        assert!(!Language::System.is_russian(0x0407));
        assert!(Language::Russian.is_russian(0x0409));
        assert!(!Language::English.is_russian(0x0419));
        assert_eq!(Language::from_setting(999), Language::System);
        for value in [Language::System, Language::Russian, Language::English] {
            assert_eq!(Language::from_setting(value as u32), value);
        }
    }
}
