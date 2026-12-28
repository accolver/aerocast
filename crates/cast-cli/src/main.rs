#![forbid(unsafe_code)]

//! Thin CLI (`aerocast`) depending on `cast-cli-args`, `cast-protocol`, `cast-ipc`,
//! `cast-plugin-api`, and `cast-storage`. Zero Tokio, zero GPUI, zero OS FFI.

use cast_cli_args::{parse_deeplink, BackupCliAction, Cli, CliCommand, ExitCode, PluginCliAction};
use cast_ipc::{default_socket_path, send_request_sync};
use cast_plugin_api::PluginManifest;
use cast_protocol::{IpcRequest, IpcResponse};
use cast_storage::bundle::{decrypt_bundle, encrypt_bundle, SettingsBundle, BUNDLE_VERSION};
use cast_storage::Store;
use clap::Parser;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PLUGIN_COPY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PLUGIN_COPY_DEPTH: usize = 32;
const MAX_BACKUP_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_WORKSPACE_FILE_BYTES: u64 = 128 * 1024;

fn main() {
    let cli = Cli::parse();
    let code = run(cli);
    process::exit(code as i32);
}

fn run(cli: Cli) -> ExitCode {
    let config_override = cli.config.clone();
    let req = match cli.command {
        CliCommand::Toggle => IpcRequest::Toggle,
        CliCommand::Show => IpcRequest::Show,
        CliCommand::Hide => IpcRequest::Hide,
        CliCommand::ReloadConfig => IpcRequest::ReloadConfig,
        CliCommand::Status { .. } => IpcRequest::Status,
        CliCommand::Doctor => IpcRequest::Doctor,
        CliCommand::Run { stable_key, args } => IpcRequest::RunCommand { stable_key, args },
        CliCommand::Open { url } => {
            if let Err(e) = parse_deeplink(&url) {
                eprintln!("invalid deeplink: {e}");
                return ExitCode::Error;
            }
            IpcRequest::OpenDeeplink { url }
        }
        CliCommand::Plugin { action } => match action {
            PluginCliAction::List { .. } => IpcRequest::PluginList,
            PluginCliAction::Init { name, template } => {
                return scaffold_plugin(&name, &template);
            }
            PluginCliAction::Inspect { id } => {
                println!("Inspecting plugin '{id}' via daemon...");
                IpcRequest::PluginList
            }
            PluginCliAction::Verify { path } => {
                return verify_plugin_manifest(&path);
            }
            PluginCliAction::Install { path } => {
                return install_plugin(&path);
            }
            PluginCliAction::Remove { id } => {
                return remove_plugin(&id);
            }
            PluginCliAction::Grant { id } => {
                if let Err(e) = validate_plugin_id(&id) {
                    eprintln!("invalid plugin id: {e}");
                    return ExitCode::Error;
                }
                IpcRequest::PluginGrant { plugin_id: id }
            }
            PluginCliAction::Revoke { id } => {
                if let Err(e) = validate_plugin_id(&id) {
                    eprintln!("invalid plugin id: {e}");
                    return ExitCode::Error;
                }
                IpcRequest::PluginRevoke { plugin_id: id }
            }
            PluginCliAction::Dev { path } => {
                return dev_plugin(&path);
            }
        },
        CliCommand::Backup { action } => match action {
            BackupCliAction::Export { path } => {
                return backup_export(&path, config_override.as_deref());
            }
            BackupCliAction::Import { path } => {
                return backup_import(&path, config_override.as_deref());
            }
        },
    };

    send_ipc_and_print(&req)
}

fn send_ipc_and_print(req: &IpcRequest) -> ExitCode {
    let sock = default_socket_path();
    match send_request_sync(&sock, req) {
        Ok(IpcResponse::Ok { message, data }) => {
            if let Some(d) = data {
                println!("{}", serde_json::to_string_pretty(&d).unwrap_or_default());
            } else if let Some(m) = message {
                println!("{m}");
            }
            ExitCode::Ok
        }
        Ok(IpcResponse::Error { code, message }) => {
            eprintln!("error [{code}]: {message}");
            ExitCode::Error
        }
        Err(e) => {
            eprintln!(
                "failed to reach aerocast-daemon at {}: {e}\nHint: start the daemon with `cargo run --bin aerocast-daemon`",
                sock.display()
            );
            ExitCode::Error
        }
    }
}

