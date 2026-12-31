//! Store-only file operations. Keep directory handles pinned against rename,
//! and never reopen a staging name to publish it or delete by path.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;
use windows::core::PCWSTR;

mod security;

const MAX_BYTES: u64 = 32 * 1024 + 160;
const PREFIX: &str = "aerocast-store-";

fn denied(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

fn context(operation: &str, path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{operation} {}: {error}", path.display()),
    )
}

fn filename(id: &str) -> io::Result<String> {
    if !(1..=40).contains(&id.len())
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(denied("Invalid managed script ID"));
    }
    Ok(format!("{PREFIX}{id}.py"))
}

fn pin(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(denied(
            "Expected a directory without a junction or reparse point",
        ));
    }
    Ok(file)
}

fn check_file(file: &File) -> io::Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file owns this live handle; info is a writable output buffer.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY.0 | FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(denied(
            "Expected a regular file without hard links or reparse points",
        ));
    }
    // Stamps cover only the default data stream. Replacing/removing a file
    // with a user-added stream would destroy bytes we never reviewed.
    let mut streams = [0u64; 16];
    // SAFETY: aligned storage is large enough for one FILE_STREAM_INFO plus
    // the unnamed stream's full name. Any larger result is rejected.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileStreamInfo,
            streams.as_mut_ptr().cast(),
            size_of_val(&streams) as u32,
        )
        .map_err(|e| io::Error::other(format!("Cannot inspect NTFS data streams: {e}")))?;
        let info = &*streams.as_ptr().cast::<FILE_STREAM_INFO>();
        let name = streams
            .as_ptr()
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_STREAM_INFO, StreamName));
        if info.NextEntryOffset != 0
            || info.StreamNameLength != 14
            || !std::slice::from_raw_parts(name.cast::<u16>(), 7)
                .iter()
                .copied()
                .eq("::$DATA".encode_utf16())
        {
            return Err(denied("Expected only the unnamed NTFS data stream"));
        }
    }
    security::private(file, false)
}

fn valid_component(name: &str) -> bool {
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name
        .chars()
        .any(|c| c.is_control() || ":\\/*?\"<>|".contains(c))
        && !name.ends_with([' ', '.'])
        && !matches!(
            device.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            device
                .strip_prefix(prefix)
                .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        })
}

/// A fixed, local, user-owned root. All write operations are limited to a
/// generated script basename and non-indexable staging names inside it.
pub struct Directory {
    root: PathBuf,
    _parents: Vec<File>,
}

