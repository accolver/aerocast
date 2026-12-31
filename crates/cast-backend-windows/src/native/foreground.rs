use super::session_locked;
use cast_platform::{FrontmostApp, PasteOutcome};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    IsWindowVisible, SetForegroundWindow,
};

// FrontmostApp is shared across platforms. Keep the native handle here, never
// serialize it, and revalidate the full identity before using it.
static ORIGIN: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

pub(super) fn forget() {
    ORIGIN.store(null_mut(), Ordering::Release);
}

fn pid(hwnd: HWND) -> Option<u32> {
    let mut id = 0;
    // SAFETY: the OS validates the HWND and writes the process ID to our local.
    unsafe { GetWindowThreadProcessId(hwnd, &mut id) };
    (id != 0).then_some(id)
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: only owned, successfully opened handles are wrapped.
        unsafe { CloseHandle(self.0) };
    }
}

fn process(id: u32) -> Option<Handle> {
    // SAFETY: OpenProcess validates the PID and returns a new handle on success.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    (!handle.is_null()).then(|| Handle(handle))
}

fn identity(id: u32) -> Option<FrontmostApp> {
    let process = process(id)?;
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: query-only process handle and valid, sized output buffers.
    unsafe {
        if QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) == 0
            || GetProcessTimes(process.0, &mut start, &mut end, &mut kernel, &mut user) == 0
        {
            return None;
        }
    }
    let start = ((start.dwHighDateTime as u64) << 32) | start.dwLowDateTime as u64;
    let base = path
        .get(..len as usize)?
        .rsplit(|&c| c == b'\\' as u16)
        .next()?;
    let exe = String::from_utf16(base).ok()?;
    let app_id = exe.to_ascii_lowercase();
    if start == 0 || app_id.trim().is_empty() {
        return None;
    }
    Some(FrontmostApp {
        pid: id,
        process_start_time: start,
        name: exe[..app_id.strip_suffix(".exe").unwrap_or(&app_id).len()].to_owned(),
        app_id,
    })
}

unsafe extern "system" fn core_window(hwnd: HWND, context: LPARAM) -> i32 {
    let mut name = [0; 64];
    // SAFETY: EnumChildWindows supplies a valid child, and passes the caller's
    // pointer unchanged for the duration of this synchronous enumeration.
    let len = unsafe { GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32) };
    if len > 0
        && name[..len as usize]
            .iter()
            .copied()
            .eq("Windows.UI.Core.CoreWindow".encode_utf16())
    {
        let found = unsafe { &mut *(context as *mut Option<u32>) };
        let id = pid(hwnd);
        if id.is_none() || (found.is_some() && *found != id) {
            *found = None;
            return 0;
        }
        *found = id;
    }
    1
}

pub(super) fn app(hwnd: HWND) -> Option<FrontmostApp> {
    let id = pid(hwnd)?;
    let mut app = identity(id)?;
    if app.app_id == "applicationframehost.exe" {
        let mut child = None::<u32>;
        // SAFETY: the callback uses this stack variable only during enumeration.
        unsafe {
            EnumChildWindows(
                hwnd,
                Some(core_window),
                std::ptr::from_mut(&mut child) as LPARAM,
            )
        };
        app = identity(child.filter(|&child| child != id)?)?;
    }
    (pid(hwnd) == Some(id)).then_some(app)
}

pub(super) fn remember() -> Option<FrontmostApp> {
    // SAFETY: querying the foreground window has no preconditions.
    let hwnd = unsafe { GetForegroundWindow() };
    let app = app(hwnd)?;
    if app.pid == std::process::id()
        || session_locked() != Some(false)
        || unsafe { GetForegroundWindow() } != hwnd
    {
        return None;
    }
    ORIGIN.store(hwnd, Ordering::Release);
    Some(app)
}

fn integrity(process: HANDLE) -> Option<u32> {
    let mut token = null_mut();
    // SAFETY: OpenProcessToken initializes a new owned handle on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = Handle(token);
    let mut info = [0usize; 32];
    let mut len = 0;
    // SAFETY: the buffer is pointer-aligned and large enough for a label + SID.
    // The returned SID is valid within that buffer until the end of this call.
    unsafe {
        if GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as u32,
            &mut len,
        ) == 0
            || (len as usize) < size_of::<TOKEN_MANDATORY_LABEL>()
        {
            return None;
        }
        let sid = (*info.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if sid.is_null() || IsValidSid(sid) == 0 {
            return None;
        }
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last.into()))
    }
}