fn notify_reload_config() {
    let sock = default_socket_path();
    match send_request_sync(&sock, &IpcRequest::ReloadConfig) {
        Ok(IpcResponse::Ok { .. }) => {
            println!("Triggered daemon config reload.");
        }
        Ok(IpcResponse::Error { code, message }) => {
            eprintln!("warning: daemon reload returned error [{code}]: {message}");
        }
        Err(e) => {
            eprintln!("note: daemon not reachable for live reload ({e}); changes will apply on next start");
        }
    }
}

fn plugins_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot determine home directory".to_string())?;
    Ok(home.join(".config/aerocast/plugins"))
}

fn config_path(cli_override: Option<&str>) -> Result<PathBuf, String> {
    if let Some(p) = cli_override {
        return Ok(PathBuf::from(p));
    }
    if let Some(env_p) = std::env::var_os("AEROCAST_CONFIG").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(env_p));
    }
    let home = dirs::home_dir().ok_or_else(|| "cannot determine home directory".to_string())?;
    Ok(home.join(".aerocast.toml"))
}

fn snippets_path() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "cannot determine home directory".to_string())?;
    Ok(home.join(".config/aerocast/snippets.toml"))
}

fn workspaces_dir() -> Result<PathBuf, String> {
    let cfg = dirs::config_dir().ok_or_else(|| "cannot determine config directory".to_string())?;
    Ok(cfg.join("aerocast/workspaces"))
}

fn store_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/io.aerocast/store.db")
    }
    #[cfg(not(target_os = "macos"))]
    {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("aerocast/store.db")
    }
}

fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || id.starts_with('.')
        || id.contains("..")
        || id.contains('/')
        || id.contains('\\')
        || id.contains(':')
        || id.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("invalid plugin id '{id}'"));
    }
    Ok(())
}

fn safe_install_dir_name(plugin_id: &str) -> Result<String, String> {
    let raw = plugin_id.strip_prefix("ext.").unwrap_or(plugin_id);
    if raw.is_empty()
        || raw.len() > 128
        || raw.starts_with('.')
        || raw.contains("..")
        || !raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(format!(
            "cannot derive safe directory name from plugin id '{plugin_id}'"
        ));
    }
    Ok(raw.to_string())
}

fn parse_external_manifest_in_dir(dir: &Path) -> Result<PluginManifest, String> {
    let toml_path = dir.join("plugin.toml");
    let pkg_path = dir.join("package.json");
    let manifest = if toml_path.is_file() {
        let raw = fs::read_to_string(&toml_path).map_err(|e| format!("read plugin.toml: {e}"))?;
        PluginManifest::from_toml_str(&raw).map_err(|e| e.to_string())?
    } else if pkg_path.is_file() {
        let raw = fs::read_to_string(&pkg_path).map_err(|e| format!("read package.json: {e}"))?;
        PluginManifest::from_raycast_package_json(&raw).map_err(|e| e.to_string())?
    } else {
        return Err(format!(
            "no plugin.toml or package.json found in {}",
            dir.display()
        ));
    };
    manifest.validate_external().map_err(|e| e.to_string())?;
    Ok(manifest)
}

fn copy_dir_no_symlinks(
    src: &Path,
    dst: &Path,
    depth: usize,
    total_bytes: &mut u64,
) -> Result<(), String> {
    if depth > MAX_PLUGIN_COPY_DEPTH {
        return Err("plugin directory nesting exceeds maximum depth".into());
    }
    fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("read dir entry: {e}"))?;
        let name = entry.file_name();
        let src_path = entry.path();
        let meta = fs::symlink_metadata(&src_path)
            .map_err(|e| format!("stat {}: {e}", src_path.display()))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            return Err(format!(
                "refusing to copy symlink inside plugin package: {}",
                src_path.display()
            ));
        }
        let dst_path = dst.join(&name);
        if ft.is_dir() {
            copy_dir_no_symlinks(&src_path, &dst_path, depth + 1, total_bytes)?;
        } else if ft.is_file() {
            *total_bytes = total_bytes
                .checked_add(meta.len())
                .ok_or_else(|| "plugin package size overflow".to_string())?;
            if *total_bytes > MAX_PLUGIN_COPY_BYTES {
                return Err("plugin package exceeds 64 MiB install limit".into());
            }
            fs::copy(&src_path, &dst_path)
                .map_err(|e| format!("copy {} -> {}: {e}", src_path.display(), dst_path.display()))?;
        } else {
            return Err(format!(
                "refusing to copy special file inside plugin package: {}",
                src_path.display()
            ));
        }
    }
    Ok(())
}

