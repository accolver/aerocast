use super::{
    foreground,
    notifications::{Window, epoch},
    session_locked,
};
use cast_platform::clipboard::{Policy, Watch, decode, png_bytes, windows as wire};
use cast_platform::{ClipboardCapture, ClipboardSensitivity, ClipboardTextPolicy, PlatformError};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HWND, SetLastError};
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, KillTimer, SetTimer, WM_CLIPBOARDUPDATE, WM_TIMER,
};
use windows_sys::core::w;
use zeroize::{Zeroize, Zeroizing};

struct Open;

impl Open {
    fn acquire(window: HWND) -> Option<Self> {
        // SAFETY: a null window is valid for read-only access.
        if unsafe { OpenClipboard(window) } == 0 {
            return None;
        }
        Some(Self)
    }

    fn bytes(
        &self,
        format: u32,
        cap: usize,
        live: &dyn Fn() -> bool,
    ) -> Option<Zeroizing<Vec<u8>>> {
        if !live() {
            return None;
        }
        // SAFETY: only request formats backed by HGLOBAL. GetClipboardData can
        // synchronously invoke a delayed renderer, so check liveness again before
        // touching any bytes. The clipboard owns the allocation throughout.
        unsafe {
            let handle = GetClipboardData(format);
            if handle.is_null() || !live() {
                return None;
            }
            let len = GlobalSize(handle);
            if len == 0 || len > cap || len > isize::MAX as usize {
                return None;
            }
            let ptr = GlobalLock(handle).cast::<u8>();
            if ptr.is_null() {
                return None;
            }
            let bytes = Zeroizing::new(std::slice::from_raw_parts(ptr, len).to_vec());
            GlobalUnlock(handle);
            Some(bytes)
        }
    }

    fn offer(&self, plain: bool, live: &dyn Fn() -> bool) -> Option<u32> {
        let mut png = None;
        let mut history = None;
        let mut id = 0;
        // SAFETY: formats are enumerated only while holding the clipboard open.
        // Fail closed on enumeration errors or unidentifiable custom markers.
        unsafe {
            for _ in 0..1024 {
                SetLastError(0);
                id = EnumClipboardFormats(id);
                if id == 0 {
                    if GetLastError() != 0 {
                        return None;
                    }
                    break;
                }
                if id < 0xc000 {
                    continue;
                }
                let mut name = [0; 256];
                let n = GetClipboardFormatNameW(id, name.as_mut_ptr(), name.len() as i32);
                if n <= 0 {
                    return None;
                }
                let name = String::from_utf16(&name[..n as usize]).ok()?;
                if name.eq_ignore_ascii_case("CanIncludeInClipboardHistory") {
                    history = Some(id);
                } else if !wire::allows_format(&name, plain, || None) {
                    return None;
                } else if name.eq_ignore_ascii_case("PNG") || name.eq_ignore_ascii_case("image/png")
                {
                    png = Some(id);
                }
            }
            if id != 0 {
                return None;
            }
            if let Some(flag) = history
                && !wire::allows_format("CanIncludeInClipboardHistory", plain, || {
                    let data = self.bytes(flag, 16, live)?;
                    Some(u32::from_le_bytes(data.get(..4)?.try_into().ok()?))
                })
            {
                return None;
            }
            if IsClipboardFormatAvailable(CF_HDROP.into()) != 0 {
                return (!plain).then_some(CF_HDROP.into());
            }
            if IsClipboardFormatAvailable(CF_UNICODETEXT.into()) != 0 {
                return Some(CF_UNICODETEXT.into());
            }
            if plain {
                return None;
            }
            png.or_else(|| {
                [CF_DIBV5, CF_DIB]
                    .into_iter()
                    .map(u32::from)
                    .find(|&id| IsClipboardFormatAvailable(id) != 0)
            })
        }
    }

    fn put(&self, format: u32, data: &[u8]) -> Result<(), PlatformError> {
        if format == 0 || data.is_empty() {
            return Err(failed());
        }
        // SAFETY: movable, zero-filled blocks are required by SetClipboardData.
        // Ownership transfers only on success; clear failed uploads before free.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len());
            if handle.is_null() {
                return Err(failed());
            }
            let ptr = GlobalLock(handle).cast::<u8>();
            if !ptr.is_null() {
                ptr.copy_from_nonoverlapping(data.as_ptr(), data.len());
                GlobalUnlock(handle);
                if !SetClipboardData(format, handle).is_null() {
                    return Ok(());
                }
                let ptr = GlobalLock(handle).cast::<u8>();
                if !ptr.is_null() {
                    std::slice::from_raw_parts_mut(ptr, data.len()).zeroize();
                    GlobalUnlock(handle);
                }
            }
            GlobalFree(handle);
        }
        Err(failed())
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: the acquiring thread closes exactly once.
        unsafe { CloseClipboard() };
    }
}

