#![cfg(any(windows, test))]

mod app_commands;
#[cfg(windows)]
pub mod desktop;
pub mod hotkeys;
#[cfg(windows)]
pub mod integration;
#[cfg(windows)]
pub mod managed_scripts;
#[cfg(windows)]
mod native;
#[cfg(windows)]
mod system;
#[cfg(windows)]
pub use native::WindowsBackend;

use cast_platform::InstalledApp;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn discover(roots: &[PathBuf]) -> Vec<InstalledApp> {
    let mut apps = BTreeMap::new();
    for root in roots {
        let mut pending = vec![root.clone()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = dir.read_dir() else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    // Skip all reparse points, including junctions into ancestor folders.
                    if meta.file_attributes() & 0x400 != 0 {
                        continue;
                    }
                }
                let path = entry.path();
                if meta.is_dir() {
                    pending.push(path);
                    continue;
                }
                if !meta.is_file()
                    || !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                {
                    continue;
                }
                let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let relative = path.strip_prefix(root).unwrap();
                let app_id = relative.to_string_lossy().replace('\\', "/").to_lowercase();
                apps.entry(app_id.clone()).or_insert_with(|| InstalledApp {
                    app_id,
                    name: name.to_owned(),
                    path: path.clone(),
                    keywords: Vec::new(),
                });
            }
        }
    }
    let mut apps: Vec<_> = apps.into_values().collect();
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps
}

// AppsFolder also lists unpackaged Win32 programs; those are already indexed
// from shortcuts. Only keep package-family-name!application-id identifiers.
fn package_id(id: &str) -> bool {
    let Some((family, application)) = id.split_once('!') else {
        return false;
    };
    id.len() <= 130
        && family.split_once('_').is_some_and(|(name, publisher)| {
            !name.is_empty()
                && publisher.len() == 13
                && publisher.bytes().all(|b| b.is_ascii_alphanumeric())
        })
        && !application.is_empty()
        && [family, application].iter().all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn observation(active: bool, flags: u32) -> Option<bool> {
    // WTS_SESSIONSTATE_LOCK / UNLOCK on Windows 8 and later.
    match (active, flags) {
        (true, 0) => Some(true),
        (true, 1) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn packaged_ids_exclude_shortcuts_and_shell_paths() {
        assert!(package_id("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        for id in [
            "Calculator.lnk",
            "shell:AppsFolder",
            "Foo!App",
            "X_8wekyb3d8bbwe!",
            "X_8wekyb3d8bbwe!../App",
        ] {
            assert!(!package_id(id));
        }
    }

    #[test]
    fn only_an_active_explicit_unlock_allows_private_data() {
        assert_eq!(observation(false, 1), None);
        assert_eq!(observation(true, u32::MAX), None);
        assert_eq!(observation(true, 0), Some(true));
        assert_eq!(observation(true, 1), Some(false));
    }

    #[test]
    fn start_menu_merges_nested_shortcuts_with_user_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let common = dir.path().join("common");
        for root in [&user, &common] {
            fs::create_dir_all(root.join("Tools")).unwrap();
            fs::write(root.join("Tools/Editor.LNK"), []).unwrap();
        }
        fs::write(common.join("Météo.lnk"), []).unwrap();
        fs::write(user.join("desktop.ini"), []).unwrap();
        fs::write(user.join("Web.url"), []).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&common, user.join("alias")).unwrap();

        let apps = discover(&[dir.path().join("missing"), user.clone(), common.clone()]);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Editor");
        assert_eq!(apps[0].path, user.join("Tools/Editor.LNK"));
        assert_eq!(apps[1].name, "Météo");
        assert_eq!(apps[1].path, common.join("Météo.lnk"));
        assert_ne!(apps[0].app_id, apps[1].app_id);
    }
}
