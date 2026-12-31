//! Only offer processes behind the same interactive windows as Search Windows.
//! The picker retains a PID and creation time, never a handle or a window title.
use crate::{WindowsBackend, desktop};
use cast_platform::{
    PlatformBackend,
    system::{Process, ProcessId, Signal, check_cancelled, safe_pid, verified_signal},
};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, WAIT_TIMEOUT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::Security::{
    GetLengthSid, GetTokenInformation, IsValidSid, IsWellKnownSid, TOKEN_INFORMATION_CLASS,
    TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenSessionId, TokenUIAccess, TokenUser,
    WinLocalServiceSid, WinLocalSystemSid, WinNetworkServiceSid,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, GetProcessTimes, IsProcessCritical, OpenProcess,
    OpenProcessToken, PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROTECTION_LEVEL_NONE, ProcessProtectionLevelInfo,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetShellWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    WM_CLOSE,
};

const UNAVAILABLE: &str = "Cannot verify this app on the current desktop. Use Task Manager.";

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: only successful OpenProcess[Token] results are wrapped.
        unsafe { CloseHandle(self.0) };
    }
}

#[derive(PartialEq, Eq)]
struct Owner {
    sid: Vec<u8>,
    session: u32,
}

fn token_word(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Option<u32> {
    let mut value = 0u32;
    let size = size_of_val(&value) as u32;
    let mut len = 0;
    // SAFETY: SessionId, UIAccess and TOKEN_ELEVATION each contain one DWORD.
    let ok = unsafe {
        GetTokenInformation(
            token,
            class,
            std::ptr::from_mut(&mut value).cast(),
            size,
            &mut len,
        )
    };
    (ok != 0 && len == size).then_some(value)
}

fn owner(process: HANDLE) -> Option<Owner> {
    let mut token = null_mut();
    // SAFETY: request query rights only. Never adjust privileges or impersonate.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = Handle(token);
    let session = token_word(token.0, TokenSessionId)?;
    if session == 0
        || token_word(token.0, TokenElevation)? != 0
        || token_word(token.0, TokenUIAccess)? != 0
    {
        return None;
    }
    let mut info = [0usize; 32];
    let mut len = 0;
    // SAFETY: the aligned buffer holds TOKEN_USER and its SID. Copy the valid
    // binary SID while the buffer is live, before returning the owner.
    unsafe {
        if GetTokenInformation(
            token.0,
            TokenUser,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as u32,
            &mut len,
        ) == 0
            || (len as usize) < size_of::<TOKEN_USER>()
        {
            return None;
        }
        let sid = (*info.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        if sid.is_null()
            || IsValidSid(sid) == 0
            || [WinLocalSystemSid, WinLocalServiceSid, WinNetworkServiceSid]
                .into_iter()
                .any(|kind| IsWellKnownSid(sid, kind) != 0)
        {
            return None;
        }
        Some(Owner {
            sid: std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize).to_vec(),
            session,
        })
    }
}

struct Desktop {
    owner: Owner,
    windows: PathBuf,
    shell: u32,
}

struct Identity {
    image: String,
    start: u64,
}

fn identity(process: HANDLE) -> Option<Identity> {
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    let mut protection = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    // SAFETY: sized output buffers and a live process handle. Reject any
    // failed probe, including unknown process protection levels.
    unsafe {
        if GetProcessInformation(
            process,
            ProcessProtectionLevelInfo,
            std::ptr::from_mut(&mut protection).cast(),
            size_of_val(&protection) as u32,
        ) == 0
            || protection.ProtectionLevel != PROTECTION_LEVEL_NONE
            || GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) == 0
            || QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) == 0
        {
            return None;
        }
    }
    Some(Identity {
        image: String::from_utf16(path.get(..len as usize)?).ok()?,
        start: (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime),
    })
}

impl Desktop {
    fn current() -> Option<Self> {
        let mut shell = 0;
        // SAFETY: borrow the current process pseudo-handle and shell window.
        // Release the shell allocation even on a UTF-16 conversion error.
        unsafe {
            if GetWindowThreadProcessId(GetShellWindow(), &mut shell) == 0 || shell == 0 {
                return None;
            }
            let raw = SHGetKnownFolderPath(&FOLDERID_Windows, KF_FLAG_DEFAULT, None).ok()?;
            let path = raw.to_string();
            CoTaskMemFree(Some(raw.0.cast()));
            Some(Self {
                owner: owner(GetCurrentProcess())?,
                windows: PathBuf::from(path.ok()?.to_lowercase()),
                shell,
            })
        }
    }

