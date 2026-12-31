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

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "Use a private, user-owned local NTFS scripts directory under your profile")
}

fn filename(id: &str) -> io::Result<String> {
    if !(1..=40).contains(&id.len()) || id.starts_with('-')
        || !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(denied());
    }
    Ok(format!("{PREFIX}{id}.py"))
}

fn pin(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(denied());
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
        return Err(denied());
    }
    security::private(file, false)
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
        let Some(Component::Prefix(prefix)) = parts.next() else { return Err(denied()) };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir)
            || !profile.is_absolute() || profile.parent().is_none()
            || !root.starts_with(profile) || root == profile
        {
            return Err(denied());
        }
        let mut current = PathBuf::from(prefix.as_os_str());
        current.push(r"\");
        let drive: Vec<_> = current.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: drive is a NUL-terminated drive root, not a UNC/device path.
        if unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) } != 3 { // DRIVE_FIXED
            return Err(denied());
        }
        let mut parents = Vec::new();
        for part in parts {
            let Component::Normal(name) = part else { return Err(denied()) };
            let text = name.to_str().ok_or_else(denied)?;
            if text.contains([':', '\0']) || text.ends_with([' ', '.']) {
                return Err(denied());
            }
            current.push(name);
            let under_profile = current.starts_with(profile) && current != profile;
            let dir = match pin(&current) {
                Err(e) if under_profile && e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Ok(None);
                    }
                    // Create exactly one component below an already checked parent.
                    std::fs::create_dir(&current)?;
                    pin(&current)?
                }
                result => result?,
            };
            if current == profile {
                let mut fs = [0u16; 32];
                // SAFETY: dir remains open, and the binding passes the size of fs.
                unsafe {
                    GetVolumeInformationByHandleW(HANDLE(dir.as_raw_handle()), None, None, None, None, Some(&mut fs))
                }?;
                if !fs.starts_with(&[78, 84, 70, 83, 0]) { // NTFS
                    return Err(denied());
                }
            }
            if current == profile || under_profile {
                security::private(&dir, current != root)?;
            }
            parents.push(dir);
        }
        if current != root {
            return Err(denied());
        }
        Ok(Some(Self { root: current, _parents: parents }))
    }

    pub fn ids(&self) -> io::Result<Vec<String>> {
        let mut ids = Vec::new();
        for entry in self.root.read_dir()? {
            let name = entry?.file_name();
            if let Some(id) = name.to_str().and_then(|s| s.strip_prefix(PREFIX))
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
        let result = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ.0 | if modify { DELETE.0 } else { 0 })
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(self.root.join(filename(id)?));
        let file = match result {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        check_file(&file)?;
        let mut bytes = Vec::new();
        (&file).take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(denied());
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
            let (file, _) = old.ok_or_else(denied)?;
            return delete(&file);
        };
        if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
            return Err(denied());
        }
        let tmp = self.root.join(format!(".aerocast-{nonce:032x}.tmp"));
        let mut stage = OpenOptions::new()
            .create_new(true)
            .write(true)
            .access_mode(FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0 | DELETE.0)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(tmp)?;
        let publish = || -> io::Result<()> {
            check_file(&stage)?;
            stage.write_all(bytes)?;
            stage.sync_all()?;
            if cancelled() {
                return Err(io::Error::other("Action cancelled"));
            }
            let Some((original, _)) = old else {
                return rename_new(&stage, &dest);
            };
            // As for Unix extension updates, keep a same-directory rollback
            // copy. If another file wins the destination, preserve both.
            let backup = self.root.join(format!(".aerocast-{nonce:032x}.bak"));
            rename_new(&original, &backup)?;
            if let Err(error) = rename_new(&stage, &dest) {
                if rename_new(&original, &dest).is_err() {
                    return Err(io::Error::other(format!(
                        "Destination occupied; original retained at {}",
                        backup.display()
                    )));
                }
                return Err(error);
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
            HANDLE(file.as_raw_handle()), FileDispositionInfo,
            (&raw const info).cast(), size_of_val(&info) as u32,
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
        std::ptr::copy_nonoverlapping(name.as_ptr(), (&raw mut (*info).FileName).cast(), name.len());
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileRenameInfo, info.cast(), size as u32)
    }?;
    Ok(())
}
