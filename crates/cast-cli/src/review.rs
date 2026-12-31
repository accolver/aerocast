//! Local, non-executing review. Neither installation nor a broker grant can
//! manufacture an execution approval, even when the daemon is offline.

use super::{
    ExitCode, notify_reload_config, plugins_dir, safe_install_dir_name, validate_plugin_id,
};
use cast_ext_host::approval::{ApprovalStore, ExecutionMode, PackageReview};
use std::path::PathBuf;

fn store() -> Result<ApprovalStore, String> {
    super::plugin_data_dir()
        .map(ApprovalStore::in_data_dir)
        .ok_or_else(|| "cannot locate local data directory for execution approvals".into())
}

pub(super) fn revoke(id: &str) -> Result<(), String> {
    validate_plugin_id(id)?;
    store()?
        .revoke(id)
        .map_err(|e| format!("cannot revoke execution approval: {e}"))
}

pub(super) fn run(id: &str, path: Option<&str>, approval: Option<(&str, bool)>) -> ExitCode {
    match review(id, path, approval) {
        Ok(()) => ExitCode::Ok,
        Err(e) => {
            eprintln!("plugin execution: {e}");
            ExitCode::Error
        }
    }
}

fn review(id: &str, path: Option<&str>, approval: Option<(&str, bool)>) -> Result<(), String> {
    validate_plugin_id(id)?;
    let name = safe_install_dir_name(id)?;
    let root = match path {
        Some(path) => PathBuf::from(path),
        None => plugins_dir()?.join(name),
    };
    let package = PackageReview::read(&root, id)
        .map_err(|e| format!("{root:?}: {e}. For a custom installation use --path <directory>."))?;
    let store = store()?;
    let ext = package.extension();
    if let Some((digest, unsandboxed)) = approval {
        let mode = if unsandboxed {
            ExecutionMode::Unsandboxed
        } else {
            ExecutionMode::Isolated
        };
        store
            .approve(&package, digest, mode)
            .map_err(|e| e.to_string())?;
        println!("Approved {id} ({mode:?}) at {digest}.");
        if unsandboxed {
            eprintln!(
                "Full user privileges: native filesystem, processes and network are unrestricted."
            );
        }
        notify_reload_config();
        return Ok(());
    }

    let manifest = &ext.manifest;
    println!(
        "Package: {id} {:?} ({:?})",
        manifest.version, manifest.runtime
    );
    println!("Directory: {:?}", ext.root_dir);
    println!("Requested broker capabilities: {:?}", manifest.capabilities);
    for command in &manifest.commands {
        let entrypoint = ext
            .resolve_command_entrypoint(&command.id)
            .map(|p| format!("{p:?}"))
            .unwrap_or_else(|_| "missing or invalid".into());
        println!("Command {:?}: {entrypoint}", command.id);
    }
    for (name, len, executable) in package.files() {
        let marker = if executable { "x" } else { "-" };
        println!("{marker} {len:>9} {name:?}");
    }
    let status = match store.approved_mode(&package).map_err(|e| e.to_string())? {
        None => "not approved for these contents",
        Some(ExecutionMode::Isolated) => "isolated",
        Some(ExecutionMode::Unsandboxed) => "UNSANDBOXED (full user privileges)",
    };
    println!("Execution: {status}");
    println!("Execution digest: {}", package.digest());
    println!("Inspect all files before approving. Unsandboxed code has your full OS privileges.");
    println!("Use `aerocast plugin approve {id} <digest>` with the same --path if supplied.");
    Ok(())
}