struct Snapshot {
    sequence: u32,
    owner: HWND,
    source: Option<String>,
}

impl Snapshot {
    fn new(policy: &Policy) -> Option<Self> {
        // SAFETY: snapshot both handles before any potentially blocking work or
        // retry. An Alt+Tab during contention must not substitute a new source.
        let (sequence, owner, front) = unsafe {
            (
                GetClipboardSequenceNumber(),
                GetClipboardOwner(),
                GetForegroundWindow(),
            )
        };
        let owner_id = if owner.is_null() {
            None
        } else {
            Some(foreground::app(owner)?.app_id)
        };
        let front_id = foreground::app(front).map(|a| a.app_id);
        if owner.is_null() && !front.is_null() && front_id.is_none() {
            // An inaccessible process or ambiguous UWP frame is not evidence
            // of an ownerless copy. It may be one of the excluded apps.
            return None;
        }
        if !wire::allows_source(policy, owner_id.as_deref(), front_id.as_deref()) {
            return None;
        }
        let item = Self {
            sequence,
            owner,
            source: owner_id.or(front_id),
        };
        item.current().then_some(item)
    }

    fn current(&self) -> bool {
        // SAFETY: these are observations, not dereferences of untrusted handles.
        unsafe {
            self.sequence != 0
                && GetClipboardSequenceNumber() == self.sequence
                && GetClipboardOwner() == self.owner
        }
    }

    fn read(
        &self,
        open: Open,
        cap: usize,
        plain: bool,
        allowed: &dyn Fn() -> bool,
    ) -> Option<Zeroizing<String>> {
        // The WTS probe itself can block. Check the epoch/deadline after it.
        let live = || session_locked() == Some(false) && allowed() && self.current();
        if !live() {
            return None;
        }
        let format = open.offer(plain, &live)?;
        let maximum = if format == u32::from(CF_UNICODETEXT) {
            cap.checked_add(1)?.checked_mul(2)?
        } else {
            cap
        };
        let data = open.bytes(format, maximum, &live)?;
        drop(open);
        if !live() {
            return None;
        }
        // Keep the clipboard open only for the bounded copy, never image decoding.
        let text = match format as u16 {
            CF_UNICODETEXT => wire::text(&data, cap)?,
            CF_HDROP => wire::files(&data, cap)?,
            CF_DIB | CF_DIBV5 => Zeroizing::new(wire::decode_dib(&data, cap)?),
            _ => Zeroizing::new(decode("image/png", &data, cap)?),
        };
        (session_locked() == Some(false) && allowed()).then_some(text)
    }
}

