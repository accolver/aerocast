//! Per-user startup and the notification-area icon. No background shell processes.
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

fn login_command(path: &std::path::Path) -> io::Result<Vec<u16>> {
    let command: Vec<u16> = std::iter::once(b'"' as u16)
        .chain(path.as_os_str().encode_wide())
        .chain("\" --hidden\0".encode_utf16())
        .collect();
    if command.len() > 261 {
        return Err(io::Error::other("AeroCast path too long for the Run key"));
    }
    Ok(command)
}

pub fn set_login(enabled: bool) -> io::Result<()> {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = w!("AeroCast");
    let command = login_command(&std::env::current_exe()?)?;
    let mut existing = [0u16; 262];
    let mut bytes = size_of_val(&existing) as u32;
    // SAFETY: all registry names are terminated, sizes are bytes, and both
    // buffers live through their synchronous calls. Do not replace a different
    // installation's startup entry.
    let result = unsafe {
        match RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            RRF_RT_REG_SZ,
            null_mut(),
            existing.as_mut_ptr().cast(),
            &mut bytes,
        ) {
            ERROR_SUCCESS if existing.get(..bytes as usize / 2) != Some(command.as_slice()) => {
                return Err(io::Error::other(
                    "A different AeroCast startup entry exists",
                ));
            }
            ERROR_SUCCESS if enabled => return Ok(()),
            ERROR_SUCCESS => RegDeleteKeyValueW(HKEY_CURRENT_USER, key, name),
            ERROR_FILE_NOT_FOUND if !enabled => return Ok(()),
            ERROR_FILE_NOT_FOUND => RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key,
                name,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            ),
            other => other,
        }
    };
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result as i32))
    }
}

const ICON_EVENT: u32 = WM_APP + 1;
const ACTIVATE: u32 = WM_APP + 2;
const READD: u32 = WM_APP + 3;
const VISIBILITY: u32 = WM_APP + 4;
const KEY_SELECT: u32 = NIN_SELECT | 1; // NIN_KEYSELECT
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

unsafe extern "system" fn procedure(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: no borrowed state crosses the window procedure. Defer work to
    // the message loop even when Explorer sends a synchronous notification.
    unsafe {
        match msg {
            ICON_EVENT if matches!(lparam as u32 & 0xffff, NIN_SELECT | KEY_SELECT) => {
                PostMessageW(hwnd, ACTIVATE, 0, 0);
            }
            WM_DESTROY => PostQuitMessage(0),
            m if m != 0 && TASKBAR_CREATED.get() == Some(&m) => {
                PostMessageW(hwnd, READD, 0, 0);
            }
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
    0
}

fn icon(hwnd: HWND, visible: bool) -> bool {
    let mut tip = [0; 128];
    for (slot, unit) in tip.iter_mut().zip("AeroCast".encode_utf16()) {
        *slot = unit;
    }
    // SAFETY: both icons are shared resources. Explorer copies the structure.
    unsafe {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: ICON_EVENT,
            szTip: tip,
            ..Default::default()
        };
        if !visible {
            Shell_NotifyIconW(NIM_DELETE, &data);
            return false;
        }
        let resource = LoadIconW(GetModuleHandleW(null()), 1usize as _);
        data.hIcon = if resource.is_null() {
            LoadIconW(null_mut(), IDI_APPLICATION)
        } else {
            resource
        };
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 && Shell_NotifyIconW(NIM_MODIFY, &data) == 0 {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
            Shell_NotifyIconW(NIM_DELETE, &data);
            return false;
        }
    }
    true
}

pub struct Tray(usize);

impl Tray {
    pub fn start(
        activate: impl Fn() + Send + 'static,
        report: impl Fn(&'static str) + Send + 'static,
    ) -> io::Result<Self> {
        let (ready, rx) = std::sync::mpsc::sync_channel(1);
        // SAFETY: this thread owns the hidden top-level window until shutdown.
        // A message-only window would miss Explorer's TaskbarCreated broadcast.
        std::thread::Builder::new()
            .name("windows-tray".into())
            .spawn(move || unsafe {
                TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
                let class = WNDCLASSW {
                    hInstance: GetModuleHandleW(null()),
                    lpszClassName: w!("AeroCast.NotificationIcon"),
                    lpfnWndProc: Some(procedure),
                    ..Default::default()
                };
                if RegisterClassW(&class) == 0 {
                    let _ = ready.send(Err(io::Error::last_os_error()));
                    return;
                }
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    class.lpszClassName,
                    null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    class.hInstance,
                    null(),
                );
                if hwnd.is_null() {
                    let _ = ready.send(Err(io::Error::last_os_error()));
                } else if ready.send(Ok(Self(hwnd as usize))).is_ok() {
                    let mut msg = MSG::default();
                    let mut enabled = false;
                    let mut registered = false;
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        if msg.hwnd != hwnd {
                            DispatchMessageW(&msg);
                            continue;
                        }
                        match msg.message {
                            ACTIVATE if registered => activate(),
                            VISIBILITY | READD | WM_TIMER => {
                                if msg.message == VISIBILITY {
                                    enabled = msg.wParam != 0;
                                }
                                KillTimer(hwnd, 1);
                                registered = icon(hwnd, enabled);
                                report(if registered {
                                    "enabled"
                                } else if enabled {
                                    SetTimer(hwnd, 1, 15_000, None);
                                    "unavailable; retrying"
                                } else {
                                    "disabled"
                                });
                            }
                            WM_CLOSE => {
                                icon(hwnd, false);
                                DestroyWindow(hwnd);
                            }
                            _ => {
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                }
                UnregisterClassW(class.lpszClassName, class.hInstance);
            })?;
        rx.recv().map_err(io::Error::other)?
    }

    pub fn set_visible(&self, visible: bool) -> io::Result<()> {
        // SAFETY: message arguments are plain integers; no pointers are posted.
        if unsafe { PostMessageW(self.0 as HWND, VISIBILITY, visible as usize, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: let the window's owning thread destroy it.
        unsafe { PostMessageW(self.0 as HWND, WM_CLOSE, 0, 0) };
    }
}

#[test]
fn startup_quotes_the_executable_and_starts_hidden_without_truncation() {
    let path = std::path::Path::new(r"C:\Program Files\AéroCast\aerocast-daemon.exe");
    assert_eq!(
        String::from_utf16(&login_command(path).unwrap()).unwrap(),
        "\"C:\\Program Files\\AéroCast\\aerocast-daemon.exe\" --hidden\0"
    );
    assert!(login_command(&path.join("x".repeat(260))).is_err());
}
