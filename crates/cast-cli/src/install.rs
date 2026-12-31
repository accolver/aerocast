//! Install and dev publish snapshots: extension discovery skips directory links.
use super::{
    ExitCode, PluginManifest, copy_dir_no_symlinks, forget_plugin, is_link, notify_reload_config,
    parse_external_manifest_in_dir, plugins_dir, safe_install_dir_name,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub(super) fn run(path: &str, dev: bool) -> ExitCode {
    match deploy(Path::new(path)) {
        Ok((id, target)) => {
            let kind = if dev { "dev snapshot" } else { "plugin" };
            println!("Installed {kind} '{id}' into {}", target.display());
            println!("Before running, review the installed files: aerocast plugin review {id}");
            if dev {
                println!("Run `aerocast plugin dev` with the source path again after editing.");
            }
            notify_reload_config();
            ExitCode::Ok
        }
        Err(error) => {
            eprintln!("plugin install failed: {error}");
            ExitCode::Error
        }
    }
}

fn checked_manifest(dir: &Path) -> Result<PluginManifest, String> {
    // A symlink or a manifest too large for discovery cannot establish ownership.
    for name in ["plugin.toml", "package.json"] {
        let path = dir.join(name);
        match path.symlink_metadata() {
            Ok(meta) if !is_link(&meta) && meta.is_file() && meta.len() <= 512 * 1024 => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            _ => return Err(format!("unsafe or oversized manifest: {}", path.display())),
        }
    }
    parse_external_manifest_in_dir(dir)
}

fn regular_directory(dir: &Path) -> bool {
    dir.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn require_owner(dir: &Path, id: &str) -> Result<(), String> {
    if !regular_directory(dir) {
        return Err(format!("not a regular plugin directory: {}", dir.display()));
    }
    let manifest = checked_manifest(dir)?;
    if manifest.id.as_str() != id {
        return Err(format!(
            "plugin ID mismatch: expected '{id}', found '{}'",
            manifest.id.as_str()
        ));
    }
    Ok(())
}

// Serialize removal with installation, including the rename gap during upgrades.
fn lock_root(root: &Path) -> Result<fs::File, String> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(root.join(".install.lock"))
            .map_err(|e| format!("cannot lock plugin directory: {e}"))
    }
    #[cfg(not(windows))]
    {
        let lock = fs::File::open(root).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| format!("cannot lock plugin directory: {e}"))?;
        Ok(lock)
    }
}

pub(super) fn remove(id: &str) -> Result<(PathBuf, String), String> {
    let name = safe_install_dir_name(id)?;
    let root = plugins_dir()?;
    if !regular_directory(&root) {
        return Err(format!(
            "not a regular plugin directory: {}",
            root.display()
        ));
    }
    let _lock = lock_root(&root)?;
    // An ID is not proof that a directory belongs to AeroCast. Only select
    // actual children whose external manifest matches, including legacy names.
    let mut found = None;
    for entry in fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') || !regular_directory(&path) {
            continue;
        }
        let Ok(manifest) = checked_manifest(&path) else {
            continue;
        };
        let actual = manifest.id.0;
        if actual == id || actual.strip_prefix("ext.") == Some(name.as_str()) {
            if found.is_some() {
                return Err(format!("multiple installations match plugin '{id}'"));
            }
            found = Some((path, actual));
        }
    }
    let (path, actual) =
        found.ok_or_else(|| format!("no verified installation of '{id}' in {}", root.display()))?;
    require_owner(&path, &actual)?;
    forget_plugin(&actual).map_err(|e| format!("clear plugin credentials: {e}"))?;
    fs::remove_dir_all(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
    Ok((path, actual))
}

fn deploy(source: &Path) -> Result<(String, PathBuf), String> {
    let source = source
        .canonicalize()
        .map_err(|e| format!("resolve source: {e}"))?;
    let manifest = checked_manifest(&source)?;
    let id = manifest.id.as_str();
    let name = safe_install_dir_name(id)?;
    let root = plugins_dir()?;
    fs::create_dir_all(&root).map_err(|e| format!("create plugin directory: {e}"))?;
    if !regular_directory(&root) {
        return Err("refusing a symlinked plugin directory".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let target = root.join(name);
    if root.starts_with(&source) || source.starts_with(&target) {
        return Err("plugin source and installation directory overlap".into());
    }

    // Discovery only scans one level. Neither the staged manifest nor the
    // rollback copy can appear as a second installed extension during reload.
    let staging =
        tempfile::tempdir_in(&root).map_err(|e| format!("create staging directory: {e}"))?;
    let next = staging.path().join("next");
    copy_dir_no_symlinks(&source, &next, 0, &mut 0)?;
    if checked_manifest(&next)? != manifest {
        return Err("plugin manifest changed during staging".into());
    }

    // Prevent another CLI install from treating an upgrade's rename gap as a
    // fresh install and clearing credentials.
    let _lock = lock_root(&root)?;
    match target.symlink_metadata() {
        Ok(_) => {
            require_owner(&target, id)?;
            let installed = target.canonicalize().map_err(|e| e.to_string())?;
            if source.starts_with(&installed) {
                return Err("plugin source is inside the installation".into());
            }
            upgrade(staging, &target, id)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Never expose a new package to grants or secrets from a prior
            // installation, even to a concurrent daemon reload.
            forget_plugin(id).map_err(|e| format!("clear previous credentials: {e}"))?;
            publish(&next, &target).map_err(|e| format!("publish new plugin: {e}"))?;
        }
        Err(e) => return Err(format!("inspect {}: {e}", target.display())),
    }
    Ok((manifest.id.0, target))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    match to.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(e) => Err(e),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

fn upgrade(staging: TempDir, target: &Path, id: &str) -> Result<(), String> {
    let previous = staging.path().join("previous");
    fs::rename(target, &previous).map_err(|e| format!("stage previous plugin: {e}"))?;
    // Check the actual directory moved, not just the path inspected earlier.
    let result = require_owner(&previous, id).and_then(|()| {
        publish(&staging.path().join("next"), target).map_err(|e| format!("publish upgrade: {e}"))
    });
    if let Err(error) = result {
        if let Err(rollback) = publish(&previous, target) {
            // Never let TempDir cleanup delete the user's only remaining copy.
            let _ = staging.keep();
            return Err(format!(
                "{error}; rollback failed: {rollback}; previous plugin retained at {}",
                previous.display()
            ));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_publish_restores_previous_directory() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("demo");
        fs::create_dir(&target).unwrap();
        let manifest = "id='ext.demo'\nname='Demo'\nversion='1.0.0'\nruntime='stdio'\n";
        fs::write(target.join("plugin.toml"), manifest).unwrap();
        fs::write(target.join("sentinel"), "original").unwrap();
        // Missing staged package forces the second rename to fail.
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let error = upgrade(staging, &target, "ext.demo").unwrap_err();
        assert!(error.contains("publish upgrade"), "{error}");
        assert_eq!(
            fs::read_to_string(target.join("sentinel")).unwrap(),
            "original"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