fn install_plugin(path: &str) -> ExitCode {
    let src = Path::new(path);
    if !src.is_dir() {
        eprintln!("plugin source '{}' is not a directory", src.display());
        return ExitCode::Error;
    }
    let src_canon = match fs::canonicalize(src) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("failed to resolve '{}': {e}", src.display());
            return ExitCode::Error;
        }
    };
    let manifest = match parse_external_manifest_in_dir(&src_canon) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("INVALID plugin manifest: {e}");
            return ExitCode::Error;
        }
    };
    let dir_name = match safe_install_dir_name(manifest.id.as_str()) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::Error;
        }
    };
    let root = match plugins_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::Error;
        }
    };
    if let Err(e) = fs::create_dir_all(&root) {
        eprintln!("failed to create {}: {e}", root.display());
        return ExitCode::Error;
    }

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let staging = root.join(format!(".{dir_name}.staging.{ts}"));
    let mut total_bytes = 0u64;
    if let Err(e) = copy_dir_no_symlinks(&src_canon, &staging, 0, &mut total_bytes) {
        let _ = fs::remove_dir_all(&staging);
        eprintln!("plugin install failed: {e}");
        return ExitCode::Error;
    }

    let target = root.join(&dir_name);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        let rm = if meta.file_type().is_symlink() || meta.file_type().is_file() {
            fs::remove_file(&target)
        } else {
            fs::remove_dir_all(&target)
        };
        if let Err(e) = rm {
            let _ = fs::remove_dir_all(&staging);
            eprintln!("failed to replace existing plugin at {}: {e}", target.display());
            return ExitCode::Error;
        }
    }

    if let Err(e) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        eprintln!("failed to finalize plugin install at {}: {e}", target.display());
        return ExitCode::Error;
    }

    println!(
        "Installed plugin '{}' into {}",
        manifest.id.as_str(),
        target.display()
    );
    notify_reload_config();
    ExitCode::Ok
}

fn remove_plugin(id: &str) -> ExitCode {
    if let Err(e) = validate_plugin_id(id) {
        eprintln!("{e}");
        return ExitCode::Error;
    }
    if id.starts_with("builtin.") {
        eprintln!("cannot remove built-in plugin '{id}'");
        return ExitCode::Error;
    }
    let root = match plugins_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::Error;
        }
    };

    let stripped = id.strip_prefix("ext.").unwrap_or(id);
    let mut target: Option<(PathBuf, String)> = None;
    for candidate_name in [stripped, id] {
        let p = root.join(candidate_name);
        if fs::symlink_metadata(&p).is_ok() {
            let canonical_id = parse_external_manifest_in_dir(&p)
                .map(|m| m.id.0)
                .unwrap_or_else(|_| {
                    if id.starts_with("ext.") {
                        id.to_string()
                    } else {
                        format!("ext.{id}")
                    }
                });
            target = Some((p, canonical_id));
            break;
        }
    }

    if target.is_none() {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(m) = parse_external_manifest_in_dir(&p) {
                    if m.id.as_str() == id || m.id.as_str().strip_prefix("ext.") == Some(stripped) {
                        target = Some((p, m.id.0));
                        break;
                    }
                }
            }
        }
    }

    let Some((target_path, canonical_id)) = target else {
        eprintln!("plugin '{id}' not found in {}", root.display());
        return ExitCode::Error;
    };

    let meta = match fs::symlink_metadata(&target_path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("failed to inspect {}: {e}", target_path.display());
            return ExitCode::Error;
        }
    };
    let remove_res = if meta.file_type().is_symlink() || meta.file_type().is_file() {
        fs::remove_file(&target_path)
    } else {
        fs::remove_dir_all(&target_path)
    };
    if let Err(e) = remove_res {
        eprintln!("failed to remove {}: {e}", target_path.display());
        return ExitCode::Error;
    }

    println!("Removed plugin '{canonical_id}' from {}", target_path.display());

    let sock = default_socket_path();
    match send_request_sync(
        &sock,
        &IpcRequest::PluginRevoke {
            plugin_id: canonical_id,
        },
    ) {
        Ok(IpcResponse::Ok { .. }) => println!("Revoked plugin capability grant."),
        Ok(IpcResponse::Error { code, message }) => {
            eprintln!("warning: revoke returned error [{code}]: {message}");
        }
        Err(e) => {
            eprintln!("note: daemon not reachable to revoke grant ({e})");
        }
    }
    notify_reload_config();
    ExitCode::Ok
}

