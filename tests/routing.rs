#![cfg(all(windows, feature = "wfp-experimental"))]

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use drover_next::routing::discord_executables;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn finds_legacy_phoenix_media_and_updater_by_exact_path() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("drover-next-test-{}-{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    let expected = [
        r"app-1.0.9273\Discord.exe",
        r"phoenix-2.0.101321\Discord.exe",
        r"phoenix-2.0.101321\discord_media.exe",
        "Update.exe",
    ];
    for path in expected.into_iter().chain([
        r"backup\Discord.exe",
        r"phoenix-fake\Discord.exe",
        r"phoenix-2.0.101321\unrelated.exe",
    ]) {
        let path = fixture.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    let expected: BTreeSet<_> = expected
        .into_iter()
        .map(|name| fixture.0.join(name))
        .collect();
    assert_eq!(discord_executables(&fixture.0).unwrap(), expected);
}
