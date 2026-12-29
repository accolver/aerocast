//! macOS WindowServer background blur via `CGSSetWindowBackgroundBlurRadius`.
//!
//! GPUI's `WindowBackgroundAppearance::Blurred` attaches an `NSVisualEffectView`
//! with `UnderWindowBackground`, which renders a heavy near-opaque dark gray
//! material on macOS 27 even at 40% theme opacity. Using `Transparent` plus
//! WindowServer blur preserves true translucency with clean frosted blur.

use crate::theme::Theme;
use gpui::{Window, WindowBackgroundAppearance};
use objc2::MainThreadMarker;
use objc2_app_kit::NSView;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::OnceLock;

const GLASS_BLUR_RADIUS: i32 = 20;
const MAX_NOT_READY_RETRIES: u8 = 5;

struct CgsBlurFns {
    main_connection_id: unsafe extern "C" fn() -> libc::c_int,
    set_blur_radius: unsafe extern "C" fn(libc::c_int, libc::c_uint, libc::c_int) -> libc::c_int,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MacBlurState {
    #[default]
    Unapplied,
    Retrying(u8),
    Applied(i32),
    Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlurStep {
    /// No CGS call needed this frame.
    Noop,
    /// Apply CGS blur with this radius.
    Apply(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApplyOutcome {
    Done,
    RetryNextFrame,
    FallbackToAppKitBlur,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BlurError {
    /// Window has not yet been assigned a positive WindowServer ID; retry on next frame.
    NotReady,
    /// Dynamic symbol or WindowServer call failed; caller falls back to AppKit blur.
    Failed(String),
}

impl MacBlurState {
    pub(crate) fn invalidate(&mut self) {
        if *self != Self::Fallback {
            *self = Self::Unapplied;
        }
    }

    pub(crate) fn effective_background(
        self,
        theme: &Theme,
        cgs_available: bool,
    ) -> WindowBackgroundAppearance {
        if theme.glass && theme.opacity < 100 {
            if cgs_available && self != Self::Fallback {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Blurred
            }
        } else if theme.opacity < 100 {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }

    pub(crate) fn next_step(self, target_radius: i32) -> BlurStep {
        match self {
            Self::Fallback => BlurStep::Noop,
            Self::Applied(r) if r == target_radius => BlurStep::Noop,
            _ => BlurStep::Apply(target_radius),
        }
    }

    pub(crate) fn record_result(
        &mut self,
        target_radius: i32,
        result: Result<(), BlurError>,
    ) -> ApplyOutcome {
        match result {
            Ok(()) => {
                *self = Self::Applied(target_radius);
                ApplyOutcome::Done
            }
            Err(BlurError::NotReady) => {
                let attempts = match *self {
                    Self::Retrying(n) => n.saturating_add(1),
                    _ => 1,
                };
                if attempts < MAX_NOT_READY_RETRIES {
                    *self = Self::Retrying(attempts);
                    ApplyOutcome::RetryNextFrame
                } else {
                    *self = Self::Fallback;
                    if target_radius > 0 {
                        ApplyOutcome::FallbackToAppKitBlur
                    } else {
                        ApplyOutcome::Done
                    }
                }
            }
            Err(BlurError::Failed(_)) => {
                *self = Self::Fallback;
                if target_radius > 0 {
                    ApplyOutcome::FallbackToAppKitBlur
                } else {
                    ApplyOutcome::Done
                }
            }
        }
    }
}

fn resolve() -> Option<&'static CgsBlurFns> {
    static FNS: OnceLock<Option<CgsBlurFns>> = OnceLock::new();
    FNS.get_or_init(|| unsafe {
        let cid_ptr = libc::dlsym(libc::RTLD_DEFAULT, c"CGSMainConnectionID".as_ptr());
        let blur_ptr = libc::dlsym(
            libc::RTLD_DEFAULT,
            c"CGSSetWindowBackgroundBlurRadius".as_ptr(),
        );
        if cid_ptr.is_null() || blur_ptr.is_null() {
            return None;
        }
        Some(CgsBlurFns {
            main_connection_id: std::mem::transmute::<
                *mut libc::c_void,
                unsafe extern "C" fn() -> libc::c_int,
            >(cid_ptr),
            set_blur_radius: std::mem::transmute::<
                *mut libc::c_void,
                unsafe extern "C" fn(libc::c_int, libc::c_uint, libc::c_int) -> libc::c_int,
            >(blur_ptr),
        })
    })
    .as_ref()
}

pub(crate) fn is_available() -> bool {
    resolve().is_some()
}

pub(crate) fn target_radius(glass: bool, opacity: u8) -> i32 {
    if glass && opacity < 100 {
        GLASS_BLUR_RADIUS
    } else {
        0
    }
}

pub(crate) fn effective_background(theme: &Theme, state: MacBlurState) -> WindowBackgroundAppearance {
    state.effective_background(theme, is_available())
}

pub(crate) fn apply(window: &Window, radius: i32) -> Result<(), BlurError> {
    let fns = resolve().ok_or_else(|| BlurError::Failed("CGS blur symbols unavailable".into()))?;
    if MainThreadMarker::new().is_none() {
        return Err(BlurError::Failed("must run on macOS main thread".into()));
    }
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| BlurError::Failed(format!("window_handle: {e}")))?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return Err(BlurError::Failed("expected AppKit window handle".into()));
    };
    let ns_view_ptr = appkit.ns_view.as_ptr().cast::<NSView>();
    let window_number = objc2::exception::catch(std::panic::AssertUnwindSafe(|| unsafe {
        let view = &*ns_view_ptr;
        view.window().map(|w| w.windowNumber())
    }))
    .map_err(|_| BlurError::Failed("AppKit exception reading windowNumber".into()))?;

    let Some(num) = window_number else {
        return Err(BlurError::NotReady);
    };
    if num <= 0 {
        return Err(BlurError::NotReady);
    }
    let wid = u32::try_from(num)
        .map_err(|_| BlurError::Failed(format!("windowNumber {num} out of CGWindowID range")))?;

    let cid = unsafe { (fns.main_connection_id)() };
    if cid == 0 {
        return Err(BlurError::Failed("CGSMainConnectionID returned 0".into()));
    }
    let status = unsafe { (fns.set_blur_radius)(cid, wid, radius) };
    if status != 0 {
        return Err(BlurError::Failed(format!(
            "CGSSetWindowBackgroundBlurRadius({wid}, {radius}) returned {status}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn blur_state_machine_handles_fallback_retries_and_invalidation_without_oscillating() {
        let glass_40 = Theme::resolve(
            "tokyo-night",
            Some(&BTreeMap::from([
                ("glass".into(), "on".into()),
                ("opacity".into(), "40".into()),
            ])),
        );
        let glass_100 = Theme::resolve(
            "tokyo-night",
            Some(&BTreeMap::from([
                ("glass".into(), "on".into()),
                ("opacity".into(), "100".into()),
            ])),
        );

        assert_eq!(target_radius(true, 40), GLASS_BLUR_RADIUS);
        assert_eq!(target_radius(true, 100), 0);
        assert_eq!(target_radius(false, 40), 0);

        // Normal CGS path: Transparent + CGS blur radius 20, no-op on steady frames.
        let mut state = MacBlurState::Unapplied;
        assert_eq!(
            state.effective_background(&glass_40, true),
            WindowBackgroundAppearance::Transparent
        );
        assert_eq!(
            state.effective_background(&glass_100, true),
            WindowBackgroundAppearance::Opaque
        );
        assert_eq!(state.next_step(20), BlurStep::Apply(20));
        assert_eq!(state.record_result(20, Ok(())), ApplyOutcome::Done);
        assert_eq!(state.next_step(20), BlurStep::Noop);

        // Hide/show invalidation re-applies blur cleanly.
        state.invalidate();
        assert_eq!(state.next_step(20), BlurStep::Apply(20));

        // Failure transitions to sticky Fallback with Blurred appearance and zero oscillation.
        assert_eq!(
            state.record_result(20, Err(BlurError::Failed("CGError".into()))),
            ApplyOutcome::FallbackToAppKitBlur
        );
        assert_eq!(state, MacBlurState::Fallback);
        assert_eq!(
            state.effective_background(&glass_40, true),
            WindowBackgroundAppearance::Blurred
        );
        assert_eq!(state.next_step(20), BlurStep::Noop);
        state.invalidate();
        assert_eq!(state, MacBlurState::Fallback);
        assert_eq!(state.next_step(20), BlurStep::Noop);

        // Bounded NotReady retries cap out and fall back instead of spinning forever.
        let mut retrying = MacBlurState::Unapplied;
        for _ in 1..MAX_NOT_READY_RETRIES {
            assert_eq!(
                retrying.record_result(20, Err(BlurError::NotReady)),
                ApplyOutcome::RetryNextFrame
            );
        }
        assert_eq!(
            retrying.record_result(20, Err(BlurError::NotReady)),
            ApplyOutcome::FallbackToAppKitBlur
        );
        assert_eq!(retrying, MacBlurState::Fallback);
    }
}
