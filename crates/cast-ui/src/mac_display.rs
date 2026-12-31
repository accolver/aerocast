use super::{OVERLAY_TOP_FRACTION, UiMailbox};
use cast_config::LauncherDisplay;
use objc2_app_kit::{NSEvent, NSScreen, NSView, NSWindowCollectionBehavior as Behavior};
use objc2_foundation::{MainThreadMarker, NSPoint};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) fn with_panel(
    window: &gpui::Window,
    f: impl FnOnce(objc2::rc::Retained<objc2_app_kit::NSWindow>),
) {
    let Some(_) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    // SAFETY: GPUI owns the NSView throughout this main-thread callback.
    let view = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    if let Some(panel) = view.window() {
        f(panel);
    }
}

pub(super) fn hide_launcher(window: &gpui::Window) {
    with_panel(window, |panel| panel.orderOut(None));
}

pub(super) fn place_widgets(window: &gpui::Window) {
    with_panel(window, |panel| {
        // Keep the panel behind ordinary applications without making it key.
        panel.setLevel(-1);
        panel.setCollectionBehavior(
            Behavior::CanJoinAllSpaces | Behavior::Stationary | Behavior::IgnoresCycle,
        );
        panel.orderFrontRegardless();
    });
}

impl UiMailbox {
    pub fn set_launcher_display(&self, display: LauncherDisplay) {
        self.latest.lock().unwrap().launcher_display = display;
    }

    pub(super) fn place_launcher(&self, window: &gpui::Window) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        // SAFETY: the borrowed GPUI handle keeps its NSView alive on the main thread.
        let view = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        let Some(panel) = view.window() else { return };
        // GPUI popups join every Space. AppKit makes these two flags mutually exclusive.
        panel.setCollectionBehavior(
            (panel.collectionBehavior() & !Behavior::CanJoinAllSpaces)
                | Behavior::MoveToActiveSpace
                | Behavior::FullScreenAuxiliary,
        );
        let screens = NSScreen::screens(mtm);
        let display = self.latest.lock().unwrap().launcher_display;
        let selected = match display {
            LauncherDisplay::Primary => None,
            LauncherDisplay::Pointer => {
                let p = NSEvent::mouseLocation();
                screens.iter().find(|screen| {
                    let r = screen.frame();
                    p.x >= r.origin.x
                        && p.x < r.origin.x + r.size.width
                        && p.y >= r.origin.y
                        && p.y < r.origin.y + r.size.height
                })
            }
        };
        // Screen zero owns the primary menu bar. Resolve anew on each show after hot-plug.
        let Some(screen) = selected.or_else(|| screens.firstObject()) else {
            return;
        };
        let visible = screen.visibleFrame();
        let size = panel.frame().size;
        let offset = (visible.size.height * f64::from(OVERLAY_TOP_FRACTION))
            .min((visible.size.height - size.height).max(0.0));
        panel.setFrameTopLeftPoint(NSPoint::new(
            visible.origin.x + (visible.size.width - size.width).max(0.0) / 2.0,
            visible.origin.y + visible.size.height - offset,
        ));
    }
}
