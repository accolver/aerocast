//! Execution approval is separate from the daemon's capability grants. Never
//! consume a package-supplied digest, stamp, policy or path as authorization.

use crate::{DiscoveredExtension, ExtensionFormat};
use cast_plugin_api::{PluginManifest, PluginRuntimeKind};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::{NamedTempFile, TempDir};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 8192;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionMode {
    Isolated,
    Unsandboxed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    id: String,
    digest: String,
    pub mode: ExecutionMode,
}

#[derive(Debug, Clone)]
pub struct ApprovalStore(PathBuf);

impl ApprovalStore {
    /// The caller supplies the user's local data directory, never a package root.
    pub fn in_data_dir(data: PathBuf) -> Self {
        Self(data.join("aerocast/extension-approvals-v1"))
    }

    fn path(&self, id: &str) -> io::Result<PathBuf> {
        if !self.0.is_absolute() {
            return Err(invalid("unsafe extension approval directory"));
        }
        match check_private_dir(&self.0) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            other => other?,
        }
        // Plugin IDs must never become file names or collide on case-folding filesystems.
        Ok(self.0.join(blake3::hash(id.as_bytes()).to_hex().as_str()))
    }

    fn load(&self, id: &str) -> io::Result<Option<Approval>> {
        let path = self.path(id)?;
        let bytes = match read_file(&path, 4096) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let record: Approval = serde_json::from_slice(&bytes)?;
        if record.id != id || record.digest.len() != 64 {
            return Err(invalid("invalid extension approval"));
        }
        Ok(Some(record))
    }

    pub fn approved_mode(&self, review: &PackageReview) -> io::Result<Option<ExecutionMode>> {
        Ok(self
            .load(review.id())?
            .filter(|a| a.digest == review.digest)
            .map(|a| a.mode))
    }

    pub fn approve(
        &self,
        review: &PackageReview,
        digest: &str,
        mode: ExecutionMode,
    ) -> io::Result<()> {
        if digest != review.digest {
            return Err(invalid(
                "digest mismatch; review the installed package again",
            ));
        }
        if mode == ExecutionMode::Isolated {
            // A failed request to tighten policy must not leave the same
            // package running with full user privileges.
            if self.approved_mode(review)? == Some(ExecutionMode::Unsandboxed) {
                self.revoke(review.id())?;
            }
            crate::isolation::check(review.extension.manifest.runtime)?;
        }
        let path = self.path(review.id())?;
        let record = Approval {
            id: review.id().to_owned(),
            digest: review.digest.clone(),
            mode,
        };
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&self.0)?;
        check_private_dir(&self.0)?;
        let mut file = NamedTempFile::new_in(&self.0)?;
        file.write_all(&serde_json::to_vec(&record)?)?;
        file.as_file().sync_all()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn revoke(&self, id: &str) -> io::Result<()> {
        match fs::remove_file(self.path(id)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// Preflight for the daemon before it prompts for secrets. The supervisor
    /// always authorizes again with the bytes it actually launches.
    pub fn verify_execution(&self, ext: &DiscoveredExtension) -> io::Result<()> {
        self.authorize(ext).map(|_| ())
    }

    pub(crate) fn authorize(
        &self,
        ext: &DiscoveredExtension,
    ) -> io::Result<(Approval, PackageReview)> {
        let id = ext.manifest.id.as_str();
        let approval = self
            .load(id)?
            .ok_or_else(|| invalid("execution not approved"))?;
        let review = PackageReview::read(&ext.root_dir, id)?;
        if review.extension != *ext || approval.digest != review.digest {
            return Err(invalid(
                "extension changed; reload and review the installed package again",
            ));
        }
        if approval.mode == ExecutionMode::Isolated {
            crate::isolation::check(ext.manifest.runtime)?;
        }
        Ok((approval, review))
    }

    pub(crate) fn current(&self, approval: &Approval) -> bool {
        self.load(&approval.id)
            .is_ok_and(|record| record.as_ref() == Some(approval))
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn check_private_dir(path: &Path) -> io::Result<()> {
    let meta = path.symlink_metadata()?;
    check_metadata(&meta)?;
    if !meta.is_dir() {
        return Err(invalid("not an extension approval directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err(invalid(
                "extension approvals require a user-owned directory with mode 0700",
            ));
        }
    }
    Ok(())
}

fn check_metadata(meta: &fs::Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(invalid("reparse points are not allowed"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.is_file() && meta.nlink() != 1 {
            return Err(invalid("hard-linked files are not allowed"));
        }
    }
    if !meta.is_file() && !meta.is_dir() {
        return Err(invalid("symbolic links and special files are not allowed"));
    }
    Ok(())
}

fn read_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    check_metadata(&meta)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(invalid("invalid or oversized extension file"));
    }
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    check_metadata(&opened)?;
    if !opened.is_file() {
        return Err(invalid("not a regular extension file"));
    }
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 != meta.len() {
        return Err(invalid("extension changed while reading"));
    }
    Ok(data)
}

struct Entry {
    name: String,
    executable: u8,
    data: Option<Vec<u8>>,
}

/// The reviewed bytes are the bytes staged for execution. Never re-open the
/// original package to resolve or import code after checking its digest.
pub struct PackageReview {
    extension: DiscoveredExtension,
    digest: String,
    entries: Vec<Entry>,
}

impl PackageReview {
    pub fn read(root: &Path, id: &str) -> io::Result<Self> {
        check_metadata(&root.symlink_metadata()?)?;
        let root = root.canonicalize()?;
        let mut entries = Vec::new();
        let mut remaining = MAX_BYTES;
        collect(&root, &root, 0, &mut entries, &mut remaining)?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let manifest_text = |name: &str| -> io::Result<Option<&str>> {
            let Some(entry) = entries.iter().find(|entry| entry.name == name) else {
                return Ok(None);
            };
            entry
                .data
                .as_deref()
                .filter(|b| b.len() <= 512 * 1024)
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(Some)
                .ok_or_else(|| invalid("invalid or oversized extension manifest"))
        };
        let (manifest, entry_format) = if let Some(text) = manifest_text("plugin.toml")? {
            (
                PluginManifest::from_toml_str(text),
                ExtensionFormat::AeroCastToml,
            )
        } else {
            let text = manifest_text("package.json")?
                .ok_or_else(|| invalid("missing extension manifest"))?;
            (
                PluginManifest::from_raycast_package_json(text),
                ExtensionFormat::RaycastPackage,
            )
        };
        let manifest = manifest.map_err(io::Error::other)?;
        manifest.validate_external().map_err(io::Error::other)?;
        if manifest.id.as_str() != id {
            return Err(invalid("plugin ID mismatch"));
        }
        if !matches!(
            manifest.runtime,
            PluginRuntimeKind::NodeCompat | PluginRuntimeKind::Stdio
        ) {
            return Err(invalid("unsupported extension runtime"));
        }
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"aerocast-execution-v1\0");
        for part in [
            id,
            root.to_str()
                .ok_or_else(|| invalid("non-UTF-8 package root"))?,
        ] {
            hash_field(&mut hasher, part.as_bytes());
        }
        for entry in &entries {
            hash_field(&mut hasher, entry.name.as_bytes());
            hasher.update(&[u8::from(entry.data.is_some()), entry.executable]);
            if let Some(bytes) = &entry.data {
                hash_field(&mut hasher, bytes);
            }
        }
        Ok(Self {
            extension: DiscoveredExtension {
                manifest,
                root_dir: root,
                entry_format,
            },
            digest: hasher.finalize().to_hex().to_string(),
            entries,
        })
    }

    pub fn extension(&self) -> &DiscoveredExtension {
        &self.extension
    }

    fn id(&self) -> &str {
        self.extension.manifest.id.as_str()
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn files(&self) -> impl Iterator<Item = (&str, usize, bool)> {
        self.entries.iter().filter_map(|entry| {
            Some((
                entry.name.as_str(),
                entry.data.as_ref()?.len(),
                entry.executable != 0,
            ))
        })
    }

    pub(crate) fn stage(mut self, cache: &Path) -> io::Result<(TempDir, DiscoveredExtension)> {
        fs::create_dir_all(cache)?;
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let workspace = builder.prefix("worker-").tempdir_in(cache)?;
        let root = workspace.path().canonicalize()?.join("package");
        fs::create_dir(&root)?;
        for entry in self.entries {
            let path = root.join(entry.name);
            if let Some(data) = entry.data {
                let mut file = fs::File::create_new(path)?;
                file.write_all(&data)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(fs::Permissions::from_mode(
                        0o600 | u32::from(entry.executable),
                    ))?;
                }
            } else {
                fs::create_dir(path)?;
            }
        }
        self.extension.root_dir = root;
        Ok((workspace, self.extension))
    }
}