fn verified(hwnd: HWND, expected: &FrontmostApp) -> bool {
    if hwnd.is_null()
        || hwnd != ORIGIN.load(Ordering::Acquire)
        || expected.pid == std::process::id()
        || app(hwnd).as_ref() != Some(expected)
    {
        return false;
    }
    // SAFETY: the current process pseudo-handle need not be closed.
    let ours = integrity(unsafe { GetCurrentProcess() });
    let theirs = process(expected.pid).and_then(|p| integrity(p.0));
    matches!((ours, theirs), (Some(a), Some(b)) if b <= a)
}

fn may_restore(hwnd: HWND) -> bool {
    // SAFETY: HWND values are checked by the OS, including stale handles.
    unsafe {
        let current = GetForegroundWindow();
        IsWindowVisible(hwnd) != 0 && (current == hwnd || pid(current) == Some(std::process::id()))
    }
}

pub(super) fn paste_target(expected: &FrontmostApp) -> Option<HWND> {
    let hwnd = ORIGIN.load(Ordering::Acquire);
    (verified(hwnd, expected) && may_restore(hwnd)).then_some(hwnd)
}

fn keys_released() -> bool {
    [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_V]
        .iter()
        // SAFETY: all values are valid virtual keys; high bit denotes down.
        .all(|&vk| unsafe { GetAsyncKeyState(vk.into()) } >= 0)
}

fn inject() -> bool {
    let key = |w_vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: w_vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let keys = [
        key(VK_CONTROL, 0),
        key(VK_V, 0),
        key(VK_V, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    // SAFETY: contiguous initialized INPUTs; on a partial insertion release only
    // keys we pressed. Never retry a possibly delivered V keydown.
    unsafe {
        let size = size_of::<INPUT>() as i32;
        match SendInput(4, keys.as_ptr(), size) {
            4 => return true,
            1 | 3 => {
                SendInput(1, &keys[3], size);
            }
            2 => {
                SendInput(2, &keys[2], size);
            }
            _ => {}
        }
    }
    false
}

pub(super) fn paste(target: Option<HWND>, expected: &FrontmostApp, sequence: u32) -> PasteOutcome {
    let manual = PasteOutcome::FallbackCopiedOnly {
        reason: "Copied — press Ctrl+V".into(),
    };
    let Some(hwnd) = target else { return manual };
    if sequence == 0
        || !verified(hwnd, expected)
        || session_locked() != Some(false)
        || !may_restore(hwnd)
    {
        return manual;
    }
    // SAFETY: restore only from our overlay, never force focus via input attach.
    unsafe {
        if GetForegroundWindow() != hwnd && SetForegroundWindow(hwnd) == 0 {
            return manual;
        }
    }
    let deadline = Instant::now() + Duration::from_millis(100);
    loop {
        // SAFETY: these queries do not dereference caller memory.
        if !may_restore(hwnd) || Instant::now() >= deadline {
            return manual;
        }
        if unsafe { GetForegroundWindow() } == hwnd && keys_released() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if verified(hwnd, expected)
        && session_locked() == Some(false)
        && unsafe { GetClipboardSequenceNumber() } == sequence
        && keys_released()
        && unsafe { GetForegroundWindow() } == hwnd
        && inject()
    {
        PasteOutcome::Pasted
    } else {
        manual
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::notifications::Window;

    #[test]
    fn native_window_identity_and_integrity_probes_agree_with_current_process() {
        let window = Window::new().unwrap();
        let id = std::process::id();
        let observed = app(window.0).unwrap();
        assert_eq!(observed.pid, id);
        assert_ne!(observed.process_start_time, 0);
        assert!(observed.app_id.ends_with(".exe"));
        let ours = process(id).unwrap();
        // SAFETY: GetCurrentProcess returns a pseudo-handle for this process.
        let own_level = integrity(unsafe { GetCurrentProcess() }).unwrap();
        assert_eq!(integrity(ours.0), Some(own_level));
        // Our own overlay must never be an eligible injection target.
        assert!(paste_target(&observed).is_none());
        assert!(matches!(
            paste(None, &observed, 123),
            PasteOutcome::FallbackCopiedOnly { .. }
        ));
    }
}
