use super::*;
use rustix::fs::{AtFlags, CWD, Mode, OFlags};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;

const MAX_CATALOG: usize = 512 * 1024;
const PREFIX: &str = "aerocast-store-";
const EXT_STAMP_FILE: &str = ".aerocast-store.json";
const MAX_EXT_STAMP_BYTES: usize = 64 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ExtensionStamp {
    id: String,
    version: u32,
    blake3: String,
    files: Vec<String>,
}

fn bounded(reader: impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(io::Error::other("Store file too large"));
    }
    Ok(bytes)
}

fn read_file(file: File, max: usize) -> io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    bounded(file, max)
}

fn read(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC).bits() as i32)
        .open(path)?;
    read_file(file, max)
}

fn read_at(dir: &File, name: &str, max: usize) -> io::Result<Vec<u8>> {
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    read_file(File::from(fd), max)
}

fn fetch(raw: &str, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
    if cancelled() {
        return Err("Cancelled".into());
    }
    let url = url::Url::parse(raw).map_err(|_| "Invalid HTTPS catalog URL")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || !url.has_host()
    {
        return Err("Use an HTTPS catalog URL without credentials, query or fragment".into());
    }
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--connect-timeout",
        "3",
        "--globoff",
        "--max-time",
        "5",
        "--max-filesize",
        &MAX_CATALOG.to_string(),
        "--",
        url.as_str(),
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .stdout(Stdio::piped())
    .process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|_| "Install curl to use HTTPS catalogs")?;
    let group = rustix::process::Pid::from_raw(child.id() as i32);
    // Also cap chunked responses on older curl versions.
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || bounded(stdout, MAX_CATALOG));
    let start = Instant::now();
    let failure = "HTTPS catalog download failed (5 s, 512 KiB max)";
    let wait_result = loop {
        if cancelled() {
            break Err("Cancelled".to_string());
        }
        if start.elapsed() > Duration::from_secs(5) {
            break Err(failure.to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => break Err(failure.to_string()),
        }
    };
    let status = match wait_result {
        Ok(status) => status,
        Err(error) => {
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(error);
        }
    };
    let read_result = reader.join().map_err(|_| failure.to_string())?;
    if !status.success() {
        return Err(failure.into());
    }
    read_result.map_err(|e| e.to_string())
}

fn verify_private_dir(dir: File) -> io::Result<File> {
    let stat = dir.metadata()?;
    if !stat.is_dir()
        || stat.uid() != rustix::process::getuid().as_raw()
        || stat.permissions().mode() & 0o022 != 0
    {
        return Err(io::Error::other(
            "Use a private, non-symlink store directory",
        ));
    }
    Ok(dir)
}

fn private_dir(path: &Path) -> io::Result<File> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let fd = rustix::fs::openat(
        CWD,
        path,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    verify_private_dir(File::from(fd))
}

fn private_subdir(parent: &File, name: &str) -> io::Result<File> {
    match rustix::fs::mkdirat(parent, name, Mode::RWXU) {
        Ok(()) => {}
        Err(e) if e == rustix::io::Errno::EXIST => {}
        Err(e) => return Err(io::Error::from(e)),
    }
    let fd = rustix::fs::openat(
        parent,
        name,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    verify_private_dir(File::from(fd))
}

fn random_name(prefix: &str) -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    let mut name = format!("{prefix}-");
    for b in bytes {
        let _ = write!(&mut name, "{b:02x}");
    }
    Ok(name)
}

fn create_staging_file(staging_dir: &File, id: &str) -> io::Result<(String, File)> {
    for _ in 0..8 {
        let name = random_name(id)?;
        match rustix::fs::openat(
            staging_dir,
            &name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(fd) => return Ok((name, File::from(fd))),
            Err(e) if e == rustix::io::Errno::EXIST => continue,
            Err(e) => return Err(io::Error::from(e)),
        }
    }
    Err(io::Error::other("Cannot allocate staging file"))
}