fn dev_plugin(path: &str) -> ExitCode {
    let src = Path::new(path);
    if !src.is_dir() {
        eprintln!("dev extension path '{}' is not a directory", src.display());
        return ExitCode::Error;
    }
    let src_canon = match fs::canonicalize(src) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("failed to resolve '{}': {e}", src.display());
            return ExitCode::Error;
        }
    };
    let manifest = match parse_external_manifest_in_dir(&src_canon) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("INVALID dev plugin manifest: {e}");
            return ExitCode::Error;
        }
    };
    let dir_name = match safe_install_dir_name(manifest.id.as_str()) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::Error;
        }
    };
    let root = match plugins_dir() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::Error;
        }
    };
    if let Err(e) = fs::create_dir_all(&root) {
        eprintln!("failed to create {}: {e}", root.display());
        return ExitCode::Error;
    }

    let target = root.join(&dir_name);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        let rm = if meta.file_type().is_symlink() || meta.file_type().is_file() {
            fs::remove_file(&target)
        } else {
            fs::remove_dir_all(&target)
        };
        if let Err(e) = rm {
            eprintln!("failed to replace existing plugin at {}: {e}", target.display());
            return ExitCode::Error;
        }
    }

    #[cfg(unix)]
    {
        if let Err(e) = std::os::unix::fs::symlink(&src_canon, &target) {
            eprintln!("failed to link dev plugin at {}: {e}", target.display());
            return ExitCode::Error;
        }
        println!(
            "Linked dev plugin '{}' -> {}",
            target.display(),
            src_canon.display()
        );
    }
    #[cfg(not(unix))]
    {
        let mut total_bytes = 0u64;
        if let Err(e) = copy_dir_no_symlinks(&src_canon, &target, 0, &mut total_bytes) {
            let _ = fs::remove_dir_all(&target);
            eprintln!("failed to install dev plugin: {e}");
            return ExitCode::Error;
        }
        println!(
            "Installed dev plugin '{}' into {}",
            manifest.id.as_str(),
            target.display()
        );
    }

    notify_reload_config();
    ExitCode::Ok
}

fn read_backup_passphrase() -> Result<String, String> {
    if let Ok(val) = std::env::var("AEROCAST_BACKUP_PASSPHRASE") {
        if !val.is_empty() {
            return Ok(val);
        }
    }
    let mut stderr = io::stderr();
    let _ = write!(stderr, "Enter backup passphrase: ");
    let _ = stderr.flush();
    let mut line = String::new();
    io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| format!("failed to read passphrase from stdin: {e}"))?;
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    if line.is_empty() {
        return Err("passphrase must not be empty (set AEROCAST_BACKUP_PASSPHRASE or provide via stdin)".into());
    }
    Ok(line)
}

fn is_safe_workspace_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
}

