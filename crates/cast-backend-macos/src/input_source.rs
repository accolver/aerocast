//! Temporarily select the user's most recent ASCII-capable keyboard via macOS TIS.
//! All calls run on the AppKit thread. Never reassert a layout during typing.

trait Keyboard {
    type Source: PartialEq;
    fn current(&self) -> Option<Self::Source>;
    fn ascii(&self) -> Option<Self::Source>;
    fn select(&self, source: &Self::Source) -> bool;
}

struct Switch<K: Keyboard> {
    keyboard: K,
    active: bool,
    restore: Option<(K::Source, K::Source)>,
}

impl<K: Keyboard> Switch<K> {
    fn update(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        if active {
            if let Some(previous) = self.keyboard.current()
                && let Some(target) = self.keyboard.ascii()
                && previous != target
                && self.keyboard.select(&target)
            {
                self.restore = Some((previous, target));
            }
        } else if let Some((previous, target)) = self.restore.take()
            && self.keyboard.current() == Some(target)
        {
            // Keep any manual change made while the launcher was open.
            self.keyboard.select(&previous);
        }
    }
}

impl<K: Keyboard> Drop for Switch<K> {
    fn drop(&mut self) {
        self.update(false);
    }
}

#[cfg(target_os = "macos")]
pub use native::Session;

#[cfg(target_os = "macos")]
mod native {
    use super::{Keyboard, Switch};
    use core_foundation::base::{CFType, CFTypeRef, TCFType};
    use objc2_foundation::MainThreadMarker;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn TISCopyCurrentKeyboardInputSource() -> CFTypeRef;
        fn TISCopyCurrentASCIICapableKeyboardInputSource() -> CFTypeRef;
        fn TISSelectInputSource(source: CFTypeRef) -> i32;
    }

    struct MacKeyboard(MainThreadMarker);

    impl MacKeyboard {
        fn copy(&self, get: unsafe extern "C" fn() -> CFTypeRef) -> Option<CFType> {
            // SAFETY: only TIS Copy functions below are passed, on the main thread.
            // Their non-null results are retained CF objects owned by the caller.
            let raw = unsafe { get() };
            (!raw.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(raw) })
        }
    }

    impl Keyboard for MacKeyboard {
        type Source = CFType;
        fn current(&self) -> Option<CFType> {
            self.copy(TISCopyCurrentKeyboardInputSource)
        }
        fn ascii(&self) -> Option<CFType> {
            self.copy(TISCopyCurrentASCIICapableKeyboardInputSource)
        }
        fn select(&self, source: &CFType) -> bool {
            // SAFETY: the private switch retains a TIS source across this call.
            unsafe { TISSelectInputSource(source.as_CFTypeRef()) == 0 }
        }
    }

    pub struct Session(Option<Switch<MacKeyboard>>);

    impl Session {
        pub fn new(active: bool) -> Self {
            let mut session = Self(MainThreadMarker::new().map(|marker| Switch {
                keyboard: MacKeyboard(marker),
                active: false,
                restore: None,
            }));
            session.update(active);
            session
        }

        pub fn update(&mut self, active: bool) {
            if let Some(switch) = &mut self.0 {
                switch.update(active);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Fake {
        source: Cell<u8>,
        writes: Cell<usize>,
        fails: Cell<bool>,
    }

    impl Keyboard for &Fake {
        type Source = u8;
        fn current(&self) -> Option<u8> {
            Some(self.source.get())
        }
        fn ascii(&self) -> Option<u8> {
            Some(1)
        }
        fn select(&self, source: &u8) -> bool {
            self.writes.set(self.writes.get() + 1);
            if self.fails.get() {
                return false;
            }
            self.source.set(*source);
            true
        }
    }

    #[test]
    fn restores_once_and_respects_manual_changes_and_failures() {
        let keyboard = Fake {
            source: Cell::new(0),
            writes: Cell::new(0),
            fails: Cell::new(false),
        };
        let mut switch = Switch {
            keyboard: &keyboard,
            active: false,
            restore: None,
        };
        switch.update(true);
        assert_eq!(keyboard.source.get(), 1);
        switch.update(false);
        switch.update(false);
        assert_eq!(keyboard.source.get(), 0);
        assert_eq!(keyboard.writes.get(), 2);
        switch.update(true);
        keyboard.source.set(2);
        switch.update(true);
        switch.update(false);
        assert_eq!(keyboard.source.get(), 2);
        keyboard.fails.set(true);
        switch.update(true);
        keyboard.source.set(1);
        keyboard.fails.set(false);
        switch.update(false);
        switch.update(true);
        switch.update(false);
        assert_eq!(keyboard.writes.get(), 4);
        keyboard.source.set(3);
        switch.update(true);
        drop(switch);
        assert_eq!(keyboard.source.get(), 3);
    }
}
