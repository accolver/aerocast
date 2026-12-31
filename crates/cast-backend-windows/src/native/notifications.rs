//! Dedicated hidden top-level windows. In particular, delayed clipboard rendering
//! must never hold up suspend acknowledgement or lock notifications.
use super::{foreground, session_locked};
use cast_platform::SleepEvent;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::w;

type PowerHandler<'a> = RefCell<&'a mut dyn FnMut(SleepEvent)>;
const SESSION_CHANGED: u32 = WM_APP + 1;
static PRIVACY_EPOCH: AtomicU64 = AtomicU64::new(0);

// A lock/unlock or suspend/resume can both occur during image encoding or a
// blocking clipboard-owner callback. An unlocked state alone is not sufficient.
pub(super) fn epoch() -> u64 {
    PRIVACY_EPOCH.load(Ordering::Acquire)
}

fn invalidate() {
    PRIVACY_EPOCH.fetch_add(1, Ordering::AcqRel);
    foreground::forget();
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_WTSSESSION_CHANGE {
        // Sent messages bypass the thread's GetMessage loop. Route them back
        // to the loop, where the observed state can be verified with WTS.
        unsafe { PostMessageW(hwnd, SESSION_CHANGED, wp, 0) };
        return 0;
    }
    if msg == WM_POWERBROADCAST {
        let event = match wp as u32 {
            PBT_APMSUSPEND => SleepEvent::Preparing,
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMECRITICAL | PBT_APMRESUMESUSPEND => {
                SleepEvent::Awake
            }
            _ => return 1,
        };
        // SAFETY: only sleep() sets this pointer. The handler outlives its window,
        // runs on this thread only, and try_borrow_mut protects against reentry.
        let handler = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PowerHandler<'_> };
        if let Some(handler) = unsafe { handler.as_ref() }
            && let Ok(mut notify) = handler.try_borrow_mut()
        {
            if event == SleepEvent::Preparing {
                invalidate();
            }
            notify(event);
        }
        return 1;
    }
    if msg == WM_CLOSE {
        return 0;
    }
    // SAFETY: forward unchanged window-procedure parameters.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub(super) struct Window(pub HWND);

impl Window {
    pub fn new() -> Option<Self> {
        static CLASS: OnceLock<u16> = OnceLock::new();
        // SAFETY: the module, class name and window procedure have process lifetime.
        unsafe {
            let instance = GetModuleHandleW(null());
            let name = w!("AeroCast.PrivateNotifications");
            let atom = CLASS.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    lpszClassName: name,
                    hInstance: instance,
                    ..Default::default()
                })
            });
            if *atom == 0 {
                return None;
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                name,
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            (!hwnd.is_null()).then(|| Self(hwnd))
        }
    }

    pub fn message(&self) -> Option<MSG> {
        let mut msg = MSG::default();
        // SAFETY: the window belongs to this thread; MSG is writable for the call.
        (unsafe { GetMessageW(&mut msg, self.0, 0, 0) } > 0).then_some(msg)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: Window stays on its creating thread.
        unsafe { DestroyWindow(self.0) };
    }
}

pub(super) fn sleep(notify: &mut dyn FnMut(SleepEvent)) {
    let handler = RefCell::new(notify);
    let Some(window) = Window::new() else {
        handler.borrow_mut()(SleepEvent::Unavailable);
        return;
    };
    // SAFETY: the handler stays in scope until after DestroyWindow. Broadcasts
    // are delivered synchronously, so Preparing can wait for the purge barrier.
    unsafe {
        SetWindowLongPtrW(
            window.0,
            GWLP_USERDATA,
            std::ptr::from_ref(&handler) as isize,
        );
        if GetWindowLongPtrW(window.0, GWLP_USERDATA) == 0 {
            handler.borrow_mut()(SleepEvent::Unavailable);
            return;
        }
        handler.borrow_mut()(SleepEvent::Awake);
        while let Some(msg) = window.message() {
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(window.0, GWLP_USERDATA, 0);
    }
}

pub(super) fn session(notify: &mut dyn FnMut(Option<bool>)) {
    let mut sample = |locked: Option<bool>| {
        if locked != Some(false) {
            invalidate();
        }
        notify(locked);
    };
    if let Some(window) = Window::new() {
        // SAFETY: register a live window and unregister before destroying it.
        unsafe {
            let registered = WTSRegisterSessionNotification(window.0, NOTIFY_FOR_THIS_SESSION) != 0;
            if SetTimer(window.0, 1, 200, None) != 0 {
                sample(session_locked());
                while let Some(msg) = window.message() {
                    match msg.message {
                        SESSION_CHANGED if msg.wParam as u32 == WTS_SESSION_LOCK => {
                            // Purge immediately even if the WTS query still lags.
                            sample(session_locked().filter(|locked| *locked));
                        }
                        SESSION_CHANGED | WM_TIMER => sample(session_locked()),
                        _ => {
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
            if registered {
                WTSUnRegisterSessionNotification(window.0);
            }
        }
    }
    // Keep observing even when the desktop won't allocate a window or timer.
    loop {
        sample(session_locked());
        std::thread::sleep(Duration::from_millis(200));
    }
}