fn create_staging_subdir(staging_root: &File, id: &str) -> io::Result<(String, File)> {
    for _ in 0..8 {
        let name = random_name(id)?;
        match rustix::fs::mkdirat(staging_root, &name, Mode::RWXU) {
            Ok(()) => {
                let fd = rustix::fs::openat(
                    staging_root,
                    &name,
                    OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(io::Error::from)?;
                let dir = verify_private_dir(File::from(fd))?;
                dir.set_permissions(Permissions::from_mode(0o700))?;
                return Ok((name, dir));
            }
            Err(e) if e == rustix::io::Errno::EXIST => continue,
            Err(e) => return Err(io::Error::from(e)),
        }
    }
    Err(io::Error::other("Cannot allocate staging directory"))
}

fn same_dir_identity(dir_fd: &File, path: &Path) -> io::Result<()> {
    let fd_meta = dir_fd.metadata()?;
    let path_meta = fs::symlink_metadata(path)?;
    if path_meta.file_type().is_symlink()
        || !path_meta.is_dir()
        || fd_meta.dev() != path_meta.dev()
        || fd_meta.ino() != path_meta.ino()
    {
        return Err(io::Error::other("Directory identity mismatch"));
    }
    Ok(())
}

fn collect_extension_files(
    dir_fd: &File,
    dir_path: &Path,
    prefix: &str,
    depth: usize,
    out: &mut BTreeSet<String>,
) -> Result<(), String> {
    let conflict = "Modified or unmanaged extension";
    if depth > 8 || out.len() > MAX_EXT_FILES {
        return Err(conflict.into());
    }
    same_dir_identity(dir_fd, dir_path).map_err(|_| conflict.to_string())?;
    let entries = fs::read_dir(dir_path).map_err(|_| conflict.to_string())?;
    for entry in entries {
        let entry = entry.map_err(|_| conflict.to_string())?;
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            return Err(conflict.into());
        };
        if depth == 0 && name == EXT_STAMP_FILE {
            continue;
        }
        let child_path = dir_path.join(name);
        let meta = fs::symlink_metadata(&child_path).map_err(|_| conflict.to_string())?;
        if meta.file_type().is_symlink() {
            return Err(conflict.into());
        }
        let rel = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        if meta.is_dir() {
            let sub_fd = rustix::fs::openat(
                dir_fd,
                name,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| conflict.to_string())?;
            let sub_dir = verify_private_dir(File::from(sub_fd)).map_err(|_| conflict.to_string())?;
            collect_extension_files(&sub_dir, &child_path, &rel, depth + 1, out)?;
        } else if meta.is_file() {
            if out.len() >= MAX_EXT_FILES {
                return Err(conflict.into());
            }
            out.insert(rel);
        } else {
            return Err(conflict.into());
        }
    }
    Ok(())
}

