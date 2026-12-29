use cast_platform::{
    BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome, PlatformBackend,
    PlatformError, validate_open_with_target,
};
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::System::RemoteDesktop::*;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Programs, SHGetKnownFolderPath, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::GUID;

#[derive(Default)]
pub struct WindowsBackend;

impl WindowsBackend {
    pub fn new() -> Self {
        Self
    }
}

fn programs(folder: &GUID) -> Option<PathBuf> {
    let mut raw = null_mut();
    // SAFETY: on success the shell returns a NUL-terminated UTF-16 allocation.
    // Free the output even on failure, as required by SHGetKnownFolderPath.
    unsafe {
        let hr = SHGetKnownFolderPath(folder, 0, null_mut(), &mut raw);
        let path = (hr >= 0 && !raw.is_null()).then(|| {
            let mut len = 0;
            while *raw.add(len) != 0 {
                len += 1;
            }
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(raw, len)))
        });
        CoTaskMemFree(raw.cast());
        path
    }
}

fn open(target: &OsStr) -> Result<(), PlatformError> {
    let mut wide: Vec<_> = target.encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(PlatformError::Failed("invalid shell target".into()));
    }
    wide.push(0);
    // SAFETY: keep the terminated target alive through the call, pass no
    // command line, and balance only successful COM initializations.
    let code = unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let result = ShellExecuteW(
            null_mut(),
            null(),
            wide.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        if hr >= 0 {
            CoUninitialize();
        }
        result as isize
    };
    if code <= 32 {
        return Err(PlatformError::Failed(format!(
            "ShellExecuteW failed ({code})"
        )));
    }
    Ok(())
}

fn session_locked() -> Option<bool> {
    let mut raw = null_mut();
    let mut bytes = 0;
    // SAFETY: WTS owns the buffer until WTSFreeMemory. Check the returned
    // length and level before accessing the corresponding union member.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut raw,
            &mut bytes,
        ) == 0
            || raw.is_null()
        {
            return None;
        }
        let info = raw.cast::<WTSINFOEXW>();
        let observed = if bytes as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1 {
            let data = &(*info).Data.WTSInfoExLevel1;
            super::observation(data.SessionState == WTSActive, data.SessionFlags as u32)
        } else {
            None
        };
        WTSFreeMemory(raw.cast());
        observed
    }
}

impl PlatformBackend for WindowsBackend {
    fn profile(&self) -> OsProfile {
        OsProfile::Windows
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::empty()
    }

    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        let roots: Vec<_> = [&FOLDERID_Programs, &FOLDERID_CommonPrograms]
            .into_iter()
            .filter_map(programs)
            .collect();
        if roots.is_empty() {
            return Err(PlatformError::Failed("Start Menu unavailable".into()));
        }
        Ok(super::discover(&roots))
    }

    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError> {
        if !app.path.is_absolute()
            || !app
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            return Err(PlatformError::Failed("expected a Windows shortcut".into()));
        }
        open(app.path.as_os_str())
    }

    fn open_url_or_path(&self, target: &str) -> Result<(), PlatformError> {
        validate_open_with_target(target)?;
        open(OsStr::new(target))
    }

    fn frontmost_app(&self) -> Option<FrontmostApp> {
        None
    }

    fn write_clipboard(&self, _: &str, _: bool, _: [u8; 16]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("clipboard write".into()))
    }

    fn paste_to_origin_app(
        &self,
        _: &FrontmostApp,
        _: &str,
        _: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        Err(PlatformError::Unsupported("synthetic paste".into()))
    }

    fn is_session_locked(&self) -> bool {
        session_locked().unwrap_or(true)
    }

    fn watch_session_observations(&self, notify: &mut dyn FnMut(Option<bool>)) {
        loop {
            notify(session_locked());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}
