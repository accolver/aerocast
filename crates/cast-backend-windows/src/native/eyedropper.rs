//! A transient input surface consumes the click instead of forwarding it to
//! the application beneath the pointer. Only the selected pixel is read.
use super::{PlatformError, session_locked};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;
use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

pub(super) fn pick() -> Result<String, PlatformError> {
    let unavailable = || PlatformError::Failed("Screen eyedropper unavailable".into());
    let cancelled = || PlatformError::Failed("Color selection cancelled".into());
    if session_locked() != Some(false) {
        return Err(cancelled());
    }
    static CLASS: OnceLock<u16> = OnceLock::new();
    // SAFETY: the class name, shared cursor, module and default window procedure
    // live for the process. The worker that creates the HWND also destroys it.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(null());
        let name = w!("AeroCast.Eyedropper");
        if *CLASS.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                hInstance: instance,
                lpszClassName: name,
                lpfnWndProc: Some(DefWindowProcW),
                hCursor: LoadCursorW(null_mut(), IDC_CROSS),
                ..Default::default()
            })
        }) == 0
        {
            return Err(unavailable());
        }
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            name,
            null(),
            WS_POPUP,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(unavailable());
    }
    let window = super::notifications::Window(hwnd);
    // SAFETY: the worker owns the popup. An alpha of zero would make it
    // click-through, so hide and flush it before reading the selected point.
    unsafe {
        if SetLayeredWindowAttributes(hwnd, 0, 1, LWA_ALPHA) == 0 {
            return Err(unavailable());
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut check_lock = Instant::now();
    let mut pressed = false;
    let point = loop {
        let now = Instant::now();
        if now >= deadline || (now >= check_lock && session_locked() != Some(false)) {
            return Err(cancelled());
        }
        if now >= check_lock {
            check_lock = now + Duration::from_millis(200);
        }
        let mut msg = MSG::default();
        // SAFETY: only drain messages for this live, thread-owned popup.
        unsafe {
            if IsWindow(hwnd) == 0 || GetForegroundWindow() != hwnd {
                return Err(cancelled());
            }
            if PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) == 0 {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            match msg.message {
                WM_LBUTTONDOWN => pressed = true,
                WM_LBUTTONUP if pressed => break msg.pt,
                WM_RBUTTONDOWN | WM_CLOSE | WM_QUIT => return Err(cancelled()),
                WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => return Err(cancelled()),
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    };
    drop(window);
    if session_locked() != Some(false) {
        return Err(cancelled());
    }
    // SAFETY: a null HWND selects the screen DC. Release it on this thread
    // before checking the COLORREF for CLR_INVALID.
    let pixel = unsafe {
        if DwmFlush() < 0 {
            return Err(unavailable());
        }
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return Err(unavailable());
        }
        let value = GetPixel(dc, point.x, point.y);
        ReleaseDC(null_mut(), dc);
        value
    };
    if pixel == u32::MAX {
        return Err(unavailable());
    }
    let [r, g, b, _] = pixel.to_le_bytes();
    Ok(format!("#{r:02X}{g:02X}{b:02X}"))
}
