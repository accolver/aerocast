#![forbid(unsafe_code)]

//! AeroCast CLI. Backup validation and persistence are shared with the launcher.

use cast_cli_args::{
    BackupCliAction, Cli, CliCommand, ExitCode, PluginCliAction, PluginTemplate, parse_deeplink,
};
use cast_ipc::{default_socket_path, send_request_sync};
use cast_plugin_api::{PluginManifest, PluginRuntimeKind};
use cast_plugins_builtin::sync::run_backup;
use cast_protocol::{IpcRequest, IpcResponse};
use clap::Parser;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

const MAX_PLUGIN_COPY_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PLUGIN_COPY_DEPTH: usize = 32;

mod install;
mod password;
mod review;

fn main() {
    let cli = Cli::parse();
    let code = run(cli);
    process::exit(code as i32);
}

fn run(cli: Cli) -> ExitCode {
    let config_override = cli.config.clone();
    if config_override.is_some() && !matches!(&cli.command, CliCommand::Backup { .. }) {
        eprintln!(
            "--config selects a backup configuration only. Set AEROCAST_CONFIG when starting the daemon to use another configuration."
        );
        return ExitCode::Error;
    }
    let inspect = match &cli.command {
        CliCommand::Plugin {
            action: PluginCliAction::Inspect { id },
        } => Some(id.clone()),
        _ => None,
    };
    let human = matches!(
        &cli.command,
        CliCommand::Status { json: false }
            | CliCommand::Plugin {
                action: PluginCliAction::List { json: false }
            }
    );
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
            PluginCliAction::SetPassword { id, name } => {
                return match password::set(&id, &name) {
                    Ok(()) => ExitCode::Ok,
                    Err(e) => {
                        eprintln!("{e}");
                        ExitCode::Error
                    }
                };
            }
            PluginCliAction::Init { name, template } => {
                return scaffold_plugin(&name, template);
            }
            PluginCliAction::Inspect { .. } => IpcRequest::PluginList,
            PluginCliAction::Verify { path } => {
                return verify_plugin_manifest(&path);
            }
            PluginCliAction::Review { id, path } => {
                return review::run(&id, path.as_deref(), None);
            }
            PluginCliAction::Approve {
                id,
                path,
                digest,
                unsandboxed,
            } => {
                return review::run(&id, path.as_deref(), Some((&digest, unsandboxed)));
            }
            PluginCliAction::Unapprove { id } => {
                if let Err(e) = review::revoke(&id) {
                    eprintln!("{e}");
                    return ExitCode::Error;
                }
                println!("Execution approval removed for {id}.");
                notify_reload_config();
                return ExitCode::Ok;
            }
            PluginCliAction::Install { path } => {
                return install::run(&path, false);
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
                if let Err(e) = review::revoke(&id) {
                    eprintln!("{e}");
                    return ExitCode::Error;
                }
                IpcRequest::PluginRevoke { plugin_id: id }
            }
            PluginCliAction::Dev { path } => {
                return install::run(&path, true);
            }
        },
        CliCommand::Backup { action } => match action {
            BackupCliAction::Export { path } => {
                return backup(&path, config_override.as_deref(), true);
            }
            BackupCliAction::Import { path } => {
                return backup(&path, config_override.as_deref(), false);
            }
        },
    };

    send_ipc_and_print(&req, inspect.as_deref(), human)
}

fn send_ipc_and_print(req: &IpcRequest, inspect: Option<&str>, human: bool) -> ExitCode {
    let sock = default_socket_path();
    match send_request_sync(&sock, req) {
        Ok(IpcResponse::Ok { message, data }) => {
            if let Some(d) = data {
                if let Some(id) = inspect {
                    let Some(plugin) = d
                        .as_array()
                        .and_then(|rows| rows.iter().find(|p| p["id"] == id))
                    else {
                        eprintln!("plugin '{id}' not found");
                        return ExitCode::Error;
                    };
                    println!("{plugin:#}");
                } else if human && let Some(rows) = d.as_array() {
                    for row in rows {
                        let status = if row["active"] == true {
                            "active"
                        } else {
                            "inactive"
                        };
                        println!(
                            "{}\t{}\t{status}",
                            row["id"].as_str().unwrap_or_default(),
                            row["name"].as_str().unwrap_or_default()
                        );
                    }
                } else if human && let Some(fields) = d.as_object() {
                    for (key, value) in fields {
                        println!("{key}: {value}");
                    }
                } else {
                    println!("{d:#}");
                }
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
            eprintln!(
                "note: daemon not reachable for live reload ({e}); changes will apply on next start"
            );
        }
    }
}

fn plugins_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let config = app_data("APPDATA").or_else(dirs::config_dir);
    #[cfg(not(windows))]
    let config = dirs::home_dir().map(|home| home.join(".config"));
    config
        .map(|dir| dir.join("aerocast").join("plugins"))
        .ok_or_else(|| "cannot locate plugin directory".into())
}