pub(super) fn watch(watch: &dyn Watch) {
    loop {
        if let Some(policy) = watch.policy()
            && listen(watch, &policy).is_none()
        {
            watch.status("Windows clipboard listener unavailable");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn listen(watch: &dyn Watch, policy: &Policy) -> Option<()> {
    const POLICY: usize = 1;
    const RETRY: usize = 2;
    const BACKOFF: [u32; 4] = [25, 50, 100, 200];
    let current = || {
        watch
            .policy()
            .is_some_and(|p| (p.epoch, p.revision) == (policy.epoch, policy.revision))
    };
    let window = Window::new()?;
    // SAFETY: the listener and both timers belong to this private top-level
    // window. A fresh baseline skips anything copied before opt-in or unlock.
    unsafe {
        if SetTimer(window.0, POLICY, 250, None) == 0 || AddClipboardFormatListener(window.0) == 0 {
            return None;
        }
        watch.status("Windows clipboard listener active");
        let mut seen = GetClipboardSequenceNumber();
        let mut pending = None;
        let mut retry = 0;
        while current() {
            let Some(msg) = window.message() else { break };
            if !current() {
                break;
            }
            match (msg.message, msg.wParam) {
                (WM_CLIPBOARDUPDATE, _) => {
                    let sequence = GetClipboardSequenceNumber();
                    if sequence == seen {
                        continue;
                    }
                    KillTimer(window.0, RETRY);
                    pending = Snapshot::new(policy);
                    seen = pending.as_ref().map_or(sequence, |s| s.sequence);
                    retry = 0;
                }
                (WM_TIMER, RETRY) => {
                    KillTimer(window.0, RETRY);
                }
                (WM_TIMER, POLICY) => continue,
                _ => {
                    DispatchMessageW(&msg);
                    continue;
                }
            }
            let Some(item) = pending.take().filter(Snapshot::current) else {
                continue;
            };
            if let Some(open) = Open::acquire(null_mut()) {
                if let Some(text) = item.read(open, policy.cap, false, &current) {
                    watch.submit(policy, item.source, text);
                }
            } else if let Some(&delay) = BACKOFF.get(retry)
                && SetTimer(window.0, RETRY, delay, None) != 0
            {
                pending = Some(item);
                retry += 1;
            }
        }
        RemoveClipboardFormatListener(window.0);
    }
    Some(())
}

pub(super) fn filtered_text(request: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
    // A delayed renderer can block GetClipboardData past the caller's deadline.
    // Bound both caller latency and the number of outstanding native reads.
    static READING: AtomicBool = AtomicBool::new(false);
    struct InFlight;
    impl Drop for InFlight {
        fn drop(&mut self) {
            READING.store(false, Ordering::Release);
        }
    }
    if !request.live() || READING.swap(true, Ordering::AcqRel) {
        return None;
    }
    let guard = InFlight;
    let policy = Policy {
        epoch: 0,
        revision: 0,
        auto_ocr: false,
        unknown: false,
        excluded: request.excluded_apps.clone(),
        cap: request.max_bytes,
    };
    let deadline = request.deadline;
    let cancelled = request.cancelled.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _guard = guard;
            let live = || !cancelled() && Instant::now() < deadline;
            let item = Snapshot::new(&policy)?;
            let open = Open::acquire(null_mut())?;
            let text = item.read(open, policy.cap, true, &live)?;
            tx.send((item.source, text)).ok()
        })
        .ok()?;
    let (source_app_id, mut text) = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()?;
    if !request.live() || Instant::now() >= deadline {
        return None;
    }
    Some(ClipboardCapture {
        source_app_id,
        text: std::mem::take(&mut text),
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    })
}

fn failed() -> PlatformError {
    PlatformError::Failed("Windows clipboard unavailable".into())
}

pub(super) fn write(text: &str, concealed: bool, nonce: [u8; 16]) -> Result<u32, PlatformError> {
    let initial_epoch = epoch();
    if session_locked() != Some(false) {
        return Err(failed());
    }
    let png = png_bytes(text);
    let (primary, payload) = if let Some(bytes) = &png {
        // SAFETY: w! supplies a static terminated name.
        let format = unsafe { RegisterClipboardFormatW(w!("PNG")) };
        if format == 0 {
            return Err(failed());
        }
        (format, wire::dib_from_png(bytes).ok_or_else(failed)?)
    } else {
        if text.contains('\0') {
            return Err(PlatformError::Failed("Invalid clipboard text".into()));
        }
        let bytes = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        (CF_UNICODETEXT.into(), Zeroizing::new(bytes))
    };
    let window = Window::new().ok_or_else(failed)?;
    let open = (0..5)
        .find_map(|attempt| {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
            Open::acquire(window.0)
        })
        .ok_or_else(failed)?;
    if session_locked() != Some(false) || initial_epoch != epoch() {
        return Err(failed());
    }
    // SAFETY: this thread opened the clipboard with a real owner HWND. Install
    // every required marker before exposing bytes, including on failure paths.
    unsafe {
        if EmptyClipboard() == 0 {
            return Err(failed());
        }
        if concealed {
            for name in [
                w!("ExcludeClipboardContentFromMonitorProcessing"),
                w!("CanIncludeInClipboardHistory"),
                w!("CanUploadToCloudClipboard"),
            ] {
                open.put(RegisterClipboardFormatW(name), &[0; 4])?;
            }
        }
        open.put(
            RegisterClipboardFormatW(w!("io.aerocast.self-echo")),
            &nonce,
        )?;
        // EmptyClipboard may have blocked while notifying the previous owner.
        if session_locked() != Some(false) || initial_epoch != epoch() {
            return Err(failed());
        }
        if let Some(bytes) = png {
            open.put(primary, &bytes)?;
            open.put(CF_DIB.into(), &payload)?;
        } else {
            open.put(primary, &payload)?;
        }
        Ok(GetClipboardSequenceNumber())
    }
}
