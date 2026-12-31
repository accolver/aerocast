use std::time::Duration;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Sessions;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows_future::{AsyncStatus, IAsyncOperation};

// The widget worker supplies a shared deadline and a lock/session cancellation
// predicate. Never block its next update behind an unresponsive player.
fn wait<T: windows::core::RuntimeType + 'static>(
    op: IAsyncOperation<T>,
    cancelled: &dyn Fn() -> bool,
) -> Option<T> {
    while op.Status().ok()? == AsyncStatus::Started {
        if cancelled() {
            let _ = op.Cancel();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    op.GetResults().ok()
}

pub(super) fn track(cancelled: &dyn Fn() -> bool) -> Option<(String, String)> {
    // SAFETY: enter WinRT on this background worker, release every borrowed
    // object before balancing this successful initialization on the same thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let result = (|| {
        let sessions = wait(Sessions::RequestAsync().ok()?, cancelled)?;
        let player = sessions.GetCurrentSession().ok()?;
        let info = wait(player.TryGetMediaPropertiesAsync().ok()?, cancelled)?;
        let clean = |s: String| {
            s.trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect::<String>()
        };
        let title = clean(info.Title().ok()?.to_string_lossy());
        let artist = clean(info.Artist().unwrap_or_default().to_string_lossy());
        (!title.is_empty()).then_some((title, artist))
    })();
    // SAFETY: paired with the successful initialization above.
    unsafe { RoUninitialize() };
    result
}