// Windows' known-folder APIs ignore a process-local profile (e.g. a CLI
// running with its own APPDATA and LOCALAPPDATA). Never use relative roots.
#[cfg(windows)]
fn app_data(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn plugin_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Some(dir) = app_data("LOCALAPPDATA") {
        return Some(dir);
    }
    dirs::data_local_dir()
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

fn unsupported_runtime(name: &str) -> String {
    format!("unsupported plugin runtime {name:?}; use \"stdio\" or \"node-compat\"")
}

fn parse_cli_toml(raw: &str) -> Result<PluginManifest, String> {
    PluginManifest::from_toml_str(raw).map_err(|err| {
        // Unknown spellings (e.g. "quickjs") fail deserialization before the
        // runtime enum can be checked. Don't recommend unavailable adapters.
        if let Ok(table) = raw.parse::<toml::Table>()
            && let Some(name) = table.get("runtime").and_then(toml::Value::as_str)
            && !matches!(name, "stdio" | "node-compat" | "builtin")
        {
            return unsupported_runtime(name);
        }
        err.to_string()
    })
}

fn validate_cli_manifest(manifest: PluginManifest) -> Result<PluginManifest, String> {
    manifest.validate_external().map_err(|e| e.to_string())?;
    match manifest.runtime {
        PluginRuntimeKind::Stdio | PluginRuntimeKind::NodeCompat => Ok(manifest),
        PluginRuntimeKind::Wasm => Err(unsupported_runtime("wasm")),
        PluginRuntimeKind::QuickJs => Err(unsupported_runtime("quick-js")),
        PluginRuntimeKind::ThemeOnly => Err(unsupported_runtime("theme-only")),
        PluginRuntimeKind::Script => Err(unsupported_runtime("script")),
        PluginRuntimeKind::Builtin => Err(unsupported_runtime("builtin")),
    }
}

fn parse_external_manifest_in_dir(dir: &Path) -> Result<PluginManifest, String> {
    let toml_path = dir.join("plugin.toml");
    let pkg_path = dir.join("package.json");
    let manifest = if toml_path.is_file() {
        let raw = fs::read_to_string(&toml_path).map_err(|e| format!("read plugin.toml: {e}"))?;
        parse_cli_toml(&raw)?
    } else if pkg_path.is_file() {
        let raw = fs::read_to_string(&pkg_path).map_err(|e| format!("read package.json: {e}"))?;
        PluginManifest::from_raycast_package_json(&raw).map_err(|e| e.to_string())?
    } else {
        return Err(format!(
            "no plugin.toml or package.json found in {}",
            dir.display()
        ));
    };
    validate_cli_manifest(manifest)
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
        if is_link(&meta) {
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
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!("copy {} -> {}: {e}", src_path.display(), dst_path.display())
            })?;
        } else {
            return Err(format!(
                "refusing to copy special file inside plugin package: {}",
                src_path.display()
            ));
        }
    }
    Ok(())
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also reject junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

fn plugin_database_path() -> Result<PathBuf, String> {
    #[cfg(target_os = "macos")]
    let path =
        dirs::home_dir().map(|dir| dir.join("Library/Application Support/io.aerocast/store.db"));
    #[cfg(not(target_os = "macos"))]
    let path = plugin_data_dir().map(|dir| dir.join("aerocast").join("store.db"));
    path.ok_or_else(|| "cannot locate plugin database".into())
}

