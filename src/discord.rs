//! Resolve one local Discord installation. A candidate is never executed.
mod publisher;

use crate::dashboard::{DiscordClient, discord_client};
use crate::locale::tr;
use crate::windows_status::{process_images, registry_text};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
use windows_sys::core::w;

#[derive(Clone, Serialize, Deserialize)]
pub struct Selection {
    pub root: PathBuf,
    pub manual: bool,
}

#[derive(Default)]
pub struct Detection {
    pub selected: Option<Selection>,
    pub multiple: bool,
    pub elsewhere: bool,
    pub unverified: bool,
    pub clients: Vec<DiscordClient>,
    pub pids: Vec<u32>,
}

pub fn default_root() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("LOCALAPPDATA")
            .context(tr("Нет папки профиля", "Local profile unavailable"))?,
    )
    .join("Discord"))
}

pub(crate) fn safe_root(path: &Path) -> bool {
    let Some(s) = path.to_str() else {
        return false;
    };
    let mut parts = path.components();
    matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.next().is_some()
        && !s[2..].contains([':', '*', '?', '"', '/'])
        && !s[3..]
            .trim_end_matches('\\')
            .split('\\')
            .any(|p| p.is_empty() || p.ends_with(['.', ' ']) || p.chars().any(char::is_control))
}

fn local_path(path: &Path) -> bool {
    if !safe_root(path) {
        return false;
    }
    let mut parts = path.components();
    let mut prefix = PathBuf::from(parts.next().unwrap().as_os_str());
    prefix.push(parts.next().unwrap());
    let drive: Vec<u16> = prefix.as_os_str().encode_wide().chain([0]).collect();
    if !matches!(
        unsafe { GetDriveTypeW(drive.as_ptr()) },
        DRIVE_FIXED | DRIVE_REMOVABLE
    ) {
        return false;
    }
    // Do not follow junctions or symlinks, including ones pointing at shares.
    for part in parts {
        prefix.push(part);
        if !prefix
            .symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
        {
            return false;
        }
    }
    true
}

fn root_for(image: &Path) -> Option<PathBuf> {
    let dir = image.parent()?;
    let root = match discord_client(image)? {
        DiscordClient::Classic | DiscordClient::Phoenix => dir.parent()?,
        DiscordClient::Unknown => dir,
    };
    safe_root(root).then(|| root.to_path_buf())
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn installed(root: &Path, fresh: bool) -> bool {
    if !local_path(root) {
        return false;
    }
    if publisher::verified(&root.join("Discord.exe"), fresh) {
        return true;
    }
    // Classic installations sometimes only have Update.exe at the top level.
    let Ok(items) = root.read_dir() else {
        return false;
    };
    items
        .take(512)
        .flatten()
        .map(|e| e.path().join("Discord.exe"))
        .filter(|p| {
            matches!(
                discord_client(p),
                Some(DiscordClient::Classic | DiscordClient::Phoenix)
            )
        })
        .take(16)
        .any(|p| publisher::verified(&p, fresh))
}

pub fn validate(root: &Path) -> Result<()> {
    ensure!(
        installed(root, true),
        tr(
            "Не удалось подтвердить подпись Discord. Выбери официальный Discord.exe на локальном диске.",
            "Could not verify Discord. Select the official Discord.exe on a local drive."
        )
    );
    Ok(())
}

pub fn manual(image: &Path) -> Result<Selection> {
    let root = root_for(image).context(tr("Выбери Discord.exe", "Select Discord.exe"))?;
    ensure!(
        image
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("Discord.exe"))
            && publisher::verified(image, true),
        tr(
            "Нужен оригинальный Discord.exe с действительной подписью Discord Inc.",
            "Choose Discord.exe with a valid Discord Inc. signature."
        )
    );
    Ok(Selection { root, manual: true })
}

fn command_path(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let file = if let Some(rest) = value.strip_prefix('"') {
        rest.split_once('"')?.0
    } else {
        let end = value.to_ascii_lowercase().find("discord.exe")? + "discord.exe".len();
        if value[end..].starts_with(|c: char| !c.is_whitespace()) {
            return None;
        }
        &value[..end]
    };
    root_for(Path::new(file))
}

