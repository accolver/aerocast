//! Implement the same closed, typed system actions used by the other backends.
mod processes;

use super::{WindowsBackend, desktop::with_com};
use cast_platform::system::{
    Direction, Process, SystemAction, SystemActionsBackend, check_cancelled,
};
use std::ptr::{null, null_mut};
use windows::Win32::Media::Audio::{
    Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole,
    eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{IShellDispatch, Shell};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GetLastError};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, SYSTEM_POWER_STATUS, SetSuspendState,
};
use windows_sys::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, ExitWindowsEx, LockWorkStation, SHTDN_REASON_FLAG_PLANNED,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHEmptyRecycleBinW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, SC_MONITORPOWER, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APPCOMMAND,
    WM_SYSCOMMAND,
};

fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

fn power(action: &SystemAction, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    // A token is shared by all worker threads. Serialize changes, enable only
    // the already assigned shutdown right, and restore its previous state.
    static POWER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = POWER.lock().map_err(|_| "Power controls unavailable")?;
    check_cancelled(cancelled)?;
    let mut token = null_mut();
    let mut request = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        ..Default::default()
    };
    request.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    let mut previous = TOKEN_PRIVILEGES::default();
    let mut size = 0;
    // SAFETY: the one-entry buffer is sufficient for one privilege. Balance
    // the token handle on both success and failure; never force apps closed.
    unsafe {
        if LookupPrivilegeValueW(null(), SE_SHUTDOWN_NAME, &mut request.Privileges[0].Luid) == 0
            || OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            ) == 0
        {
            return Err(last_error());
        }
        let result = if AdjustTokenPrivileges(
            token,
            0,
            &request,
            size_of::<TOKEN_PRIVILEGES>() as u32,
            &mut previous,
            &mut size,
        ) == 0
            || GetLastError() != ERROR_SUCCESS
        {
            Err(last_error())
        } else {
            let accepted = match action {
                SystemAction::Sleep => SetSuspendState(false, false, false),
                SystemAction::RestartComputer => {
                    ExitWindowsEx(EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED) != 0
                }
                SystemAction::ShutDown => {
                    ExitWindowsEx(EWX_POWEROFF, SHTDN_REASON_FLAG_PLANNED) != 0
                }
                _ => false,
            };
            let result = if accepted { Ok(()) } else { Err(last_error()) };
            AdjustTokenPrivileges(token, 0, &previous, 0, null_mut(), null_mut());
            result
        };
        CloseHandle(token);
        result
    }
}

fn audio(action: &SystemAction) -> Result<(), String> {
    use SystemAction::*;
    let flow = if matches!(action, ToggleMicrophone) {
        eCapture
    } else {
        eRender
    };
    with_com(|| {
        // SAFETY: all interfaces are released on this COM thread. No custom
        // activation parameters or event context are needed.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?;
            let device = devices
                .GetDefaultAudioEndpoint(flow, eConsole)
                .map_err(|e| e.to_string())?;
            let endpoint: IAudioEndpointVolume = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| e.to_string())?;
            match action {
                Volume(level) if *level <= 100 => {
                    endpoint.SetMasterVolumeLevelScalar(*level as f32 / 100.0, null())
                }
                ToggleMicrophone | ToggleMute => endpoint
                    .GetMute()
                    .and_then(|muted| endpoint.SetMute(!muted.as_bool(), null())),
                _ => return Err("Invalid volume level".into()),
            }
            .map_err(|e| e.to_string())
        }
    })
}

fn send(msg: u32, code: u32) -> Result<(), String> {
    // SAFETY: scalar-only system messages. Limit the wait for a hung foreground
    // application; default handling forwards unhandled app commands to the shell.
    unsafe {
        let window = GetForegroundWindow();
        let (w, l) = if msg == WM_APPCOMMAND {
            (window as usize, (code as isize) << 16)
        } else {
            (code as usize, 2) // SC_MONITORPOWER: turn off
        };
        if window.is_null()
            || SendMessageTimeoutW(window, msg, w, l, SMTO_ABORTIFHUNG, 1000, null_mut()) == 0
        {
            return Err("Windows did not accept the system command".into());
        }
    }
    Ok(())
}

impl SystemActionsBackend for WindowsBackend {
    fn devices(&self, _: Direction, cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        check_cancelled(cancelled)?;
        Err("Choose the default device in Windows Sound settings".into())
    }

    fn processes(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<Process>, String> {
        processes::list(self, cancelled)
    }

    fn battery_status(&self, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        check_cancelled(cancelled)?;
        let mut status = SYSTEM_POWER_STATUS::default();
        // SAFETY: GetSystemPowerStatus writes to an owned local structure.
        if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
            return Err(last_error());
        }
        if status.BatteryFlag == 128 {
            return Ok("No system battery".into());
        }
        let charge = match status.BatteryLifePercent {
            percent @ 0..=100 => format!("{percent}%"),
            _ => "Unknown charge".into(),
        };
        let source = match status.ACLineStatus {
            0 => "On battery",
            1 if status.BatteryFlag != 255 && status.BatteryFlag & 8 != 0 => "Charging",
            1 => "Plugged in",
            _ => "Power source unknown",
        };
        Ok(format!("{charge} · {source}"))
    }

    fn perform(&self, action: &SystemAction, cancelled: &dyn Fn() -> bool) -> Result<(), String> {
        use SystemAction::*;
        check_cancelled(cancelled)?;
        match action {
            Sleep | RestartComputer | ShutDown => power(action, cancelled),
            SleepDisplay => send(WM_SYSCOMMAND, SC_MONITORPOWER),
            Lock | LogOut => {
                // SAFETY: no pointer arguments; request normal interactive logoff.
                let ok = unsafe {
                    if *action == Lock {
                        LockWorkStation()
                    } else {
                        ExitWindowsEx(EWX_LOGOFF, 0)
                    }
                };
                (ok != 0).then_some(()).ok_or_else(last_error)
            }
            ShowDesktop | RestoreWindows => with_com(|| {
                // SAFETY: the shell object stays on this initialized thread.
                unsafe {
                    let shell: IShellDispatch =
                        CoCreateInstance(&Shell, None, CLSCTX_ALL).map_err(|e| e.to_string())?;
                    if *action == ShowDesktop {
                        shell.MinimizeAll()
                    } else {
                        shell.UndoMinimizeALL()
                    }
                    .map_err(|e| e.to_string())
                }
            }),
            EmptyTrash => with_com(|| {
                // SAFETY: null selects all drives. The shared destructive-action
                // confirmation has already run before the backend is invoked.
                let hr = unsafe { SHEmptyRecycleBinW(null_mut(), null(), SHERB_NOCONFIRMATION) };
                (hr >= 0)
                    .then_some(())
                    .ok_or_else(|| format!("Cannot empty Recycle Bin ({hr:#x})"))
            }),
            Volume(_) | ToggleMute | ToggleMicrophone => audio(action),
            Signal(id, signal) => processes::quit(self, id, *signal, cancelled),
            // Documented WM_APPCOMMAND IDs (winuser.h); Play and Pause are
            // distinct commands, not aliases for the toggle key.
            MediaPlay => send(WM_APPCOMMAND, 46),
            MediaPause => send(WM_APPCOMMAND, 47),
            MediaPlayPause => send(WM_APPCOMMAND, 14),
            MediaNext => send(WM_APPCOMMAND, 11),
            MediaPrevious => send(WM_APPCOMMAND, 12),
            _ => Err("System command unavailable on Windows".into()),
        }
    }
}