fn backup_export(out_path: &str, cli_config: Option<&str>) -> ExitCode {
    let passphrase = match read_backup_passphrase() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("backup export failed: {e}");
            return ExitCode::Error;
        }
    };

    let cfg_path = match config_path(cli_config) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("backup export failed: {e}");
            return ExitCode::Error;
        }
    };
    let config_toml = if cfg_path.is_file() {
        match fs::read_to_string(&cfg_path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("failed to read {}: {e}", cfg_path.display());
                return ExitCode::Error;
            }
        }
    } else {
        None
    };

    let snip_path = match snippets_path() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("backup export failed: {e}");
            return ExitCode::Error;
        }
    };
    let snippets_toml = if snip_path.is_file() {
        match fs::read_to_string(&snip_path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("failed to read {}: {e}", snip_path.display());
                return ExitCode::Error;
            }
        }
    } else {
        None
    };

    let mut workspaces = BTreeMap::new();
    if let Ok(ws_dir) = workspaces_dir() {
        if let Ok(entries) = fs::read_dir(&ws_dir) {
            for entry in entries.take(1024).flatten() {
                let p = entry.path();
                let Ok(meta) = fs::symlink_metadata(&p) else {
                    continue;
                };
                if !meta.file_type().is_file() || meta.len() > MAX_WORKSPACE_FILE_BYTES {
                    continue;
                }
                if p.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !is_safe_workspace_name(stem) {
                    continue;
                }
                if let Ok(content) = fs::read_to_string(&p) {
                    workspaces.insert(stem.to_string(), content);
                }
            }
        }
    }

    let db_path = store_path();
    let favorites = if db_path.is_file() {
        match Store::open(&db_path).and_then(|store| store.load_favorites()) {
            Ok(favs) => favs,
            Err(e) => {
                eprintln!("warning: could not read favorites from {}: {e}", db_path.display());
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    let exported_epoch_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let bundle = SettingsBundle {
        version: BUNDLE_VERSION,
        exported_epoch_secs,
        config_toml,
        snippets_toml,
        favorites,
        workspaces,
    };

    let encrypted = match encrypt_bundle(&bundle, &passphrase) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("failed to encrypt backup bundle: {e}");
            return ExitCode::Error;
        }
    };

    let dest = Path::new(out_path);
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("failed to create {}: {e}", parent.display());
            return ExitCode::Error;
        }
    }
    if let Err(e) = fs::write(dest, &encrypted) {
        eprintln!("failed to write {}: {e}", dest.display());
        return ExitCode::Error;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dest, fs::Permissions::from_mode(0o600));
    }

    println!(
        "Exported encrypted backup to {} (config={}, snippets={}, workspaces={}, favorites={})",
        dest.display(),
        bundle.config_toml.is_some(),
        bundle.snippets_toml.is_some(),
        bundle.workspaces.len(),
        bundle.favorites.len()
    );
    ExitCode::Ok
}

fn backup_import(in_path: &str, cli_config: Option<&str>) -> ExitCode {
    let passphrase = match read_backup_passphrase() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("backup import failed: {e}");
            return ExitCode::Error;
        }
    };

    let src = Path::new(in_path);
    let file = match fs::File::open(src) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("failed to open {}: {e}", src.display());
            return ExitCode::Error;
        }
    };
    let mut bytes = Vec::new();
    if let Err(e) = file
        .take(MAX_BACKUP_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
    {
        eprintln!("failed to read {}: {e}", src.display());
        return ExitCode::Error;
    }
    if bytes.len() as u64 > MAX_BACKUP_FILE_BYTES {
        eprintln!("backup file exceeds 8 MiB limit");
        return ExitCode::Error;
    }

    let bundle = match decrypt_bundle(&bytes, &passphrase) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("failed to decrypt backup bundle: {e}");
            return ExitCode::Error;
        }
    };

    for name in bundle.workspaces.keys() {
        if !is_safe_workspace_name(name) {
            eprintln!("refusing to import unsafe workspace name '{name}'");
            return ExitCode::Error;
        }
    }

    if let Some(ref config_toml) = bundle.config_toml {
        let cfg_path = match config_path(cli_config) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("backup import failed: {e}");
                return ExitCode::Error;
            }
        };
        if let Some(parent) = cfg_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!("failed to create {}: {e}", parent.display());
                return ExitCode::Error;
            }
        }
        if let Err(e) = fs::write(&cfg_path, config_toml) {
            eprintln!("failed to write {}: {e}", cfg_path.display());
            return ExitCode::Error;
        }
    }

    if let Some(ref snippets_toml) = bundle.snippets_toml {
        let snip_path = match snippets_path() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("backup import failed: {e}");
                return ExitCode::Error;
            }
        };
        if let Some(parent) = snip_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!("failed to create {}: {e}", parent.display());
                return ExitCode::Error;
            }
        }
        if let Err(e) = fs::write(&snip_path, snippets_toml) {
            eprintln!("failed to write {}: {e}", snip_path.display());
            return ExitCode::Error;
        }
    }

    if !bundle.workspaces.is_empty() {
        let ws_dir = match workspaces_dir() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("backup import failed: {e}");
                return ExitCode::Error;
            }
        };
        if let Err(e) = fs::create_dir_all(&ws_dir) {
            eprintln!("failed to create {}: {e}", ws_dir.display());
            return ExitCode::Error;
        }
        for (name, content) in &bundle.workspaces {
            let dest = ws_dir.join(format!("{name}.json"));
            if let Err(e) = fs::write(&dest, content) {
                eprintln!("failed to write workspace {}: {e}", dest.display());
                return ExitCode::Error;
            }
        }
    }

    if !bundle.favorites.is_empty() {
        let db_path = store_path();
        match Store::open(&db_path).and_then(|mut store| store.save_favorites(&bundle.favorites)) {
            Ok(()) => {}
            Err(e) => {
                eprintln!("failed to restore favorites to {}: {e}", db_path.display());
                return ExitCode::Error;
            }
        }
    }

    println!(
        "Imported backup from {} (config={}, snippets={}, workspaces={}, favorites={})",
        src.display(),
        bundle.config_toml.is_some(),
        bundle.snippets_toml.is_some(),
        bundle.workspaces.len(),
        bundle.favorites.len()
    );
    notify_reload_config();
    ExitCode::Ok
}

