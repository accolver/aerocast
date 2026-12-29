//! Encrypted `.aerocast-backup` bundle export and import compatible with `aerocast backup`.

use cast_config::AeroCastConfig;
use cast_platform::OsProfile;
use cast_storage::bundle::{BUNDLE_VERSION, SettingsBundle, decrypt_bundle, encrypt_bundle};
use cast_storage::{StorageError, Store};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

pub(super) const MAX_CONFIG_BYTES: usize = 1024 * 1024;
pub(super) const MAX_SNIPPETS_BYTES: usize = 1024 * 1024;
pub(super) const MAX_WORKSPACE_BYTES: usize = 128 * 1024;
pub(super) const MAX_WORKSPACES: usize = 256;
const MAX_BUNDLE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct BundlePaths {
    pub config_path: PathBuf,
    pub snippets_path: PathBuf,
    pub workspaces_dir: PathBuf,
    pub store_path: PathBuf,
}

impl BundlePaths {
    pub(super) fn resolve(snippets_file: &str) -> Result<Self, String> {
        let config_path = super::config_path()?;
        let snippets_path = expand_tilde_path(snippets_file)?;
        let workspaces_dir = dirs::config_dir()
            .map(|p| p.join("aerocast/workspaces"))
            .ok_or_else(|| "Cannot locate workspaces directory".to_string())?;
        #[cfg(target_os = "macos")]
        let store_path = dirs::home_dir()
            .map(|dir| dir.join("Library/Application Support/io.aerocast/store.db"));
        #[cfg(not(target_os = "macos"))]
        let store_path = dirs::data_local_dir().map(|dir| dir.join("aerocast/store.db"));
        Ok(Self {
            config_path,
            snippets_path,
            workspaces_dir,
            store_path: store_path.ok_or("Cannot locate favorites database")?,
        })
    }
}

fn expand_tilde_path(raw: &str) -> Result<PathBuf, String> {
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or_else(|| "Cannot determine home directory".to_string())?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(raw))
}

pub(super) fn resolve_bundle_file_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.chars().any(|c| c.is_control() || c == '\0')
    {
        return Err("Enter a valid backup file path".into());
    }
    let path = expand_tilde_path(trimmed)?;
    if !path.is_absolute() {
        return Err("Backup file path must be absolute or start with ~/".into());
    }
    Ok(path)
}

fn is_windows_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(super) fn is_safe_workspace_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        && !is_windows_reserved(name)
}

pub(super) fn read_regular_file_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, String> {
    check_parent(path)?;
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        match open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fs::File::from(fd),
            Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
            Err(e) if e == rustix::io::Errno::LOOP => {
                return Err(format!("Refusing to read symlink: {}", path.display()));
            }
            Err(e) => {
                return Err(format!(
                    "Cannot open {}: {}",
                    path.display(),
                    io::Error::from(e)
                ));
            }
        }
    };
    #[cfg(not(unix))]
    let file = {
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Err(format!(
                    "Refusing to read symlink or non-regular file: {}",
                    path.display()
                ));
            }
            Ok(_) => {
                fs::File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?
            }
            Err(e) => return Err(format!("Cannot inspect {}: {e}", path.display())),
        }
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("Cannot inspect {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("Expected a regular file: {}", path.display()));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "File {} exceeds maximum allowed size",
            path.display()
        ));
    }
    Ok(Some(bytes))
}

pub(super) fn read_regular_text_bounded(
    path: &Path,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let Some(bytes) = read_regular_file_bounded(path, max_bytes)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| format!("File {} is not valid UTF-8", path.display()))
}

fn check_parent(path: &Path) -> Result<(), String> {
    for dir in path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
    {
        #[cfg(target_os = "macos")]
        if dir == Path::new("/var") || dir == Path::new("/tmp") {
            continue;
        }
        match dir.symlink_metadata() {
            Ok(meta) if meta.is_dir() => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(format!("Unsafe directory: {}", dir.display())),
        }
    }
    Ok(())
}