impl Directory {
    pub fn open(profile: &Path, root: &Path, create: bool) -> io::Result<Option<Self>> {
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(denied("Use a local drive path for the scripts directory"));
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir)
            || !profile.is_absolute() || profile.parent().is_none()
            || !root.starts_with(profile) || root == profile
            || !root.to_str().is_some_and(cast_platform::valid_file_search_path)
            || !parts.clone().all(|part| matches!(part, Component::Normal(s) if s.to_str().is_some_and(valid_component)))
        {
            return Err(denied("Use a local scripts directory below your Windows profile"));
        }
        let mut current = PathBuf::from(prefix.as_os_str());
        current.push(r"\");
        let drive: Vec<_> = current.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: drive is a NUL-terminated drive root, not a UNC/device path.
        if unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) } != 3 {
            // DRIVE_FIXED
            return Err(denied("The scripts directory requires a fixed local drive"));
        }
        let mut parents = Vec::new();
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(denied("Invalid script directory path component"));
            };
            current.push(name);
            let under_profile = current.starts_with(profile) && current != profile;
            let dir = match pin(&current) {
                Err(e) if under_profile && e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Ok(None);
                    }
                    // Create exactly one component below an already checked parent.
                    if current == root {
                        security::create_dir(&current)
                    } else {
                        std::fs::create_dir(&current)
                    }
                    .map_err(|e| context("Cannot create directory", &current, e))?;
                    pin(&current).map_err(|e| context("Cannot reopen directory", &current, e))?
                }
                result => result.map_err(|e| context("Cannot open directory", &current, e))?,
            };
            if current == profile {
                let mut fs = [0u16; 32];
                // SAFETY: dir remains open, and the binding passes the size of fs.
                unsafe {
                    GetVolumeInformationByHandleW(
                        HANDLE(dir.as_raw_handle()),
                        None,
                        None,
                        None,
                        None,
                        Some(&mut fs),
                    )
                }?;
                if !fs.starts_with(&[78, 84, 70, 83, 0]) {
                    // NTFS
                    return Err(denied("The scripts directory must be on NTFS"));
                }
            }
            if current == profile || under_profile {
                security::private(&dir, current != root)
                    .map_err(|e| context("Unsafe directory", &current, e))?;
            }
            parents.push(dir);
        }
        if current != root {
            return Err(denied("Scripts directory path mismatch"));
        }
        Ok(Some(Self {
            root: current,
            _parents: parents,
        }))
    }

    pub fn ids(&self) -> io::Result<Vec<String>> {
        let mut ids = Vec::new();
        for entry in self.root.read_dir()? {
            let name = entry?.file_name();
            if let Some(id) = name
                .to_str()
                .and_then(|s| s.strip_prefix(PREFIX))
                .and_then(|s| s.strip_suffix(".py"))
                && filename(id).is_ok()
            {
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        Ok(ids)
    }

    fn existing(&self, id: &str, modify: bool) -> io::Result<Option<(File, Vec<u8>)>> {
        let path = self.root.join(filename(id)?);
        let result = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ.0 | if modify { DELETE.0 } else { 0 })
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path);
        let file = match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other.map_err(|e| context("Cannot open script", &path, e))?,
        };
        check_file(&file).map_err(|e| context("Unsafe script", &path, e))?;
        let mut bytes = Vec::new();
        (&file).take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(denied("Managed script exceeds the size limit"));
        }
        Ok(Some((file, bytes)))
    }

    pub fn read(&self, id: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.existing(id, false)?.map(|(_, bytes)| bytes))
    }

    /// Compare the exact reviewed bytes while holding the old file open
    /// without write/delete sharing. No name is ever overwritten.
    pub fn commit(
        &self,
        id: &str,
        before: Option<&[u8]>,
        after: Option<&[u8]>,
        nonce: u128,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let dest = self.root.join(filename(id)?);
        let old = self.existing(id, true)?;
        if old.as_ref().map(|(_, bytes)| bytes.as_slice()) != before || cancelled() {
            return Err(io::Error::other("Script changed or action cancelled"));
        }
        let Some(bytes) = after else {
            let (file, _) = old.ok_or_else(|| denied("Missing script to remove"))?;
            return delete(&file).map_err(|e| context("Cannot remove script", &dest, e));
        };
        if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
            return Err(denied("Empty or oversized script"));
        }
        let tmp = self.root.join(format!(".aerocast-{nonce:032x}.tmp"));
        let mut stage = security::create_file(&tmp)
            .map_err(|e| context("Cannot create private staging file", &tmp, e))?;
        let publish = || -> io::Result<()> {
            security::private(&stage, false)
                .map_err(|e| context("Unsafe staging permissions", &tmp, e))?;
            stage
                .write_all(bytes)
                .and_then(|_| stage.sync_all())
                .map_err(|e| context("Cannot write staged script", &tmp, e))?;
            check_file(&stage).map_err(|e| context("Unsafe staged script", &tmp, e))?;
            if cancelled() {
                return Err(io::Error::other("Action cancelled"));
            }
            let Some((original, _)) = old else {
                return rename_new(&stage, &dest)
                    .map_err(|e| context("Cannot publish script", &dest, e));
            };
            // As for Unix extension updates, keep a same-directory rollback
            // copy. If another file wins the destination, preserve both.
            let backup = self.root.join(format!(".aerocast-{nonce:032x}.bak"));
            rename_new(&original, &backup)
                .map_err(|e| context("Cannot stage previous script", &backup, e))?;
            if let Err(error) = rename_new(&stage, &dest) {
                if rename_new(&original, &dest).is_err() {
                    return Err(io::Error::other(format!(
                        "Destination occupied; original retained at {}",
                        backup.display()
                    )));
                }
                return Err(context("Cannot publish script update", &dest, error));
            }
            let _ = delete(&original);
            Ok(())
        };
        let result = publish();
        if result.is_err() {
            let _ = delete(&stage);
        }
        result
    }
}

fn delete(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the live handle has DELETE access and the buffer is exactly
    // FILE_DISPOSITION_INFO. Close deletes only this handle's file.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of_val(&info) as u32,
        )
    }?;
    Ok(())
}

