//! The launcher only offers recycling within the user profile. Never fall
//! back to filesystem removal when the shell declines a request.
use super::*;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, Prefix};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IShellItem, SHCreateItemFromParsingName,
};
use windows::core::PCWSTR;
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

fn eligible(path: &Path, home: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(home) else {
        return false;
    };
    let Some(raw) = path.to_str() else {
        return false;
    };
    if relative.as_os_str().is_empty()
        || !cast_platform::valid_file_search_path(raw)
        || raw[2..].contains(':')
        || raw
            .split(['/', '\\'])
            .any(|part| part.ends_with(['.', ' ']))
    {
        return false;
    }
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: drive is a terminated local disk root.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
        return false;
    }
    let mut current = home.to_owned();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return false;
        };
        current.push(name);
        if !current.symlink_metadata().is_ok_and(|m| {
            // Skip junctions, cloud placeholders, system files and hidden directories.
            m.file_attributes() & (0x400 | 0x4 | 0x2) == 0
        }) {
            return false;
        }
    }
    true
}

pub(super) fn send(paths: &[PathBuf]) -> Result<(), PlatformError> {
    let [path] = paths else {
        return Err(PlatformError::Unsupported(
            "Select a single file or folder".into(),
        ));
    };
    if !known_folder(&FOLDERID_Profile).is_some_and(|home| eligible(path, &home)) {
        return Err(PlatformError::Failed(
            "Select a local item inside your user profile".into(),
        ));
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    crate::desktop::with_com(|| {
        // SAFETY: a single validated local path is supplied to the Shell. The
        // COM objects and path buffer outlive the operation. Keep OS warnings
        // enabled, including the permanent-delete warning when a bin is full.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                .map_err(|e| e.to_string())?;
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| e.to_string())?;
            operation
                .SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING)
                .and_then(|_| operation.DeleteItem(&item, None))
                .and_then(|_| operation.PerformOperations())
                .map_err(|e| e.to_string())?;
            if operation
                .GetAnyOperationsAborted()
                .map_err(|e| e.to_string())?
                .as_bool()
            {
                return Err("Recycle cancelled".into());
            }
        }
        Ok(())
    })
    .map_err(PlatformError::Failed)
}

#[cfg(test)]
#[test]
fn refuses_protected_locations_without_contacting_the_shell() {
    let home = Path::new(r"C:\Users\Tester");
    for path in [
        r"C:\Users\Tester",
        r"C:\Users",
        r"C:\Users\Tester\..\Other",
        r"\\server\share\a",
        r"C:\Users\Tester\file:stream",
        r"\\?\C:\Users\Tester\file",
    ] {
        assert!(!eligible(Path::new(path), home));
    }
}
