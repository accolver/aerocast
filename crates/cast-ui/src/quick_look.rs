use super::*;
use gpui::{AnyElement, NativeView};
use objc2::{MainThreadOnly, rc::Retained, runtime::ProtocolObject};
use objc2_foundation::{MainThreadMarker, NSRect, NSString, NSURL};
use objc2_quick_look_ui::QLPreviewView;
use std::ptr::NonNull;

gpui::actions!(file_preview, [ClosePreview]);

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([gpui::KeyBinding::new(
        "escape",
        ClosePreview,
        Some("QuickLook"),
    )]);
}

pub(super) struct Document {
    view: Retained<QLPreviewView>,
    native: NativeView,
}

impl Document {
    pub fn new(path: &str, window: &mut Window, cx: &mut App) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(path), false);
        // SAFETY: the newly allocated NSView is unattached and retained on
        // the main thread. GPUI owns its placement and NSURL is a QLPreviewItem.
        unsafe {
            let view = QLPreviewView::initWithFrame(QLPreviewView::alloc(mtm), NSRect::default())?;
            let native = NativeView::new(NonNull::from(&*view).cast(), window, cx).ok()?;
            native.reserve_action::<ClosePreview>();
            view.setShouldCloseWithWindow(false);
            view.setAutostarts(false);
            view.setPreviewItem(Some(ProtocolObject::from_ref(&*url)));
            Some(Self { view, native })
        }
    }

    pub fn render(&self, theme: &theme::Theme, cx: &mut Context<LauncherView>) -> AnyElement {
        self.native.set_background(rgb(theme.panel), cx);
        div()
            .flex_1()
            .min_h_0()
            .key_context("QuickLook")
            .on_action(cx.listener(|view, _: &ClosePreview, _, _| {
                if let Some(session_id) = view.snapshot.session_id {
                    view.mailbox.emit(UiIntent::Escape { session_id });
                }
            }))
            .child(self.native.clone())
            .into_any_element()
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: this main-thread view opted out of auto-close above.
        unsafe { self.view.close() };
    }
}

#[derive(Default)]
pub(super) struct Resize {
    original: Option<NSRect>,
    expanding: bool,
    transition: Option<(Instant, NSRect, NSRect)>,
    pending: Option<gpui::Task<()>>,
}

impl Resize {
    pub fn active(&self) -> bool {
        self.original.is_some()
    }

    pub fn expanding(&self) -> bool {
        self.expanding
    }

    pub fn restore(&mut self, window: &Window) {
        self.pending = None;
        if let Some(frame) = self.original {
            mac_display::with_panel(window, |panel| panel.setFrame_display(frame, false));
        }
        *self = Self::default();
    }

    pub fn update(
        &mut self,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) -> bool {
        if preview == self.expanding && self.transition.is_none() {
            return preview;
        }
        mac_display::with_panel(window, |panel| {
            if preview != self.expanding {
                let current = panel.frame();
                let mut target = *self.original.get_or_insert(current);
                if preview {
                    let Some(screen) = panel.screen() else { return };
                    let bounds = screen.visibleFrame();
                    let width = (bounds.size.width * 0.88)
                        .min(1120.)
                        .max(current.size.width);
                    let height = (bounds.size.height * 0.91)
                        .min(960.)
                        .max(current.size.height);
                    target.size.width = width.min(bounds.size.width);
                    target.size.height = height.min(bounds.size.height);
                    target.origin.x =
                        bounds.origin.x + (bounds.size.width - target.size.width) / 2.;
                    target.origin.y =
                        bounds.origin.y + (bounds.size.height - target.size.height) / 2.;
                }
                self.transition = Some((Instant::now(), current, target));
                self.expanding = preview;
            }
            let Some((start, from, to)) = self.transition else {
                return;
            };
            let t = if cx.reduce_motion() {
                1.
            } else {
                (start.elapsed().as_secs_f64() / 0.22).min(1.)
            };
            let ease = 1. - (1. - t).powi(3);
            let lerp = |a: f64, b: f64| (a + (b - a) * ease).round();
            let mut frame = to;
            if t < 1. {
                frame.origin.x = lerp(from.origin.x, to.origin.x);
                frame.origin.y = lerp(from.origin.y, to.origin.y);
                frame.size.width = lerp(from.size.width, to.size.width);
                frame.size.height = lerp(from.size.height, to.size.height);
            } else {
                self.transition = None;
                if !preview {
                    self.original = None;
                }
            }
            // AppKit can synchronously dispatch resize events. Leave GPUI's
            // render callback before changing the frame, just as Window::resize does.
            self.pending = Some(cx.foreground_executor().spawn(async move {
                panel.setFrame_display(frame, true);
            }));
        });
        if self.transition.is_some() {
            let entity = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = entity.update(cx, |_, cx| cx.notify());
            });
        }
        preview || self.transition.is_some()
    }
}