fn read_relative_in_dir(root_dir: &File, rel: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (dirs, file_name) = parts.split_at(parts.len() - 1);
    let mut current: Option<File> = None;
    for seg in dirs {
        let parent = current.as_ref().unwrap_or(root_dir);
        let fd = rustix::fs::openat(
            parent,
            *seg,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?;
        current = Some(verify_private_dir(File::from(fd))?);
    }
    let parent = current.as_ref().unwrap_or(root_dir);
    read_at(parent, file_name[0], max_bytes)
}

// Keep the selection order in sync with DiscoveredExtension::resolve_command_entrypoint.
fn stdio_files(package: &Package, manifest: &PluginManifest) -> Result<BTreeSet<String>, String> {
    let mut executable = BTreeSet::new();
    if manifest.runtime != PluginRuntimeKind::Stdio {
        return Ok(executable);
    }
    let toml: toml::Value =
        toml::from_str(&package.files["plugin.toml"]).map_err(|e| e.to_string())?;
    for command in &manifest.commands {
        let id = &command.id;
        let explicit = toml
            .get("entrypoints")
            .and_then(|entries| entries.get(id))
            .and_then(toml::Value::as_str)
            .or_else(|| toml.get("entrypoint").and_then(toml::Value::as_str));
        let path = match explicit {
            Some(path) => path.to_owned(),
            None => [
                format!("src/{id}.tsx"),
                format!("src/{id}.ts"),
                format!("src/{id}.jsx"),
                format!("src/{id}.js"),
                format!("dist/{id}.js"),
                format!("dist/{id}.mjs"),
                format!("bin/{id}"),
                id.clone(),
            ]
            .into_iter()
            .find(|p| package.files.contains_key(p))
            .ok_or_else(|| format!("Missing stdio entrypoint for {id}"))?,
        };
        if !package.files.contains_key(&path) {
            return Err(format!("Missing stdio entrypoint for {id}"));
        }
        executable.insert(path);
    }
    Ok(executable)
}

fn write_relative_in_dir(
    root_dir: &File,
    rel: &str,
    bytes: &[u8],
    executable: bool,
) -> io::Result<()> {
    let parts: Vec<&str> = rel.split('/').collect();
    let (dirs, file_name) = parts.split_at(parts.len() - 1);
    let mut current: Option<File> = None;
    for seg in dirs {
        let parent = current.as_ref().unwrap_or(root_dir);
        current = Some(private_subdir(parent, seg)?);
    }
    let parent = current.as_ref().unwrap_or(root_dir);
    let fd = rustix::fs::openat(
        parent,
        file_name[0],
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )
    .map_err(io::Error::from)?;
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    file.set_permissions(Permissions::from_mode(if executable {
        0o700
    } else {
        0o600
    }))?;
    file.sync_all()?;
    Ok(())
}

fn remove_tree_at(
    parent_fd: &File,
    parent_path: &Path,
    name: &str,
    depth: usize,
) -> io::Result<()> {
    if depth > 16 {
        return Err(io::Error::other("Extension directory nested too deeply"));
    }
    let target_path = parent_path.join(name);
    let fd = rustix::fs::openat(
        parent_fd,
        name,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let dir_fd = verify_private_dir(File::from(fd))?;
    same_dir_identity(&dir_fd, &target_path)?;

    for entry in fs::read_dir(&target_path)? {
        let entry = entry?;
        let os_name = entry.file_name();
        let Some(child_name) = os_name.to_str() else {
            return Err(io::Error::other("Invalid filename in extension directory"));
        };
        let child_path = target_path.join(child_name);
        let meta = fs::symlink_metadata(&child_path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other("Refusing to traverse symlink during removal"));
        }
        if meta.is_dir() {
            remove_tree_at(&dir_fd, &target_path, child_name, depth + 1)?;
        } else {
            rustix::fs::unlinkat(&dir_fd, child_name, AtFlags::empty()).map_err(io::Error::from)?;
        }
    }
    drop(dir_fd);
    rustix::fs::unlinkat(parent_fd, name, AtFlags::REMOVEDIR).map_err(io::Error::from)?;
    Ok(())
}

fn parse_installed(id: &str, bytes: Vec<u8>) -> Result<Package, String> {
    let conflict = "Modified or unmanaged script";
    let text = String::from_utf8(bytes).map_err(|_| conflict)?;
    let (source, stamp) = text.rsplit_once("\n# AeroCast Store ").ok_or(conflict)?;
    let mut fields = stamp.split_whitespace();
    if fields.next() != Some(id) {
        return Err(conflict.into());
    }
    let package = Package {
        id: id.into(),
        version: fields.next().and_then(|s| s.parse().ok()).ok_or(conflict)?,
        blake3: fields.next().ok_or(conflict)?.into(),
        kind: PackageKind::Script,
        source: format!("{source}\n"),
        files: BTreeMap::new(),
    };
    package.title()?;
    if package.stamped() != text {
        return Err(conflict.into());
    }
    Ok(package)
}

impl Store {
    pub(super) fn load(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
        if cancelled() {
            return Err("Cancelled".into());
        }
        let Some(location) = &self.catalog else {
            return Ok(EXAMPLES.to_vec());
        };
        let path = expand_tilde(location);
        let remote = !path.is_absolute();
        let pin = self.pin.as_deref().map(blake3::Hash::from_hex);
        let bytes = if remote {
            if !matches!(pin, Some(Ok(_))) {
                return Err("Set the HTTPS catalog blake3 preference".into());
            }
            if let Some(bytes) = self.remote.get() {
                return Ok(bytes.clone());
            }
            fetch(location, cancelled)?
        } else {
            read(&path, MAX_CATALOG).map_err(|e| format!("Cannot read catalog: {e}"))?
        };
        if let Some(expected) = pin {
            let expected = expected.map_err(|_| "Catalog BLAKE3 mismatch")?;
            if blake3::hash(&bytes) != expected {
                return Err("Catalog BLAKE3 mismatch".into());
            }
        }
        if remote {
            let _ = self.remote.set(bytes.clone());
        }
        Ok(bytes)
    }

    pub(super) fn directory(&self) -> Result<&Path, String> {
        self.root
            .as_deref()
            .filter(|p| p.is_absolute() && p.parent().is_some())
            .ok_or_else(|| "Configure an absolute first scripts.directories path".into())
    }

    pub(super) fn extensions_directory(&self) -> Result<&Path, String> {
        self.extensions_root
            .as_deref()
            .filter(|p| p.is_absolute() && p.parent().is_some())
            .ok_or_else(|| "Configure an absolute first extensions.directories path".into())
    }

    pub(super) fn installed_ids(&self) -> Result<Vec<(String, PackageKind)>, String> {
        let mut ids = Vec::new();
        if let Ok(scripts_dir) = self.directory() {
            match scripts_dir.read_dir() {
                Ok(dir) => {
                    for entry in dir.flatten() {
                        let name = entry.file_name();
                        if let Some(id) = name.to_str().and_then(|s| s.strip_prefix(PREFIX))
                            && valid_id(id)
                        {
                            ids.push((id.to_owned(), PackageKind::Script));
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        if let Ok(ext_dir) = self.extensions_directory() {
            match ext_dir.read_dir() {
                Ok(dir) => {
                    for entry in dir.flatten() {
                        let name = entry.file_name();
                        let Some(id) = name.to_str() else { continue };
                        if !valid_id(id) {
                            continue;
                        }
                        let path = entry.path();
                        if path.join(EXT_STAMP_FILE).symlink_metadata().is_ok() {
                            ids.push((id.to_owned(), PackageKind::Extension));
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        ids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.as_str().cmp(b.1.as_str())));
        Ok(ids)
    }

    pub(super) fn installed_for_kind(
        &self,
        id: &str,
        kind: PackageKind,
    ) -> Result<Option<Package>, String> {
        match kind {
            PackageKind::Script => self.installed_script(id),
            PackageKind::Extension => self.installed_extension(id),
        }
    }

    fn installed_script(&self, id: &str) -> Result<Option<Package>, String> {
        let path = self.directory()?.join(format!("{PREFIX}{id}"));
        let bytes = match read(&path, MAX_SCRIPT + 160) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        parse_installed(id, bytes).map(Some)
    }

    fn installed_script_in(&self, root_dir: &File, id: &str) -> Result<Option<Package>, String> {
        let name = format!("{PREFIX}{id}");
        let bytes = match read_at(root_dir, &name, MAX_SCRIPT + 160) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        parse_installed(id, bytes).map(Some)
    }

    fn installed_extension(&self, id: &str) -> Result<Option<Package>, String> {
        let root_path = self.extensions_directory()?;
        let root_fd = match rustix::fs::openat(
            CWD,
            root_path,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => verify_private_dir(File::from(fd)).map_err(|e| e.to_string())?,
            Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
            Err(e) => return Err(io::Error::from(e).to_string()),
        };
        self.installed_extension_in(&root_fd, root_path, id)
    }

    fn installed_extension_in(
        &self,
        ext_root: &File,
        ext_root_path: &Path,
        id: &str,
    ) -> Result<Option<Package>, String> {
        let conflict = "Modified or unmanaged extension";
        if !valid_id(id) {
            return Err(conflict.into());
        }
        let ext_fd = match rustix::fs::openat(
            ext_root,
            id,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => verify_private_dir(File::from(fd)).map_err(|_| conflict.to_string())?,
            Err(e) if e == rustix::io::Errno::NOENT => return Ok(None),
            Err(_) => return Err(conflict.into()),
        };
        let ext_path = ext_root_path.join(id);
        same_dir_identity(&ext_fd, &ext_path).map_err(|_| conflict.to_string())?;

        let stamp_bytes = read_at(&ext_fd, EXT_STAMP_FILE, MAX_EXT_STAMP_BYTES)
            .map_err(|_| conflict.to_string())?;
        let stamp: ExtensionStamp =
            serde_json::from_slice(&stamp_bytes).map_err(|_| conflict.to_string())?;
        if stamp.id != id || stamp.version == 0 || stamp.files.len() > MAX_EXT_FILES {
            return Err(conflict.into());
        }

        let mut actual_files = BTreeSet::new();
        collect_extension_files(&ext_fd, &ext_path, "", 0, &mut actual_files)?;
        let expected_files: BTreeSet<String> = stamp.files.iter().cloned().collect();
        if actual_files != expected_files {
            return Err(conflict.into());
        }

        let mut files = BTreeMap::new();
        let mut total = 0usize;
        for rel in &expected_files {
            valid_relative_file_path(rel).map_err(|_| conflict.to_string())?;
            let bytes = read_relative_in_dir(&ext_fd, rel, MAX_EXT_BYTES)
                .map_err(|_| conflict.to_string())?;
            total = total.saturating_add(bytes.len());
            if total > MAX_EXT_BYTES {
                return Err(conflict.into());
            }
            let text = String::from_utf8(bytes).map_err(|_| conflict.to_string())?;
            files.insert(rel.clone(), text);
        }

        let package = Package {
            id: id.into(),
            version: stamp.version,
            blake3: stamp.blake3,
            kind: PackageKind::Extension,
            source: String::new(),
            files,
        };
        package.validate_extension().map_err(|_| conflict.to_string())?;
        Ok(Some(package))
    }

    pub(super) fn commit(
        &self,
        id: &str,
        kind: PackageKind,
        old: Option<&Package>,
        new: Option<&Package>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        match kind {
            PackageKind::Script => self.commit_script(id, old, new, cancelled),
            PackageKind::Extension => self.commit_extension(id, old, new, cancelled),
        }
    }

    fn commit_script(
        &self,
        id: &str,
        old: Option<&Package>,
        new: Option<&Package>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        let root = self.directory()?;
        let root_dir = private_dir(root).map_err(|e| e.to_string())?;
        let dest_name = format!("{PREFIX}{id}");
        let check = || -> Result<(), String> {
            if self
                .installed_script_in(&root_dir, id)?
                .as_ref()
                .map(Package::stamped)
                != old.map(Package::stamped)
                || cancelled()
            {
                return Err("Script changed or action cancelled".into());
            }
            Ok(())
        };
        let Some(package) = new else {
            check()?;
            return rustix::fs::unlinkat(&root_dir, &dest_name, AtFlags::empty())
                .map_err(|e| io::Error::from(e).to_string());
        };
        // Stage outside the nonrecursive script index, on the destination filesystem.
        let staging_dir =
            private_subdir(&root_dir, ".aerocast-staging").map_err(|e| e.to_string())?;
        let (tmp_name, mut file) =
            create_staging_file(&staging_dir, id).map_err(|e| e.to_string())?;
        let publish = || -> Result<(), String> {
            file.write_all(package.stamped().as_bytes())
                .map_err(|e| e.to_string())?;
            file.set_permissions(Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            check()?;
            if old.is_some() {
                rustix::fs::renameat(&staging_dir, &tmp_name, &root_dir, &dest_name)
            } else {
                rustix::fs::linkat(
                    &staging_dir,
                    &tmp_name,
                    &root_dir,
                    &dest_name,
                    AtFlags::empty(),
                )
            }
            .map_err(|e| io::Error::from(e).to_string())
        };
        let result = publish();
        let _ = rustix::fs::unlinkat(&staging_dir, &tmp_name, AtFlags::empty());
        result
    }

    // A fresh installation must not inherit another installation's grant or secrets.
    // Fail closed before changing the published tree, even if the database is busy.
    fn forget_extension(&self, id: &str) -> Result<(), String> {
        match self.database.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("Cannot inspect extension database: {e}")),
            Ok(_) => {}
        }
        cast_storage::Store::open(&self.database)
            .and_then(|db| db.forget_extension(&format!("ext.{id}")))
            .map_err(|e| format!("Cannot clear extension permissions and data: {e}"))
    }

    fn commit_extension(
        &self,
        id: &str,
        old: Option<&Package>,
        new: Option<&Package>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        if !valid_id(id) {
            return Err("Invalid extension ID".into());
        }
        let ext_root_path = self.extensions_directory()?;
        let ext_root = private_dir(ext_root_path).map_err(|e| e.to_string())?;
        same_dir_identity(&ext_root, ext_root_path).map_err(|e| e.to_string())?;

        let check = || -> Result<(), String> {
            if self
                .installed_extension_in(&ext_root, ext_root_path, id)?
                .as_ref()
                .map(Package::selection_digest)
                != old.map(Package::selection_digest)
                || cancelled()
            {
                return Err("Extension changed or action cancelled".into());
            }
            Ok(())
        };

        let Some(package) = new else {
            check()?;
            self.forget_extension(id)?;
            check()?;
            return remove_tree_at(&ext_root, ext_root_path, id, 0)
                .map_err(|e| format!("Failed to remove extension: {e}"));
        };

        let manifest = package.validate_extension()?;
        let executable = stdio_files(package, &manifest)?;

        let staging_root =
            private_subdir(&ext_root, ".aerocast-staging").map_err(|e| e.to_string())?;
        let staging_root_path = ext_root_path.join(".aerocast-staging");
        let (stage_name, stage_dir) =
            create_staging_subdir(&staging_root, id).map_err(|e| e.to_string())?;

        let publish = || -> Result<(), String> {
            for (rel, content) in &package.files {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                write_relative_in_dir(
                    &stage_dir,
                    rel,
                    content.as_bytes(),
                    executable.contains(rel),
                )
                .map_err(|e| format!("Failed to stage {rel}: {e}"))?;
            }
            let stamp = ExtensionStamp {
                id: package.id.clone(),
                version: package.version,
                blake3: package.blake3.clone(),
                files: package.files.keys().cloned().collect(),
            };
            let stamp_json = serde_json::to_vec_pretty(&stamp)
                .map_err(|e| format!("Failed to encode stamp: {e}"))?;
            write_relative_in_dir(&stage_dir, EXT_STAMP_FILE, &stamp_json, false)
                .map_err(|e| format!("Failed to write store stamp: {e}"))?;
            drop(stage_dir);

            check()?;

            if old.is_none() {
                // Refuse overwriting any existing file, symlink, or directory at target.
                let dest_path = ext_root_path.join(id);
                if dest_path.symlink_metadata().is_ok() {
                    return Err("Extension destination already exists".into());
                }
                match rustix::fs::openat(
                    &ext_root,
                    id,
                    OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                    Mode::empty(),
                ) {
                    Err(e) if e == rustix::io::Errno::NOENT => {}
                    _ => return Err("Extension destination already exists".into()),
                }
                self.forget_extension(id)?;
                check()?;
                rustix::fs::renameat(&staging_root, &stage_name, &ext_root, id)
                    .map_err(|e| io::Error::from(e).to_string())?;
            } else {
                let backup_name = random_name(&format!("{id}-old")).map_err(|e| e.to_string())?;
                rustix::fs::renameat(&ext_root, id, &staging_root, &backup_name)
                    .map_err(|e| io::Error::from(e).to_string())?;
                if let Err(err) = rustix::fs::renameat(&staging_root, &stage_name, &ext_root, id) {
                    let _ = rustix::fs::renameat(&staging_root, &backup_name, &ext_root, id);
                    return Err(io::Error::from(err).to_string());
                }
                let _ = remove_tree_at(&staging_root, &staging_root_path, &backup_name, 0);
            }
            Ok(())
        };

        let result = publish();
        if result.is_err() {
            let _ = remove_tree_at(&staging_root, &staging_root_path, &stage_name, 0);
        }
        result
    }
}