fn regular_target(path: &Path) -> Result<bool, String> {
    if !path.is_absolute() {
        return Err("Target file path must be absolute".into());
    }
    check_parent(path)?;
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(format!("Unsafe file: {}", path.display())),
    }
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile, String> {
    regular_target(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid target file path".to_string())?;
    let mut dir_builder = fs::DirBuilder::new();
    dir_builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }
    dir_builder
        .create(parent)
        .map_err(|e| format!("Cannot create directory {}: {e}", parent.display()))?;

    let mut file =
        NamedTempFile::new_in(parent).map_err(|e| format!("Cannot create temp file: {e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|e| format!("Cannot write temp file: {e}"))?;
    Ok(file)
}

fn persist(path: &Path, file: NamedTempFile) -> Result<(), String> {
    regular_target(path)?;
    file.persist(path)
        .map(|_| ())
        .map_err(|e| format!("Cannot save {}: {e}", path.display()))
}

pub(super) fn write_atomic_secure(path: &Path, bytes: &[u8]) -> Result<(), String> {
    persist(path, stage(path, bytes)?)
}

pub(super) fn validate_snippets_toml(src: &str) -> Result<(), String> {
    if src.len() > MAX_SNIPPETS_BYTES
        || src.contains('\0')
        || crate::SnippetsPlugin::parse_toml(src).is_none()
    {
        return Err("Invalid snippets data in backup bundle".into());
    }
    Ok(())
}

pub(super) fn validate_workspace_json(name: &str, content: &str) -> Result<(), String> {
    if !is_safe_workspace_name(name) {
        return Err(format!("Unsafe workspace name '{name}'"));
    }
    if content.len() > MAX_WORKSPACE_BYTES || content.contains('\0') {
        return Err(format!("Workspace '{name}' exceeds size limit"));
    }
    #[derive(Default, serde::Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Workspace {
        apps: Vec<String>,
        urls: Vec<String>,
        desktop: Option<Desktop>,
        windows: Vec<Window>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Desktop {
        AeroGrid(String),
        X11(u32),
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Window {
        id: u64,
        app: String,
        layout: Layout,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Layout {
        Grid(String),
        Rect([i32; 4]),
    }
    let val: Workspace = serde_json::from_str(content)
        .map_err(|_| format!("Workspace '{name}' contains invalid JSON"))?;
    if val.apps.len() + val.urls.len() > 32
        || val.windows.len() > 32
        || (val.desktop.is_none()
            && (!val.windows.is_empty() || val.apps.is_empty() && val.urls.is_empty()))
        || matches!(&val.desktop, Some(Desktop::AeroGrid(id)) if !is_safe_workspace_name(id) || matches!(id.as_str(), "prev" | "next"))
        || val.windows.iter().any(|window| {
            window.app.is_empty()
                || window.app.len() > 256
                || window.app.chars().any(char::is_control)
                || window.app.to_lowercase().contains("aerocast")
                || match (&val.desktop, &window.layout) {
                    (Some(Desktop::AeroGrid(_)), Layout::Grid(mode)) => !matches!(
                        mode.as_str(),
                        "floating" | "h_tiles" | "v_tiles" | "h_accordion" | "v_accordion"
                    ),
                    (Some(Desktop::X11(_index)), Layout::Rect([x, y, width, height])) => {
                        !(1..=u32::MAX as u64).contains(&window.id)
                            || !(-65536..=65536).contains(x)
                            || !(-65536..=65536).contains(y)
                            || !(1..=65536).contains(width)
                            || !(1..=65536).contains(height)
                    }
                    _ => true,
                }
        })
        || val.apps.iter().any(|app| {
            app.trim().is_empty() || app.len() > 256 || app.chars().any(char::is_control)
        })
        || val.urls.iter().any(|raw| {
            raw.len() > 4096
                || raw.contains('\\')
                || raw.chars().any(|c| c.is_control() || c.is_whitespace())
                || !url::Url::parse(raw).is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && raw.split_once("://").is_some_and(|(scheme, rest)| {
                            scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
                        })
                })
        })
    {
        return Err(format!("Invalid workspace '{name}'"));
    }
    Ok(())
}

pub(super) fn collect_workspaces(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    let meta = match dir.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(format!("Cannot inspect workspaces directory: {e}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err("Refusing to read symlinked workspaces directory".into());
    }
    let entries =
        fs::read_dir(dir).map_err(|e| format!("Cannot read workspaces directory: {e}"))?;
    for (index, entry) in entries.enumerate() {
        if index >= 1024 {
            return Err("Too many entries in workspaces directory".into());
        }
        let entry = entry.map_err(|e| format!("Cannot read workspace entry: {e}"))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("Invalid workspace filename")?;
        if out.len() >= MAX_WORKSPACES {
            return Err("Too many workspaces".into());
        }
        if let Some(content) = read_regular_text_bounded(&path, MAX_WORKSPACE_BYTES)? {
            validate_workspace_json(stem, &content)?;
            out.insert(stem.to_string(), content);
        }
    }
    Ok(out)
}

pub(super) fn validate_favorites(keys: &[String]) -> Result<(), String> {
    let mut seen = HashSet::new();
    if keys.len() > 4096
        || keys.iter().any(|key| {
            key.len() > 4096
                || key.chars().any(char::is_control)
                || !seen.insert(key)
                || !key.split_once(':').is_some_and(|(plugin, command)| {
                    !plugin.trim().is_empty() && !command.trim().is_empty()
                })
        })
    {
        return Err("Invalid or duplicate favorite command".into());
    }
    Ok(())
}

pub(super) fn load_favorites(paths: &BundlePaths) -> Result<Vec<String>, String> {
    if !regular_target(&paths.store_path)? {
        return Ok(Vec::new());
    }
    let keys = Store::open(&paths.store_path)
        .and_then(|store| store.load_favorites())
        .map_err(|e| format!("Cannot read favorites: {e}"))?;
    validate_favorites(&keys)?;
    Ok(keys)
}

pub(super) fn save_favorites(paths: &BundlePaths, keys: &[String]) -> Result<(), String> {
    validate_favorites(keys)?;
    if !regular_target(&paths.store_path)? && keys.is_empty() {
        return Ok(());
    }
    Store::open(&paths.store_path)
        .and_then(|mut store| store.save_favorites(keys))
        .map_err(|e| format!("Cannot restore favorites: {e}"))
}

pub(super) fn export_bundle(
    dest_raw: &str,
    passphrase: &str,
    paths: &BundlePaths,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let dest = resolve_bundle_file_path(dest_raw)?;
    if dest == paths.config_path
        || dest == paths.snippets_path
        || dest == paths.store_path
        || dest.starts_with(&paths.workspaces_dir)
    {
        return Err("Backup must not overwrite application data".into());
    }
    let config_toml = read_regular_text_bounded(&paths.config_path, MAX_CONFIG_BYTES)?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    let snippets_toml = read_regular_text_bounded(&paths.snippets_path, MAX_SNIPPETS_BYTES)?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    let workspaces = collect_workspaces(&paths.workspaces_dir)?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    let exported_epoch_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let bundle = SettingsBundle {
        version: BUNDLE_VERSION,
        exported_epoch_secs,
        config_toml,
        snippets_toml,
        favorites: load_favorites(paths)?,
        workspaces,
    };
    validate_bundle(&bundle, OsProfile::current_default())?;
    let encrypted = encrypt_bundle(&bundle, passphrase).map_err(|e| match e {
        StorageError::InvalidBundle(msg) => format!("Cannot export backup: {msg}"),
        other => format!("Cannot encrypt backup bundle: {other}"),
    })?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    write_atomic_secure(&dest, &encrypted)?;
    Ok(summary("Exported encrypted backup to", &dest, &bundle))
}

fn summary(action: &str, path: &Path, bundle: &SettingsBundle) -> String {
    format!(
        "{action} {} (config={}, snippets={}, workspaces={}, favorites={})",
        path.display(),
        bundle.config_toml.is_some(),
        bundle.snippets_toml.is_some(),
        bundle.workspaces.len(),
        bundle.favorites.len()
    )
}

pub(super) fn import_bundle(
    src_raw: &str,
    passphrase: &str,
    profile: OsProfile,
    paths: &BundlePaths,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let src = resolve_bundle_file_path(src_raw)?;
    let bytes = read_regular_file_bounded(&src, MAX_BUNDLE_BYTES)?
        .ok_or_else(|| "Backup file not found".to_string())?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    let bundle = decrypt_bundle(&bytes, passphrase).map_err(|e| match e {
        StorageError::Crypto => "Wrong passphrase or corrupted backup bundle".to_string(),
        StorageError::InvalidBundle(msg) => format!("Invalid backup bundle: {msg}"),
        other => format!("Cannot decrypt backup bundle: {other}"),
    })?;
    if cancelled() {
        return Err("Cancelled".into());
    }

    validate_bundle(&bundle, profile)?;
    let mut files = Vec::new();
    if let Some(config) = &bundle.config_toml {
        files.push((paths.config_path.clone(), config.as_bytes()));
    }
    if let Some(snippets) = &bundle.snippets_toml {
        files.push((paths.snippets_path.clone(), snippets.as_bytes()));
    }
    for (name, content) in &bundle.workspaces {
        files.push((
            paths.workspaces_dir.join(format!("{name}.json")),
            content.as_bytes(),
        ));
    }
    if files
        .iter()
        .any(|(path, _)| path == &paths.store_path || path == &src)
    {
        return Err("Restore would overwrite the database or input archive".into());
    }
    regular_target(&paths.store_path)?;
    restore_files(files, cancelled, || {
        // Legacy launcher bundles always wrote an empty list, even when
        // favorites weren't backed up. Don't erase existing pins in that case.
        if !bundle.favorites.is_empty() {
            save_favorites(paths, &bundle.favorites)?;
        }
        Ok(())
    })?;
    Ok(summary("Imported backup from", &src, &bundle))
}

fn validate_bundle(bundle: &SettingsBundle, profile: OsProfile) -> Result<(), String> {
    validate_favorites(&bundle.favorites)?;
    if let Some(ref cfg_toml) = bundle.config_toml {
        if cfg_toml.len() > MAX_CONFIG_BYTES || cfg_toml.contains('\0') {
            return Err("Invalid configuration in backup bundle".into());
        }
        AeroCastConfig::parse_for_profile(cfg_toml, profile)
            .map_err(|e| format!("Invalid configuration in backup bundle: {e}"))?;
    }
    if let Some(ref snip_toml) = bundle.snippets_toml {
        validate_snippets_toml(snip_toml)?;
    }
    if bundle.workspaces.len() > MAX_WORKSPACES {
        return Err("Backup bundle contains too many workspaces".into());
    }
    for (name, content) in &bundle.workspaces {
        validate_workspace_json(name, content)?;
    }
    Ok(())
}

// Stage replacements and rollback copies on the destination filesystem. SQLite
// commits last, so an error in its transaction can still roll back all files.
pub(super) fn restore_files(
    files: Vec<(PathBuf, &[u8])>,
    cancelled: &dyn Fn() -> bool,
    finish: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let mut staged = Vec::new();
    let mut targets = HashSet::new();
    for (path, bytes) in files {
        if !targets.insert(path.clone()) {
            return Err("Duplicate restore destination".into());
        }
        let previous = read_regular_file_bounded(&path, MAX_CONFIG_BYTES)?
            .map(|old| stage(&path, &old))
            .transpose()?;
        staged.push((path.clone(), stage(&path, bytes)?, previous));
    }
    if cancelled() {
        return Err("Cancelled".into());
    }
    let mut applied = Vec::new();
    let result = (|| {
        for (path, file, previous) in staged {
            persist(&path, file)?;
            applied.push((path, previous));
        }
        finish()
    })();
    if let Err(error) = result {
        let mut failures = Vec::new();
        for (path, previous) in applied.into_iter().rev() {
            let restored = match previous {
                Some(file) => persist(&path, file),
                None => fs::remove_file(&path).map_err(|e| e.to_string()),
            };
            if restored.is_err() {
                failures.push(path.display().to_string());
            }
        }
        if !failures.is_empty() {
            return Err(format!(
                "{error}; rollback failed for {}",
                failures.join(", ")
            ));
        }
        return Err(error);
    }
    Ok(())
}
