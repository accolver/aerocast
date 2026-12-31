//! Thread-owned Windows hotkeys. The native loop only handles chords and IDs.
use cast_platform::hotkey::{canonical, is_double_tap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Key {
    modifiers: u32,
    vk: u32,
}

impl Key {
    fn parse(spec: &str) -> Result<(Self, String), String> {
        let chord = canonical(spec)?;
        if is_double_tap(&chord) {
            return Err(format!("{spec}: Windows requires a non-modifier key"));
        }
        let mut parts = chord.rsplit('-');
        // These virtual-key codes match ASCII for A-Z, 0-9, space, return and tab.
        let vk = match parts.next() {
            Some("space") => b' ',
            Some("enter") => b'\r',
            Some("tab") => b'\t',
            Some(s) if s.len() == 1 => s.as_bytes()[0].to_ascii_uppercase(),
            _ => return Err(format!("Unsupported Windows key in '{spec}'")),
        };
        let mut modifiers = 0;
        for part in parts {
            // Win32 HOT_KEY_MODIFIERS, without the registration-only MOD_NOREPEAT.
            modifiers |= match part {
                "alt" => 1,
                "ctrl" => 2,
                "shift" => 4,
                "mod" => 8,
                _ => return Err(format!("Unsupported Windows modifier in '{spec}'")),
            };
        }
        Ok((
            Self {
                modifiers,
                vk: vk.into(),
            },
            chord,
        ))
    }

    // Deterministic, collision-free IDs below the application limit (0xbfff).
    fn id(self) -> i32 {
        ((self.modifiers << 8) | self.vk) as i32
    }
}

#[cfg(windows)]
pub use native::Hotkeys;

#[cfg(windows)]
mod native {
    use super::*;
    use cast_platform::hotkey::Registrar;
    use std::collections::BTreeMap;
    use std::io;
    use std::ptr::null_mut;
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, JoinHandle};
    use windows_sys::Win32::{
        Foundation::ERROR_HOTKEY_ALREADY_REGISTERED,
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey},
            WindowsAndMessaging::{
                GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
                WM_QUIT,
            },
        },
    };

    const RELOAD: u32 = WM_APP + 1;

    fn register(key: Key) -> Result<(), String> {
        // SAFETY: null HWND associates the hotkey with this message-loop thread.
        if unsafe { RegisterHotKey(null_mut(), key.id(), key.modifiers | MOD_NOREPEAT, key.vk) }
            != 0
        {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_HOTKEY_ALREADY_REGISTERED as i32) {
            Err("shortcut already registered by Windows or another app".into())
        } else {
            Err(format!("RegisterHotKey failed: {error}"))
        }
    }

    fn unregister(id: i32) -> Result<(), String> {
        // SAFETY: called on the registering thread with an ID from its registry.
        if unsafe { UnregisterHotKey(null_mut(), id) } == 0 {
            Err(io::Error::last_os_error().to_string())
        } else {
            Ok(())
        }
    }

    #[derive(Default)]
    struct Registry(BTreeMap<i32, String>);

    impl Registrar for Registry {
        fn register(&mut self, chord: &str) -> Result<(), String> {
            let (key, chord) = Key::parse(chord)?;
            register(key)?;
            self.0.insert(key.id(), chord);
            Ok(())
        }

        fn unregister(&mut self, chord: &str) -> Result<(), String> {
            let id = Key::parse(chord)?.0.id();
            self.0.remove(&id);
            unregister(id)
        }
    }

    type Update = Box<dyn FnOnce(&mut dyn Registrar) + Send>;

    pub struct Hotkeys {
        id: u32,
        pending: Arc<Mutex<Option<Update>>>,
        worker: Option<JoinHandle<()>>,
    }

    impl Hotkeys {
        /// Callbacks run on the message thread and should enqueue work without waiting.
        pub fn start(
            press: impl Fn(&str) + Send + 'static,
            failed: impl Fn(io::Error) + Send + 'static,
        ) -> io::Result<Self> {
            let (ready, rx) = mpsc::sync_channel(1);
            let pending = Arc::new(Mutex::new(None::<Update>));
            let updates = pending.clone();
            let worker = thread::Builder::new()
                .name("windows-hotkeys".into())
                .spawn(move || {
                    let mut msg = MSG::default();
                    // SAFETY: create this thread's queue before publishing the thread ID.
                    let id = unsafe {
                        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                        GetCurrentThreadId()
                    };
                    if ready.send(id).is_err() {
                        return;
                    }
                    let mut registry = Registry::default();
                    loop {
                        // SAFETY: msg is writable and this thread owns the queue; no HWND is needed.
                        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
                            -1 => {
                                failed(io::Error::last_os_error());
                                break;
                            }
                            0 => break,
                            _ => {}
                        }
                        match msg.message {
                            RELOAD => {
                                let update = updates.lock().unwrap().take();
                                if let Some(update) = update {
                                    update(&mut registry);
                                }
                            }
                            WM_HOTKEY => {
                                if let Ok(id) = i32::try_from(msg.wParam)
                                    && let Some(chord) = registry.0.get(&id)
                                {
                                    press(chord);
                                }
                            }
                            _ => {}
                        }
                    }
                    for id in registry.0.into_keys() {
                        let _ = unregister(id);
                    }
                })?;
            let id = rx.recv().map_err(io::Error::other)?;
            Ok(Self {
                id,
                pending,
                worker: Some(worker),
            })
        }

        pub fn replace(
            &self,
            update: impl FnOnce(&mut dyn Registrar) + Send + 'static,
        ) -> io::Result<()> {
            *self.pending.lock().unwrap() = Some(Box::new(update));
            self.post(RELOAD)
        }

        fn post(&self, message: u32) -> io::Result<()> {
            if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
                return Err(io::Error::other("Windows hotkey thread stopped"));
            }
            // SAFETY: no cross-thread pointers. The message only wakes the queue.
            if unsafe { PostThreadMessageW(self.id, message, 0, 0) } == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    }

    impl Drop for Hotkeys {
        fn drop(&mut self) {
            if self.post(WM_QUIT).is_ok()
                && let Some(worker) = self.worker.take()
            {
                let _ = worker.join();
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn native_delivery_conflict_and_shutdown() {
        use std::time::Duration;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_SHIFT, VK_8, VK_9,
        };

        let (tx, rx) = mpsc::channel();
        let (press, presses) = mpsc::channel();
        let start = || {
            let press = press.clone();
            Hotkeys::start(
                move |key| press.send(key.to_owned()).unwrap(),
                |error| panic!("message loop stopped: {error}"),
            )
            .unwrap()
        };
        let timeout = Duration::from_secs(3);
        let register = |worker: &Hotkeys| {
            let tx = tx.clone();
            worker
                .replace(move |registry| {
                    let results = ["meh-9", "meh-8"].map(|key| registry.register(key));
                    tx.send(results).unwrap();
                })
                .unwrap();
            rx.recv_timeout(timeout).unwrap()
        };
        let first = start();
        let second = start();
        let initial = register(&first);
        assert_eq!(initial, [Ok(()), Ok(())]);
        // Post virtual keys directly, independent of the desktop's keyboard layout.
        // `meh` is config shorthand; callbacks carry the canonical chord.
        for (vk, chord) in [(VK_9, "ctrl-alt-shift-9"), (VK_8, "ctrl-alt-shift-8")] {
            let key = Key {
                modifiers: MOD_CONTROL | MOD_ALT | MOD_SHIFT,
                vk: vk.into(),
            };
            let data = ((key.vk << 16) | key.modifiers) as isize;
            // SAFETY: exercise only this test's queue, without injecting keyboard input.
            let sent = unsafe { PostThreadMessageW(first.id, WM_HOTKEY, key.id() as usize, data) };
            assert_ne!(sent, 0);
            assert_eq!(presses.recv_timeout(timeout).unwrap(), chord);
        }
        for result in register(&second) {
            let error = result.unwrap_err();
            assert!(error.contains("already registered"), "{error}");
        }
        first
            .replace(|registry| registry.unregister("meh-8").unwrap())
            .unwrap();
        drop(first);
        assert_eq!(register(&second), [Ok(()), Ok(())]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_key_codes_cover_the_shared_chord_syntax() {
        for (spec, modifiers, vk) in [
            ("Alt+Space", 1, 0x20),
            ("ctrl-return", 2, 0x0d),
            ("super-tab", 8, 0x09),
            ("hyper-k", 15, 0x4b),
            ("Meh+9", 7, 0x39),
            ("Shift+Command+V", 12, 0x56),
        ] {
            let key = Key::parse(spec).unwrap().0;
            assert_eq!(key, Key { modifiers, vk });
            assert_eq!(key.id(), ((modifiers << 8) | vk) as i32);
        }
        assert!(
            Key::parse("Double+Shift")
                .unwrap_err()
                .contains("non-modifier")
        );
        assert!(Key::parse("alt-f12").is_err());
    }
}
