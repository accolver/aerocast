//! Shared native window enumeration for Search Windows and Workspaces.
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null;
use windows::Win32::Foundation::{HWND as ComWindow, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Window {
    pub id: u64,
    pub pid: u32,
    pub image: PathBuf,
    pub package: Option<String>,
    pub title: String,
    pub placement: Option<Placement>,
}

pub struct Placement {
    pub rect: [i32; 4],
    pub minimized: bool,
    pub maximized: bool,
}

/// Only use a plain catalog shortcut, never the image path as a launch command.
pub fn shortcut_image(path: &Path) -> Option<PathBuf> {
    super::native::shortcut_target(path.as_os_str(), true)
}

pub(super) fn with_com<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // SAFETY: COM stays initialized on this thread for the lifetime of the
    // interface. Balance both S_OK and S_FALSE, but not an existing MTA.
    unsafe {
        let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        if hr < 0 && hr != RPC_E_CHANGED_MODE.0 {
            return Err("Cannot initialize Windows desktop services".into());
        }
        let result = f();
        if hr >= 0 {
            CoUninitialize();
        }
        result
    }
}

fn with_desktop<T>(
    f: impl FnOnce(&IVirtualDesktopManager) -> Result<T, String>,
) -> Result<T, String> {
    with_com(|| {
        // SAFETY: the COM apartment outlives this interface.
        let desktop = unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL) }
            .map_err(|_| "Windows virtual desktop manager unavailable")?;
        f(&desktop)
    })
}

unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous; the vector belongs to list().
    unsafe { &mut *(param as *mut Vec<HWND>) }.push(hwnd);
    1
}

fn app_pid(desktop: &IVirtualDesktopManager, hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: all values are copied out by Win32. A disappeared HWND fails
    // validation. Skip our own windows before attempting any caption reads.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0
            || pid == std::process::id()
            || IsWindowVisible(hwnd) == 0
            || hwnd == GetShellWindow()
            || GetAncestor(hwnd, GA_ROOT) != hwnd
        {
            return None;
        }
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            std::ptr::from_mut(&mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0
            || cloaked != 0
            || (style & WS_EX_APPWINDOW == 0 && !GetWindow(hwnd, GW_OWNER).is_null())
            || GetWindowTextLengthW(hwnd) <= 0
            || !desktop
                .IsWindowOnCurrentVirtualDesktop(ComWindow(hwnd))
                .ok()?
                .as_bool()
        {
            return None;
        }
    }
    Some(pid)
}

fn identity(pid: u32) -> Option<(PathBuf, Option<String>)> {
    let mut buf = vec![0; 32768];
    let mut len = buf.len() as u32;
    // SAFETY: request query access only; release the handle on either result.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        // A packaged app's install directory changes on update. Match the same
        // stable AppUserModelID used by the AppsFolder catalog when available.
        let mut id = [0u16; 256];
        let mut count = id.len() as u32;
        let result = GetApplicationUserModelId(process, &mut count, id.as_mut_ptr());
        CloseHandle(process);
        let package = (result == ERROR_SUCCESS)
            .then(|| String::from_utf16(&id[..count.saturating_sub(1) as usize]).ok())
            .flatten()
            .filter(|name| super::package_id(name))
            .map(|name| format!("uwp/{name}"));
        (ok != 0).then(|| {
            (
                PathBuf::from(OsString::from_wide(&buf[..len as usize])),
                package,
            )
        })
    }
}

fn placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut p = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: writable, initialized output with the required length.
    (unsafe { GetWindowPlacement(hwnd, &mut p) } != 0).then_some(p)
}

pub fn list(titles: bool, cancelled: &dyn Fn() -> bool) -> Result<Vec<Window>, String> {
    with_desktop(|desktop| {
        let mut handles: Vec<HWND> = vec![];
        // SAFETY: collect borrows this vector only while EnumWindows runs.
        if unsafe { EnumWindows(Some(collect), (&mut handles as *mut Vec<HWND>) as LPARAM) } == 0 {
            return Err("Could not list Windows applications".into());
        }
        let mut result = vec![];
        for hwnd in handles {
            cast_platform::system::check_cancelled(cancelled)?;
            let Some(pid) = app_pid(desktop, hwnd) else {
                continue;
            };
            let Some((mut image, mut package)) = identity(pid) else {
                continue;
            };
            if image
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
            {
                // One host process can frame windows for unrelated packaged apps.
                let Some(app) = super::native::framed_app(hwnd).and_then(|app| identity(app.pid))
                else {
                    continue;
                };
                (image, package) = app;
            }
            let title = if titles {
                let mut buf = [0; 2048];
                // SAFETY: GetWindowTextW copies at most the supplied capacity.
                let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                String::new()
            };
            let placement = placement(hwnd).and_then(|p| {
                let r = p.rcNormalPosition;
                Some(Placement {
                    rect: [
                        r.left,
                        r.top,
                        r.right.checked_sub(r.left)?,
                        r.bottom.checked_sub(r.top)?,
                    ],
                    minimized: p.showCmd == SW_SHOWMINIMIZED as u32,
                    maximized: p.showCmd == SW_SHOWMAXIMIZED as u32
                        || p.flags & WPF_RESTORETOMAXIMIZED != 0,
                })
            });
            result.push(Window {
                id: hwnd as u64,
                pid,
                image,
                package,
                title,
                placement,
            });
        }
        Ok(result)
    })
}

fn with_window(
    id: u64,
    pid: u32,
    f: impl FnOnce(HWND) -> Result<(), String>,
) -> Result<(), String> {
    with_desktop(|desktop| {
        let hwnd = id as HWND;
        if hwnd as u64 != id || app_pid(desktop, hwnd) != Some(pid) {
            return Err("Window closed or changed desktops. Refresh and try again.".into());
        }
        f(hwnd)
    })
}

pub fn focus(id: u64, pid: u32) -> Result<(), String> {
    with_window(id, pid, |hwnd| {
        // SAFETY: a recently enumerated top-level window, ownership rechecked.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindowAsync(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd) == 0 && GetForegroundWindow() != hwnd {
                return Err("Windows declined the request to focus this window".into());
            }
        }
        Ok(())
    })
}

pub fn place(id: u64, pid: u32, saved: Placement) -> Result<(), String> {
    with_window(id, pid, |hwnd| {
        let mut p = placement(hwnd).ok_or("Window placement unavailable")?;
        let [left, top, width, height] = saved.rect;
        if width <= 0 || height <= 0 {
            return Err("Invalid window dimensions".into());
        }
        // Both APIs use workspace coordinates, including offsets for taskbars.
        p.rcNormalPosition = RECT {
            left,
            top,
            right: left.checked_add(width).ok_or("Invalid window width")?,
            bottom: top.checked_add(height).ok_or("Invalid window height")?,
        };
        p.flags = WPF_ASYNCWINDOWPLACEMENT;
        p.showCmd = if saved.minimized {
            if saved.maximized {
                p.flags |= WPF_RESTORETOMAXIMIZED;
            }
            SW_SHOWMINNOACTIVE
        } else if saved.maximized {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNOACTIVATE
        } as u32;
        // SAFETY: the system copies this structure before the call returns.
        if unsafe { SetWindowPlacement(hwnd, &p) } == 0 {
            return Err("Windows declined the window placement".into());
        }
        Ok(())
    })
}
