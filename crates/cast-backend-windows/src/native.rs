use cast_platform::{
    AppCommand, BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome,
    PlatformBackend, PlatformError, validate_open_with_target,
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
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads,
    FOLDERID_LocalAppData, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_RoamingAppData,
    FOLDERID_Videos, FOLDERID_Windows, SHGetKnownFolderPath, ShellExecuteW,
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

fn known_folder(folder: &GUID) -> Option<PathBuf> {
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

fn shortcut_target(path: &OsStr) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    let mut wide: Vec<_> = path.encode_wide().collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    // SAFETY: the path stays terminated and alive through Load. Release both
    // interfaces before balancing COM initialization, including on errors.
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        // RPC_E_CHANGED_MODE means this thread already has another COM apartment.
        if hr < 0 && hr != windows::Win32::Foundation::RPC_E_CHANGED_MODE.0 {
            return None;
        }
        let target = (|| {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut buf = vec![0u16; 32768];
            link.GetPath(&mut buf, null_mut(), 0).ok()?;
            let end = buf.iter().position(|&c| c == 0)?;
            Some(PathBuf::from(OsString::from_wide(&buf[..end])))
        })();
        if hr >= 0 {
            CoUninitialize();
        }
        target
    }
}

fn app_command(
    app: &InstalledApp,
    command: AppCommand,
    note: Option<&cast_platform::NamedNote>,
) -> Option<std::process::Command> {
    use super::app_commands::Root;
    use AppCommand::*;
    let launcher = super::app_commands::launcher(app, command, note, |op| {
        known_folder(match op {
            OpenHome => &FOLDERID_Profile,
            OpenDownloads => &FOLDERID_Downloads,
            OpenDesktop => &FOLDERID_Desktop,
            OpenDocuments => &FOLDERID_Documents,
            OpenMusic => &FOLDERID_Music,
            OpenVideos => &FOLDERID_Videos,
            OpenPictures => &FOLDERID_Pictures,
            EditorSettings | EditorKeybindings => &FOLDERID_RoamingAppData,
            _ => return None,
        })
    })?;
    if ![&FOLDERID_Programs, &FOLDERID_CommonPrograms]
        .into_iter()
        .filter_map(known_folder)
        .any(|root| {
            app.path.strip_prefix(root).is_ok_and(|relative| {
                relative
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                    && relative.to_string_lossy().replace('\\', "/").to_lowercase() == app.app_id
            })
        })
        || !app.path.is_file()
    {
        return None;
    }
    let target = shortcut_target(app.path.as_os_str())?;
    let mut dirs = Vec::new();
    match launcher.root {
        Root::Programs => {
            dirs.extend(
                [&FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86]
                    .into_iter()
                    .filter_map(known_folder),
            );
            dirs.extend(known_folder(&FOLDERID_LocalAppData).map(|p| p.join("Programs")));
            if command == BrowseExtensions {
                dirs.extend(known_folder(&FOLDERID_LocalAppData));
            }
        }
        Root::Windows => dirs.extend(known_folder(&FOLDERID_Windows)),
        Root::Roaming => dirs.extend(known_folder(&FOLDERID_RoamingAppData)),
        Root::Local => dirs.extend(known_folder(&FOLDERID_LocalAppData)),
    }
    super::app_commands::prepare(&target, launcher, dirs)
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
            .filter_map(known_folder)
            .collect();
        if roots.is_empty() {
            return Err(PlatformError::Failed("Start Menu unavailable".into()));
        }
        Ok(super::discover(&roots))
    }

    fn supports_app_command(&self, app: &InstalledApp, command: AppCommand) -> bool {
        use AppCommand::*;
        let probe = if command == CreateNamedNote {
            NewNote
        } else {
            command
        };
        app_command(app, probe, None).is_some()
    }

    fn run_app_command(
        &self,
        app: &InstalledApp,
        command: AppCommand,
    ) -> Result<(), PlatformError> {
        let mut cmd = app_command(app, command, None)
            .ok_or_else(|| PlatformError::Unsupported("unverified Start Menu command".into()))?;
        cast_launch::launch(&mut cmd)
    }

    fn run_named_note(
        &self,
        app: &InstalledApp,
        note: &cast_platform::NamedNote,
    ) -> Result<(), PlatformError> {
        let mut cmd = app_command(app, AppCommand::CreateNamedNote, Some(note))
            .ok_or_else(|| PlatformError::Unsupported("unverified Start Menu command".into()))?;
        cast_launch::launch(&mut cmd)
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