fn forget_plugin(id: &str) -> Result<(), String> {
    review::revoke(id)?;
    let path = plugin_database_path()?;
    if path.try_exists().map_err(|e| e.to_string())? {
        cast_storage::Store::open(&path)
            .and_then(|db| db.forget_extension(id))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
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
    if canonical_id.strip_prefix("ext.").unwrap_or(&canonical_id) != stripped {
        eprintln!("plugin directory does not match requested ID");
        return ExitCode::Error;
    }
    if let Err(e) = forget_plugin(&canonical_id) {
        eprintln!("failed to clear plugin credentials: {e}");
        return ExitCode::Error;
    }
    let remove_res = if meta.file_type().is_symlink() || meta.file_type().is_file() {
        fs::remove_file(&target_path)
    } else {
        fs::remove_dir_all(&target_path)
    };
    if let Err(e) = remove_res {
        eprintln!("failed to remove {}: {e}", target_path.display());
        return ExitCode::Error;
    }

    println!(
        "Removed plugin '{canonical_id}' from {}",
        target_path.display()
    );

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

fn read_backup_passphrase() -> Result<Zeroizing<String>, String> {
    let line = if let Ok(value) = std::env::var("AEROCAST_BACKUP_PASSPHRASE")
        && !value.is_empty()
    {
        Zeroizing::new(value)
    } else if io::stdin().is_terminal() {
        Zeroizing::new(
            rpassword::prompt_password("Enter backup passphrase: ")
                .map_err(|e| format!("failed to read hidden passphrase: {e}"))?,
        )
    } else {
        let mut line = Zeroizing::new(String::with_capacity(4099));
        io::stdin()
            .lock()
            .take(4099)
            .read_line(&mut line)
            .map_err(|e| format!("failed to read passphrase from stdin: {e}"))?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        line
    };
    if line.len() > 4096 {
        return Err("passphrase exceeds 4096 bytes".into());
    }
    if line.is_empty() {
        return Err(
            "passphrase must not be empty (set AEROCAST_BACKUP_PASSPHRASE or provide via stdin)"
                .into(),
        );
    }
    Ok(line)
}

fn backup(path: &str, cli_config: Option<&str>, export: bool) -> ExitCode {
    let result = (|| {
        let config = config_path(cli_config)?;
        let passphrase = read_backup_passphrase()?;
        run_backup(path, &config, &passphrase, export)
    })();
    match result {
        Ok(summary) => {
            println!("{summary}");
            if !export {
                notify_reload_config();
            }
            ExitCode::Ok
        }
        Err(err) => {
            eprintln!(
                "backup {} failed: {err}",
                if export { "export" } else { "import" }
            );
            ExitCode::Error
        }
    }
}

fn scaffold_plugin(name: &str, template: PluginTemplate) -> ExitCode {
    if name.is_empty()
        || name.len() > 124
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        eprintln!("invalid plugin name '{name}' (use 1–124 ASCII letters, digits, '-', '_')");
        return ExitCode::Error;
    }
    let (runtime, entrypoint, source) = match template {
        PluginTemplate::Stdio => ("stdio", "bin/main", include_str!("../templates/main.py")),
        PluginTemplate::Js => (
            "node-compat",
            "src/main.js",
            include_str!("../templates/main.js"),
        ),
    };
    let dir = Path::new(name);
    if let Err(e) = fs::create_dir(dir) {
        eprintln!("failed to create directory '{name}': {e}");
        return ExitCode::Error;
    }
    let manifest = format!(
        r#"id = "ext.{name}"
name = "{name}"
version = "0.1.0"
api_version = 1
runtime = "{runtime}"
entrypoint = "{entrypoint}"
description = "AeroCast plugin"

[[commands]]
id = "main"
title = "{name}"
mode = "no-view"
"#
    );
    let entry = dir.join(entrypoint);
    let write = || -> io::Result<()> {
        fs::create_dir(entry.parent().expect("template entrypoint has a parent"))?;
        fs::write(&entry, source)?;
        #[cfg(unix)]
        if matches!(template, PluginTemplate::Stdio) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&entry, fs::Permissions::from_mode(0o755))?;
        }
        fs::write(dir.join("plugin.toml"), manifest)
    };
    if let Err(e) = write() {
        let _ = fs::remove_dir_all(dir);
        eprintln!("failed to scaffold plugin '{name}': {e}");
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
    let pkg_path = if p.is_file() && p.ends_with("package.json") {
        p.to_path_buf()
    } else {
        p.join("package.json")
    };

    let parsed = if toml_path.exists()
        && toml_path.extension().and_then(|e| e.to_str()) == Some("toml")
    {
        fs::read_to_string(&toml_path)
            .map_err(|e| e.to_string())
            .and_then(|s| parse_cli_toml(&s))
    } else if pkg_path.exists() {
        fs::read_to_string(&pkg_path)
            .map_err(|e| e.to_string())
            .and_then(|s| PluginManifest::from_raycast_package_json(&s).map_err(|e| e.to_string()))
    } else {
        Err(format!("no plugin.toml or package.json found at {path}"))
    };

    match parsed.and_then(validate_cli_manifest) {
        Ok(m) => {
            let cap_hash = m.capabilities.canonical_hash();
            let hex: String = cap_hash
                .iter()
                .take(8)
                .map(|b| format!("{b:02x}"))
                .collect();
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