fn hash_field(hasher: &mut blake3::Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn collect(
    root: &Path,
    dir: &Path,
    depth: usize,
    entries: &mut Vec<Entry>,
    remaining: &mut u64,
) -> io::Result<()> {
    if depth > MAX_DEPTH {
        return Err(invalid("extension exceeds maximum nesting depth"));
    }
    for item in fs::read_dir(dir)? {
        if entries.len() >= MAX_ENTRIES {
            return Err(invalid("too many extension files"));
        }
        let path = item?.path();
        let meta = path.symlink_metadata()?;
        check_metadata(&meta)?;
        if path.canonicalize()? != path {
            return Err(invalid("unsafe extension path"));
        }
        let name = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .filter(|name| name.len() <= 4096)
            .ok_or_else(|| invalid("invalid extension path"))?
            .to_owned();
        let data = if meta.is_file() {
            let bytes = read_file(&path, *remaining)?;
            *remaining -= bytes.len() as u64;
            Some(bytes)
        } else {
            None
        };
        #[cfg(unix)]
        let executable = {
            use std::os::unix::fs::PermissionsExt;
            (meta.permissions().mode() & 0o111) as u8
        };
        #[cfg(not(unix))]
        let executable = 0;
        entries.push(Entry {
            name,
            executable,
            data,
        });
        if meta.is_dir() {
            collect(root, &path, depth + 1, entries, remaining)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(path: &Path) -> PackageReview {
        fs::create_dir_all(path.join("src")).unwrap();
        fs::write(path.join("plugin.toml"), "id='ext.demo'\nname='Demo'\nversion='1.0.0'\nruntime='node-compat'\n[[commands]]\nid='main'\ntitle='Main'\nmode='view'\n").unwrap();
        fs::write(path.join("src/main.js"), "reviewed").unwrap();
        PackageReview::read(path, "ext.demo").unwrap()
    }

    #[test]
    fn execution_approval_pins_location_manifest_hidden_files_and_staged_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("one");
        let package = fixture(&root);
        let store = ApprovalStore::in_data_dir(tmp.path().into());
        assert!(
            store
                .approve(&package, "wrong", ExecutionMode::Unsandboxed)
                .is_err()
        );
        assert!(store.load("ext.demo").unwrap().is_none());
        store
            .approve(&package, package.digest(), ExecutionMode::Unsandboxed)
            .unwrap();
        assert_eq!(
            store
                .approved_mode(&fixture(&tmp.path().join("two")))
                .unwrap(),
            None
        );
        let ext = package.extension();
        let (approval, snapshot) = store.authorize(ext).unwrap();
        let mut stale = ext.clone();
        stale.manifest.name = "stale".into();
        assert!(store.authorize(&stale).is_err());
        fs::write(root.join(".hidden"), "").unwrap();
        assert!(store.authorize(ext).is_err());
        fs::remove_file(root.join(".hidden")).unwrap();
        fs::write(root.join("src/main.js"), "modified").unwrap();
        assert!(store.authorize(ext).is_err());
        let (_dir, staged) = snapshot.stage(&tmp.path().join("cache")).unwrap();
        assert_eq!(
            fs::read_to_string(staged.resolve_command_entrypoint("main").unwrap()).unwrap(),
            "reviewed"
        );
        store.revoke("ext.demo").unwrap();
        assert!(!store.current(&approval));
        fs::write(store.path("ext.demo").unwrap(), "{}").unwrap();
        assert!(store.authorize(ext).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn execution_approval_rejects_links_and_pins_executable_bits() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let package = fixture(tmp.path());
        let file = tmp.path().join("src/main.js");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert_ne!(
            PackageReview::read(tmp.path(), "ext.demo")
                .unwrap()
                .digest(),
            package.digest()
        );
        let link = tmp.path().join("linked");
        symlink(&file, &link).unwrap();
        assert!(PackageReview::read(tmp.path(), "ext.demo").is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(file, link).unwrap();
        assert!(PackageReview::read(tmp.path(), "ext.demo").is_err());
    }

    #[test]
    fn execution_approval_never_downgrades_unsupported_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("native");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("plugin.toml"),
            "id='ext.native'\nname='Native'\nversion='1.0.0'\nruntime='stdio'\n",
        )
        .unwrap();
        let package = PackageReview::read(&root, "ext.native").unwrap();
        let store = ApprovalStore::in_data_dir(tmp.path().into());
        store
            .approve(&package, package.digest(), ExecutionMode::Unsandboxed)
            .unwrap();
        assert!(
            store
                .approve(&package, package.digest(), ExecutionMode::Isolated)
                .is_err()
        );
        assert!(store.load("ext.native").unwrap().is_none());
    }
}