fn registered() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Ok(Some(value)) = registry_text(
            hive,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Discord"),
            w!("InstallLocation"),
        ) {
            roots.push(PathBuf::from(value.trim().trim_matches('"')));
        }
        for key in [
            w!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\Discord.exe"),
            w!(r"Software\Classes\discord\shell\open\command"),
        ] {
            if let Ok(Some(value)) = registry_text(hive, key, std::ptr::null())
                && let Some(path) = command_path(&value)
            {
                roots.push(path);
            }
        }
    }
    if let Ok(default) = default_root() {
        roots.push(default);
    }
    roots
}

fn unique(roots: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for path in roots {
        if !out.iter().any(|r| same(r, &path)) {
            out.push(path);
        }
    }
    out
}

fn select(
    running: Vec<PathBuf>,
    preferred: Option<Selection>,
    fallback: impl FnOnce() -> Vec<PathBuf>,
) -> (Option<Selection>, bool) {
    if preferred.as_ref().is_some_and(|p| p.manual) {
        return (preferred, false);
    }
    let roots = if running.is_empty() {
        if preferred.is_some() {
            return (preferred, false);
        }
        unique(fallback())
    } else {
        unique(running)
    };
    if roots.len() > 1 {
        return (None, true);
    }
    (
        roots.into_iter().next().map(|root| Selection {
            root,
            manual: false,
        }),
        false,
    )
}

impl Detection {
    pub fn scan(preferred: Option<Selection>) -> Result<Self> {
        let mut verified = Vec::new();
        let mut unverified = false;
        for (pid, image) in process_images()? {
            if let Some(root) = root_for(&image)
                && publisher::verified(&image, false)
                && (image
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Discord.exe"))
                    || publisher::verified(&image.with_file_name("Discord.exe"), false))
            {
                verified.push((pid, root, discord_client(&image).unwrap()));
            } else {
                unverified = true;
            }
        }
        // An explicitly pinned installation must never silently turn into
        // another installation if its disk was removed or its signature fails.
        let pinned = preferred.as_ref().is_some_and(|s| s.manual);
        let preferred = preferred.filter(|s| installed(&s.root, false));
        if pinned && preferred.is_none() {
            return Ok(Self {
                elsewhere: !verified.is_empty(),
                unverified,
                ..Self::default()
            });
        }
        let running = verified.iter().map(|(_, root, _)| root.clone()).collect();
        let (selected, multiple) = select(running, preferred, || {
            unique(registered())
                .into_iter()
                .filter(|root| installed(root, false))
                .collect()
        });
        let mut result = Self {
            selected,
            multiple,
            unverified,
            ..Self::default()
        };
        for (pid, root, client) in verified {
            if result
                .selected
                .as_ref()
                .is_some_and(|s| same(&s.root, &root))
            {
                result.pids.push(pid);
                if !result.clients.contains(&client) {
                    result.clients.push(client);
                }
            } else {
                result.elsewhere = true;
            }
        }
        if result.clients.len() > 1 {
            result.clients.retain(|c| *c != DiscordClient::Unknown);
        }
        Ok(result)
    }

    pub fn root(&self) -> Option<&Path> {
        self.selected.as_ref().map(|s| s.root.as_path())
    }
    pub fn require(&self) -> Result<&Selection> {
        self.selected.as_ref().context(tr(
            "Выбери Discord.exe в настройках Drover Next",
            "Choose Discord.exe in Drover Next settings",
        ))
    }
}