fn scaffold_plugin(name: &str, template: &str) -> ExitCode {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        eprintln!("invalid plugin name '{name}' (use a-z, 0-9, '-', '_')");
        return ExitCode::Error;
    }
    let runtime = match template {
        "stdio" => "stdio",
        "wasm" => "wasm",
        "ts" | "quickjs" => "quick-js",
        "theme" => "theme-only",
        other => {
            eprintln!("unsupported template '{other}' (expected stdio|wasm|ts|theme)");
            return ExitCode::Error;
        }
    };
    let dir = Path::new(name);
    if dir.exists() {
        eprintln!("directory '{name}' already exists");
        return ExitCode::Error;
    }
    if let Err(e) = fs::create_dir_all(dir) {
        eprintln!("failed to create directory: {e}");
        return ExitCode::Error;
    }
    let manifest = format!(
        "id = \"ext.{name}\"\nname = \"{name}\"\nversion = \"0.1.0\"\napi_version = 1\nruntime = \"{runtime}\"\ndescription = \"AeroCast plugin\"\n\n[[commands]]\nid = \"main\"\ntitle = \"{name}\"\nmode = \"view\"\n"
    );
    if let Err(e) = fs::write(dir.join("plugin.toml"), manifest) {
        eprintln!("failed to write plugin.toml: {e}");
        return ExitCode::Error;
    }
    println!("Scaffolded AeroCast plugin '{name}' (runtime={runtime}) in ./{name}/plugin.toml");
    ExitCode::Ok
}

fn verify_plugin_manifest(path: &str) -> ExitCode {
    let p = Path::new(path);
    let toml_path = if p.is_dir() {
        p.join("plugin.toml")
    } else {
        p.to_path_buf()
    };
    let pkg_path = p.join("package.json");

    let parsed = if toml_path.exists()
        && toml_path.extension().and_then(|e| e.to_str()) == Some("toml")
    {
        fs::read_to_string(&toml_path)
            .map_err(|e| e.to_string())
            .and_then(|s| PluginManifest::from_toml_str(&s).map_err(|e| e.to_string()))
    } else if pkg_path.exists() {
        fs::read_to_string(&pkg_path)
            .map_err(|e| e.to_string())
            .and_then(|s| PluginManifest::from_raycast_package_json(&s).map_err(|e| e.to_string()))
    } else {
        Err(format!("no plugin.toml or package.json found at {path}"))
    };

    match parsed {
        Ok(m) => {
            let cap_hash = m.capabilities.canonical_hash();
            let hex: String = cap_hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
            println!(
                "VALID plugin '{}' (runtime={:?}, commands={}, cap_hash={}...)",
                m.id.as_str(),
                m.runtime,
                m.commands.len(),
                hex
            );
            ExitCode::Ok
        }
        Err(e) => {
            eprintln!("INVALID manifest: {e}");
            ExitCode::Error
        }
    }
}