fn rename_new(file: &File, dest: &Path) -> io::Result<()> {
    let name: Vec<u16> = dest.as_os_str().encode_wide().collect();
    let bytes = size_of_val(name.as_slice());
    let size = size_of::<FILE_RENAME_INFO>() + bytes;
    let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
    // SAFETY: pointer-aligned storage holds FILE_RENAME_INFO and the entire
    // UTF-16 name. Zero initializes ReplaceIfExists=false and RootDirectory=NULL.
    // The source handle, allocation and fully qualified name live through the call.
    unsafe {
        let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        (*info).FileNameLength = bytes as u32;
        let target = info
            .cast::<u8>()
            .add(std::mem::offset_of!(FILE_RENAME_INFO, FileName));
        std::ptr::copy_nonoverlapping(name.as_ptr(), target.cast(), name.len());
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            info.cast(),
            size as u32,
        )
    }?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_simple_managed_names_under_the_profile() {
        for id in ["../escape", "name.py", "id:stream", "-id", "x\\a", "A"] {
            assert!(filename(id).is_err());
        }
        let profile = Path::new(r"C:\Users\owner");
        for root in [
            r"C:\Users\owner",
            r"C:\Users\owner2\scripts",
            r"C:\Users\owner\..\public",
            r"C:\Users\owner\NUL.txt",
            r"C:\Users\owner\scripts:stream",
            r"C:\Users\owner\scripts.",
            r"\\server\share\scripts",
            r"\\?\C:\Users\owner\scripts",
        ] {
            assert!(
                Directory::open(profile, Path::new(root), false).is_err(),
                "{root}"
            );
        }
    }

    #[test]
    fn refuses_untrusted_write_grants_and_reparse_subdirectories() {
        let profile = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let temp = tempfile::tempdir_in(&profile).unwrap();
        let root = temp.path().join("scripts");
        let dir = Directory::open(&profile, &root, true)
            .expect("create private scripts directory for ACL test")
            .expect("scripts directory should exist");
        let dest = root.join(filename("demo").unwrap());
        // Use the real creation path: an elevated token may default to the
        // Administrators group as owner even when the inherited ACL is private.
        dir.commit("demo", None, Some(b"test"), 0, &|| false)
            .expect("publish user-owned ACL fixture");
        assert_eq!(dir.read("demo").unwrap().unwrap(), b"test");
        let icacls =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\icacls.exe");
        // An additional Everyone write grant on this disposable file
        // must invalidate its owner check even though our SID still owns it.
        let grant = std::process::Command::new(icacls)
            .arg(&dest)
            .args(["/grant", "*S-1-1-0:W"])
            .output()
            .unwrap();
        assert!(
            grant.status.success(),
            "icacls: {}",
            String::from_utf8_lossy(&grant.stderr)
        );
        let error = dir
            .read("demo")
            .expect_err("Everyone write must be refused");
        assert!(error.to_string().contains("DACL grants write"), "{error}");
        let link = temp.path().join("redirect");
        // Creating a symlink requires developer mode or a privilege.
        if std::os::windows::fs::symlink_dir(&root, &link).is_ok() {
            assert!(Directory::open(&profile, &link.join("escape"), true).is_err());
            assert!(!root.join("escape").exists());
        }
    }

    #[test]
    fn publish_rejects_competing_files_tampering_and_linked_data() {
        let profile = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let temp = tempfile::tempdir_in(&profile).unwrap();
        let root = temp.path().join("scripts");
        let dir = Directory::open(&profile, &root, true)
            .expect("create private scripts directory for publication test")
            .expect("scripts directory should exist");
        let dest = root.join(filename("demo").unwrap());
        let checks = std::cell::Cell::new(0);
        let cancel = || {
            checks.set(checks.get() + 1);
            checks.get() == 2
        };
        let error = dir
            .commit("demo", None, Some(b"v1"), 0, &cancel)
            .unwrap_err();
        assert_eq!(
            checks.get(),
            2,
            "failed before staged cancellation: {error}"
        );
        assert!(root.read_dir().unwrap().next().is_none());
        let stage = root.join(format!(".aerocast-{:032x}.tmp", 1));
        std::fs::write(&stage, "collision").unwrap();
        assert!(dir.commit("demo", None, Some(b"v1"), 1, &|| false).is_err());
        assert_eq!(std::fs::read(&stage).unwrap(), b"collision");
        let calls = std::cell::Cell::new(0);
        let race = || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                security::create_file(&dest)
                    .unwrap()
                    .write_all(b"competing")
                    .unwrap();
            }
            false
        };
        let error = dir.commit("demo", None, Some(b"v1"), 2, &race).unwrap_err();
        assert_eq!(calls.get(), 2, "failed before publication race: {error}");
        assert_eq!(dir.read("demo").unwrap().unwrap(), b"competing");
        assert_eq!(std::fs::read(&dest).unwrap(), b"competing");
        assert!(dir.commit("demo", Some(b"v1"), None, 3, &|| false).is_err());
        let link = root.join("linked");
        std::fs::hard_link(&dest, &link).unwrap();
        let error = dir.read("demo").unwrap_err();
        assert!(error.to_string().contains("hard links"), "{error}");
        std::fs::remove_file(link).unwrap();
        assert_eq!(dir.read("demo").unwrap().unwrap(), b"competing");
        std::fs::write(format!("{}:notes", dest.display()), "extra").unwrap();
        let error = dir
            .commit("demo", Some(b"competing"), None, 4, &|| false)
            .unwrap_err();
        assert!(error.to_string().contains("NTFS data stream"), "{error}");
        assert_eq!(std::fs::read(&dest).unwrap(), b"competing");
    }
}
