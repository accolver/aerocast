//! Encrypted `.aerocast-backup` bundle export and import compatible with `aerocast backup`.

use cast_config::AeroCastConfig;
use cast_platform::OsProfile;
use cast_storage::StorageError;
use cast_storage::bundle::{BUNDLE_VERSION, SettingsBundle, decrypt_bundle, encrypt_bundle};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
}

impl BundlePaths {
    pub(super) fn resolve(snippets_file: &str) -> Result<Self, String> {
        let config_path = super::config_path()?;
        let snippets_path = expand_tilde_path(snippets_file)?;
        let workspaces_dir = dirs::config_dir()
            .map(|p| p.join("aerocast/workspaces"))
            .ok_or_else(|| "Cannot locate workspaces directory".to_string())?;
        Ok(Self {
            config_path,
            snippets_path,
            workspaces_dir,
        })
    }
}

fn expand_tilde_path(raw: &str) -> Result<PathBuf, String> {
    if let Some(rest) = raw.strip_prefix("~/") {
        let home = dirs::home_dir()
            .ok_or_else(|| "Cannot determine home directory".to_string())?;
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
            Ok(_) => fs::File::open(path)
                .map_err(|e| format!("Cannot open {}: {e}", path.display()))?,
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

pub(super) fn write_atomic_secure(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Target file path must be absolute".into());
    }
    if let Ok(meta) = path.symlink_metadata()
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return Err(format!(
            "Refusing to overwrite symlink or non-regular file: {}",
            path.display()
        ));
    }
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

    let mut rand = [0u8; 8];
    getrandom::fill(&mut rand).map_err(|e| format!("Cannot allocate temp file: {e}"))?;
    let mut suffix = String::with_capacity(16);
    for b in rand {
        let _ = write!(&mut suffix, "{b:02x}");
    }
    let tmp = parent.join(format!(".aerocast-bundle-{suffix}.tmp"));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
        opts.custom_flags((OFlags::NOFOLLOW | OFlags::CLOEXEC).bits() as i32);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("Cannot create temp file: {e}"))?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot write temp file: {e}"));
    }
    drop(file);

    if let Ok(meta) = path.symlink_metadata()
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "Refusing to overwrite symlink or non-regular file: {}",
            path.display()
        ));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot save {}: {e}", path.display()));
    }
    Ok(())
}

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SnippetsFile {
    #[serde(default)]
    snippets: Vec<SnippetItem>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SnippetItem {
    id: String,
    name: String,
    text: String,
}

pub(super) fn validate_snippets_toml(src: &str) -> Result<(), String> {
    if src.len() > MAX_SNIPPETS_BYTES || src.contains('\0') {
        return Err("Invalid snippets data in backup bundle".into());
    }
    let parsed: SnippetsFile =
        toml::from_str(src).map_err(|_| "Invalid snippets TOML format".to_string())?;
    if parsed.snippets.len() > 1024 {
        return Err("Too many snippets (max 1024)".into());
    }
    let mut ids = HashSet::new();
    for s in &parsed.snippets {
        if s.id.is_empty()
            || s.id.len() > 128
            || !s
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || !ids.insert(&s.id)
            || s.name.trim().is_empty()
            || s.name.len() > 256
            || s.name.chars().any(char::is_control)
            || s.text.is_empty()
            || s.text.contains('\0')
            || s.text == "{cursor}"
            || s.text.matches("{cursor}").count() > 1
        {
            return Err("Invalid snippet entry in snippets.toml".into());
        }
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
    let val: serde_json::Value = serde_json::from_str(content)
        .map_err(|_| format!("Workspace '{name}' contains invalid JSON"))?;
    if !val.is_object() {
        return Err(format!("Workspace '{name}' must be a JSON object"));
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
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Cannot read workspaces directory: {e}"))?;
    for entry in entries.take(1024).flatten() {
        if out.len() >= MAX_WORKSPACES {
            break;
        }
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !is_safe_workspace_name(stem) {
            continue;
        }
        // Skip symlinks/non-regular entries cleanly when scanning.
        let Ok(entry_meta) = path.symlink_metadata() else {
            continue;
        };
        if entry_meta.file_type().is_symlink() || !entry_meta.is_file() {
            continue;
        }
        if let Some(content) = read_regular_text_bounded(&path, MAX_WORKSPACE_BYTES)? {
            validate_workspace_json(stem, &content)?;
            out.insert(stem.to_string(), content);
        }
    }
    Ok(out)
}

pub(super) fn export_bundle(
    dest_raw: &str,
    passphrase: &str,
    paths: &BundlePaths,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let dest = resolve_bundle_file_path(dest_raw)?;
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
        favorites: Vec::new(),
        workspaces,
    };
    let encrypted = encrypt_bundle(&bundle, passphrase).map_err(|e| match e {
        StorageError::InvalidBundle(msg) => format!("Cannot export backup: {msg}"),
        other => format!("Cannot encrypt backup bundle: {other}"),
    })?;
    if cancelled() {
        return Err("Cancelled".into());
    }
    write_atomic_secure(&dest, &encrypted)?;
    Ok(())
}

pub(super) fn import_bundle(
    src_raw: &str,
    passphrase: &str,
    profile: OsProfile,
    paths: &BundlePaths,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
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

    // Validate EVERY artifact in the bundle before touching disk.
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
    if cancelled() {
        return Err("Cancelled".into());
    }

    // Persist validated files atomically.
    if let Some(ref cfg_toml) = bundle.config_toml {
        write_atomic_secure(&paths.config_path, cfg_toml.as_bytes())?;
    }
    if let Some(ref snip_toml) = bundle.snippets_toml {
        write_atomic_secure(&paths.snippets_path, snip_toml.as_bytes())?;
    }
    if !bundle.workspaces.is_empty() {
        if let Ok(meta) = paths.workspaces_dir.symlink_metadata()
            && (meta.file_type().is_symlink() || !meta.is_dir())
        {
            return Err("Refusing to write into symlinked workspaces directory".into());
        }
        let mut dir_builder = fs::DirBuilder::new();
        dir_builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir_builder.mode(0o700);
        }
        dir_builder
            .create(&paths.workspaces_dir)
            .map_err(|e| format!("Cannot create workspaces directory: {e}"))?;
        for (name, content) in &bundle.workspaces {
            let target = paths.workspaces_dir.join(format!("{name}.json"));
            write_atomic_secure(&target, content.as_bytes())?;
        }
    }
    Ok(())
}