    fn inspect(&self, window: &desktop::Window, force: bool) -> Option<(Handle, Process)> {
        let pid = window.pid;
        if !safe_pid(pid, std::process::id()) || pid <= 4 || pid == self.shell {
            return None;
        }
        let mut access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        if force {
            access |= PROCESS_TERMINATE;
        }
        // SAFETY: OpenProcess validates the PID. Keep this exact handle alive
        // through identity checks and any subsequent action.
        let raw = unsafe { OpenProcess(access, 0, pid) };
        if raw.is_null() {
            return None;
        }
        let handle = Handle(raw);
        let row = self.row(window, &owner(raw)?, &identity(raw)?)?;
        interactive(raw, window).then_some((handle, row))
    }

    fn row(&self, window: &desktop::Window, user: &Owner, identity: &Identity) -> Option<Process> {
        // Search Windows can resolve a shared frame host to its packaged app.
        // Never operate on that host on behalf of one of its clients.
        if user != &self.owner || identity.start == 0 || window.image != Path::new(&identity.image)
        {
            return None;
        }
        Some(Process {
            id: ProcessId {
                pid: window.pid,
                start: identity.start.to_string(),
            },
            name: app_name(&identity.image, &self.windows)?.to_owned(),
            // The Windows chooser labels apps by executable and PID only.
            cpu: 0.0,
            rss_kib: 0,
        })
    }
}

fn app_name<'a>(image: &'a str, windows: &Path) -> Option<&'a str> {
    let path = Path::new(image);
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || components.next() != Some(Component::RootDir)
        || !components.all(|part| matches!(part, Component::Normal(_)))
        || Path::new(&image.to_lowercase()).starts_with(windows)
    {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".exe")
        || matches!(
            lower.as_str(),
            "explorer.exe" | "applicationframehost.exe" | "aerocast.exe" | "aerocast-daemon.exe"
        )
    {
        return None;
    }
    Some(name)
}

fn interactive(process: HANDLE, window: &desktop::Window) -> bool {
    let hwnd = window.id as HWND;
    let mut pid = 0;
    let mut critical = 0;
    let mut cloaked = 0u32;
    // SAFETY: probe the live process and recheck HWND ownership last. Both
    // disappearance and an inability to verify visibility fail closed.
    unsafe {
        WaitForSingleObject(process, 0) == WAIT_TIMEOUT
            && IsProcessCritical(process, &mut critical) != 0
            && critical == 0
            && IsWindowVisible(hwnd) != 0
            && GetAncestor(hwnd, GA_ROOT) == hwnd
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                std::ptr::from_mut(&mut cloaked).cast(),
                size_of_val(&cloaked) as u32,
            ) >= 0
            && cloaked == 0
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == window.pid
    }
}

fn check_session(backend: &WindowsBackend, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    check_cancelled(cancelled)?;
    if backend.is_session_locked() {
        return Err("Session is locked".into());
    }
    Ok(())
}

