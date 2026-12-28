//! Serialize changes made by settings providers. Retain comments, unrelated
//! tables and symlinked dotfiles, and reject invalid edits before publishing.
use super::PluginActionOutcome;
use cast_config::AeroCastConfig;
use cast_platform::OsProfile;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use toml_edit::DocumentMut;

static WRITER: Mutex<()> = Mutex::new(());

pub(super) fn config_path() -> Result<PathBuf, String> {
    std::env::var_os("AEROCAST_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|dir| dir.join(".aerocast.toml")))
        .ok_or_else(|| "Cannot locate AeroCast configuration".into())
}

pub(super) fn edit_config(
    edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> PluginActionOutcome {
    edit_config_for(OsProfile::current_default(), edit)
}

pub(super) fn edit_config_for(
    profile: OsProfile,
    edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> PluginActionOutcome {
    match config_path().and_then(|path| edit_at(&path, profile, edit)) {
        Ok(()) => PluginActionOutcome::ReloadConfig,
        Err(message) => PluginActionOutcome::Error(message),
    }
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Cannot read configuration: {error}")),
    }
}

fn resolve_target(path: &Path) -> Result<PathBuf, String> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return std::path::absolute(path).map_err(|e| e.to_string());
        }
        Err(e) => return Err(e.to_string()),
    };
    match path.canonicalize() {
        Ok(resolved) => Ok(resolved),
        Err(e) if e.kind() == ErrorKind::NotFound && meta.file_type().is_symlink() => {
            let mut current = std::path::absolute(path).map_err(|e| e.to_string())?;
            for _ in 0..16 {
                match current.symlink_metadata() {
                    Ok(m) if m.file_type().is_symlink() => {
                        let link = fs::read_link(&current).map_err(|e| e.to_string())?;
                        current = if link.is_absolute() {
                            link
                        } else {
                            current.parent().unwrap_or(Path::new("/")).join(link)
                        };
                    }
                    _ => break,
                }
            }
            std::path::absolute(&current).map_err(|e| e.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

fn edit_at(
    path: &Path,
    profile: OsProfile,
    edit: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let _guard = WRITER.lock().map_err(|_| "Settings writer unavailable")?;
    let path = resolve_target(path)?;
    let original = read(&path)?;
    let mut document = original
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| "Fix the invalid TOML before editing settings")?;
    edit(&mut document)?;
    let text = document.to_string();
    AeroCastConfig::parse_for_profile(&text, profile).map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or("Invalid configuration path")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(text.as_bytes())
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if read(&path)? != original {
        return Err("Configuration was edited elsewhere. Try again.".into());
    }
    if original.is_some() {
        file.persist(&path).map_err(|e| e.to_string())?;
    } else {
        file.persist_noclobber(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_preserves_other_settings_and_rejects_invalid_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# keep\n[search]\nmax-results = 25\n").unwrap();
        let change = |code: &str| {
            edit_at(&path, OsProfile::Macos, |doc| {
                doc["search"]["default-currency"] = toml_edit::value(code);
                Ok(())
            })
        };
        change("GBP").unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains("# keep") && saved.contains("max-results = 25") && saved.contains("GBP")
        );
        assert!(change("XYZ").is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), saved);
    }

    #[test]
    fn edit_allows_os_layered_conflict_resolution_and_missing_parent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new_dir").join("config.toml");
        let layered = r#"
[hotkeys]
"builtin.files:search" = "Shift+Command+V"
[os.macos.hotkeys]
"builtin.clipboard:history" = ""
"#;
        edit_at(&path, OsProfile::Macos, |doc| {
            *doc = layered.parse().unwrap();
            Ok(())
        })
        .unwrap();
        assert!(path.exists());
    }
}