// Only the conventional dedicated Discord folder gets the legacy subtree rule.
// For an arbitrary parent such as Downloads, scope matching to Discord binaries.
// ProxiFyre treats literal paths as substrings. ** anchors the full file name.
pub(crate) fn patterns(path: &str) -> Vec<String> {
    if default_root().is_ok_and(|root| same(Path::new(path), &root)) {
        return vec![format!(r"{path}\**")];
    }
    let mut names: Vec<_> = [
        "Discord.exe",
        "discord_media.exe",
        "discord_clips.exe",
        "DiscordHookHelper.exe",
        "DiscordHookHelper64.exe",
        "DiscordSystemHelper.exe",
        "Discord Helper (Crash Handler).exe",
        "updater_bootstrap.exe",
        "updater_launcher.exe",
        "video-codec-probe.exe",
    ]
    .into_iter()
    .map(|name| format!(r"{path}\**\{name}"))
    .collect();
    for version in ["app-*", "phoenix-*"] {
        names.push(format!(r"{path}\{version}\modules\discord_*\**"));
    }
    if publisher::verified(&Path::new(path).join("Update.exe"), false) {
        names.push(format!(r"{path}\Update.exe"));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_updates_resolve_to_one_root() {
        let root = Path::new(r"D:\Приложения\Чат");
        for relative in [
            r"app-1.0.2\Discord.exe",
            r"phoenix-2.0.1\discord_media.exe",
            r"APP-1.0.3\Discord.exe",
            "Discord.exe",
        ] {
            assert_eq!(root_for(&root.join(relative)).as_deref(), Some(root));
        }
        assert_eq!(
            command_path(r#""D:\Приложения\Чат\Discord.exe" --url -- "%1""#).as_deref(),
            Some(root)
        );
        assert!(command_path(r#"cmd.exe /c D:\Приложения\Чат\Discord.exe"#).is_none());
    }
    #[test]
    fn refuses_unsafe_or_broad_paths() {
        for value in [
            r"C:\",
            r"C:\..\Windows",
            r"C:\Games\*\Discord",
            r"\\host\share\Discord",
            r"\\?\C:\Discord",
            r"Z:\Discord:stream",
            r"Discord",
            r"C:\a\.\b",
            r"C:\bad.",
        ] {
            assert!(!safe_root(Path::new(value)), "{value}");
        }
        let rules = patterns(r"D:\Downloads");
        assert!(rules.iter().any(|p| p == r"D:\Downloads\**\Discord.exe"));
        assert!(
            !rules
                .iter()
                .any(|p| p == r"D:\Downloads\**" || p.contains("Update.exe"))
        );
    }
    #[test]
    fn active_client_wins_but_multiple_roots_need_a_choice() {
        let a = PathBuf::from(r"D:\Chat");
        let b = PathBuf::from(r"C:\Apps\Discord");
        let saved = Selection {
            root: b.clone(),
            manual: false,
        };
        let detect =
            |running, preference| select(running, preference, || vec![a.clone(), b.clone()]);
        assert_eq!(
            detect(
                vec![a.clone(), PathBuf::from(r"d:\CHAT")],
                Some(saved.clone())
            )
            .0
            .unwrap()
            .root,
            a
        );
        assert!(detect(vec![a.clone(), b.clone()], None).1);
        assert!(detect(vec![], None).1);
        assert_eq!(detect(vec![], Some(saved)).0.unwrap().root, b);
        let chosen = Selection {
            root: a.clone(),
            manual: true,
        };
        assert_eq!(
            detect(vec![a.clone(), b.clone()], Some(chosen))
                .0
                .unwrap()
                .root,
            a
        );
    }
    #[test]
    fn renamed_program_is_not_a_discord_installation() {
        let dir = std::env::temp_dir().join(format!("drover-unsigned-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let image = dir.join("Discord.exe");
        std::fs::copy(
            std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap()
                .join("System32/notepad.exe"),
            &image,
        )
        .unwrap();
        assert!(manual(&image).is_err());
        assert!(validate(&dir).is_err());
        std::fs::remove_file(image).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    #[ignore = "requires a running official Discord installation"]
    fn verify_local_install_and_custom_location() {
        let found = Detection::scan(None).unwrap();
        let root = found.require().unwrap().root.clone();
        assert!(!found.pids.is_empty());
        assert!(registered().iter().any(|r| same(r, &root)));
        validate(&root).unwrap();
        let dir = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!("Тест клиента {}", std::process::id()));
        let version = dir.join("phoenix-2.0.99");
        std::fs::create_dir_all(&version).unwrap();
        let image = version.join("Discord.exe");
        let source = root.join("Discord.exe");
        std::fs::copy(source, &image).unwrap();
        let picked = manual(&image);
        let valid_patterns = patterns(dir.to_str().unwrap());
        assert!(!valid_patterns.contains(&format!(r"{}\**", dir.display())));
        assert!(valid_patterns.contains(&format!(r"{}\**\Discord.exe", dir.display())));
        let validated = validate(&dir);
        // Same publisher, wrong binary. A renamed updater must not pass.
        std::fs::copy(root.join("Update.exe"), &image).unwrap();
        let impostor = manual(&image);
        std::fs::remove_file(image).unwrap();
        std::fs::remove_dir(&version).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        assert!(impostor.is_err());
        assert_eq!(picked.unwrap().root, dir);
        validated.unwrap();
        println!(
            "Verified running client, signed launcher and alternate local path. Clients: {:?}",
            found.clients
        );
    }
}