pub(super) fn list(
    backend: &WindowsBackend,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Process>, String> {
    check_session(backend, cancelled)?;
    let desktop = Desktop::current().ok_or(UNAVAILABLE)?;
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for window in desktop::list(false, cancelled)? {
        check_cancelled(cancelled)?;
        if !seen.contains(&window.pid)
            && let Some((_, app)) = desktop.inspect(&window, false)
        {
            seen.insert(window.pid);
            apps.push(app);
        }
    }
    check_session(backend, cancelled)?;
    Ok(apps)
}

pub(super) fn quit(
    backend: &WindowsBackend,
    id: &ProcessId,
    signal: Signal,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    check_session(backend, cancelled)?;
    let desktop = Desktop::current().ok_or(UNAVAILABLE)?;
    let mut requested = false;
    // Refresh the current virtual desktop after confirmation. Never trust a
    // saved HWND, reopen by PID after verification, or escalate a failed close.
    for window in desktop::list(false, cancelled)?
        .iter()
        .filter(|w| w.pid == id.pid)
    {
        check_cancelled(cancelled)?;
        let Some((handle, app)) = desktop.inspect(window, signal == Signal::Kill) else {
            continue;
        };
        check_session(backend, cancelled)?;
        verified_signal(
            id,
            std::process::id(),
            signal,
            |_| Some(app.id),
            |_, signal| request(&handle, window, signal),
            cancelled,
        )?;
        requested = true;
        if signal == Signal::Kill {
            break;
        }
    }
    requested.then_some(()).ok_or_else(|| UNAVAILABLE.into())
}

fn request(handle: &Handle, window: &desktop::Window, signal: Signal) -> Result<(), String> {
    if !interactive(handle.0, window) {
        return Err(UNAVAILABLE.into());
    }
    // SAFETY: WM_CLOSE has no pointer arguments and lets the app prompt
    // or refuse. Only an explicit, confirmed Kill uses the verified handle.
    let accepted = unsafe {
        match signal {
            Signal::Term => PostMessageW(window.id as HWND, WM_CLOSE, 0, 0),
            Signal::Kill => TerminateProcess(handle.0, 1),
        }
    };
    (accepted != 0)
        .then_some(())
        .ok_or_else(|| format!("Windows declined the request: {}", super::last_error()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::system::{SystemAction, SystemActionsBackend};

    #[test]
    fn native_identity_uses_the_process_creation_time_and_image() {
        // SAFETY: borrow the current process pseudo-handle; no action is sent.
        let process = unsafe { GetCurrentProcess() };
        let observed = identity(process).unwrap();
        assert_ne!(observed.start, 0);
        assert_eq!(observed.start, identity(process).unwrap().start);
        assert_eq!(
            Path::new(&observed.image).file_name(),
            std::env::current_exe().unwrap().file_name(),
        );
    }

    #[test]
    fn only_the_same_user_session_and_executable_can_supply_a_picker_row() {
        let owner = |user, session| Owner {
            sid: vec![user],
            session,
        };
        let desktop = Desktop {
            owner: owner(1, 7),
            windows: PathBuf::from(r"c:\windows"),
            shell: 35,
        };
        let mut observed = Identity {
            image: r"C:\Program Files\Demo App\Demo.exe".into(),
            start: 133_123_456_789_123_456,
        };
        let window = desktop::Window {
            id: 0,
            pid: 123,
            image: observed.image.clone().into(),
            package: None,
            title: "Untrusted window caption".into(),
            placement: None,
        };
        let app = desktop.row(&window, &desktop.owner, &observed).unwrap();
        assert_eq!(app.name, "Demo.exe");
        assert_eq!(app.id.pid, 123);
        assert_eq!(app.id.start, "133123456789123456");
        assert!(desktop.row(&window, &owner(2, 7), &observed).is_none());
        assert!(desktop.row(&window, &owner(1, 8), &observed).is_none());
        observed.image = r"C:\Program Files\Host.exe".into();
        assert!(desktop.row(&window, &desktop.owner, &observed).is_none());
        observed.image = window.image.display().to_string();
        observed.start = 0;
        assert!(desktop.row(&window, &desktop.owner, &observed).is_none());
    }

    #[test]
    fn system_images_shared_hosts_and_ambiguous_paths_are_not_apps() {
        let windows = Path::new(r"c:\windows");
        for image in [
            r"C:\WINDOWS\System32\userinit.exe",
            r"C:\Apps\Explorer.EXE",
            r"C:\Apps\ApplicationFrameHost.exe",
            r"C:\Apps\AeroCast-Daemon.exe",
            r"C:\Apps\..\Windows\winlogon.exe",
            r"\\?\C:\Windows\System32\service.exe",
            r"relative.exe",
        ] {
            assert_eq!(app_name(image, windows), None, "{image}");
        }
        assert_eq!(
            app_name(r"C:\WindowsApps\Editor.exe", windows),
            Some("Editor.exe")
        );
    }

    #[test]
    fn cancelled_picker_and_both_quit_actions_stop_before_desktop_access() {
        let backend = WindowsBackend::new();
        assert_eq!(backend.processes(&|| true).unwrap_err(), "Cancelled");
        for signal in [Signal::Term, Signal::Kill] {
            let action = SystemAction::Signal(
                ProcessId {
                    pid: std::process::id(),
                    start: "1".into(),
                },
                signal,
            );
            assert!(action.destructive());
            assert_eq!(backend.perform(&action, &|| true).unwrap_err(), "Cancelled");
        }
    }
}
