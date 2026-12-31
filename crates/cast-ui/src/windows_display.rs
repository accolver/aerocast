use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow};

// App-level hide is a no-op on this platform. Only change the launcher HWND,
// leaving other AeroCast surfaces (desktop widgets) alone.
pub(super) fn set_visible(window: &gpui::Window, visible: bool) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        tracing::warn!("Unable to change launcher visibility: no native window");
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let mode = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
    // SAFETY: The GPUI window owns this HWND for the entire main-thread call.
    // ShowWindow returns the *previous* visibility, not a success indicator.
    unsafe {
        ShowWindow(win32.hwnd.get() as _, mode);
    }
}
