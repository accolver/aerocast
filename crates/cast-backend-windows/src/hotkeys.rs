//! Thread-owned Windows hotkeys. A reload keeps existing grabs, including swaps.
use cast_platform::hotkey::{canonical, is_double_tap};
use std::collections::{BTreeMap, HashSet};

pub struct Plan {
    pub launcher: String,
    pub commands: BTreeMap<String, String>,
    pub available: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub chord: String,
    pub command: Option<String>,
    requested: String,
}

impl Binding {
    /// A press already in flight must not activate a removed or reassigned shortcut.
    pub fn matches(&self, launcher: &str, commands: &BTreeMap<String, String>) -> bool {
        match &self.command {
            Some(key) => commands.get(key).is_some_and(|spec| {
                canonical(spec).as_ref() == Ok(&self.chord)
                    && canonical(launcher).as_ref() != Ok(&self.chord)
            }),
            None => {
                canonical(launcher).as_ref() == Ok(&self.requested)
                    && !commands
                        .values()
                        .any(|s| canonical(s).as_ref() == Ok(&self.chord))
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Report {
    pub registered: usize,
    pub launcher: Option<String>,
    pub errors: Vec<String>,
}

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

#[derive(Default)]
struct Registry(BTreeMap<i32, Binding>);

impl Registry {
    fn replace(
        &mut self,
        plan: Plan,
        mut register: impl FnMut(Key) -> Result<(), String>,
        mut unregister: impl FnMut(i32) -> Result<(), String>,
    ) -> Report {
        let mut next = BTreeMap::new();
        let mut report = Report::default();
        let bindings = std::iter::once((None, &plan.launcher)).chain(
            plan.commands
                .iter()
                .filter(|(key, _)| plan.available.contains(*key))
                .map(|(key, spec)| (Some(key.clone()), spec)),
        );
        for (command, spec) in bindings {
            let (key, chord) = match Key::parse(spec) {
                Ok(parsed) => parsed,
                Err(e) => {
                    report.errors.push(e);
                    continue;
                }
            };
            let id = key.id();
            if next.contains_key(&id) {
                report.errors.push(format!("{chord}: duplicate shortcut"));
                continue;
            }
            let mut binding = Binding {
                requested: chord.clone(),
                chord,
                command,
            };
            if !self.0.contains_key(&id)
                && let Err(reason) = register(key)
            {
                let mut error = format!("{spec}: {reason}");
                // Never strand the launcher on a failed edit, or steal a chord
                // explicitly reassigned to another (even unavailable) command.
                if binding.command.is_none()
                    && let Some((&old_id, old)) = self.0.iter().find(|(_, b)| b.command.is_none())
                    && !plan
                        .commands
                        .values()
                        .any(|s| canonical(s).as_ref() == Ok(&old.chord))
                {
                    binding.chord.clone_from(&old.chord);
                    error.push_str(&format!(" (kept {})", old.chord));
                    next.insert(old_id, binding);
                }
                report.errors.push(error);
                continue;
            }
            next.insert(id, binding);
        }
        for (&id, old) in &self.0 {
            if !next.contains_key(&id)
                && let Err(e) = unregister(id)
            {
                report
                    .errors
                    .push(format!("{}: unregister failed: {e}", old.chord));
            }
        }
        report.registered = next.len();
        report.launcher = next
            .values()
            .find(|b| b.command.is_none())
            .map(|b| b.chord.clone());
        self.0 = next;
        report
    }
}

#[cfg(windows)]
pub use native::Hotkeys;

#[cfg(windows)]
mod native {
    use super::*;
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

    pub struct Hotkeys {
        id: u32,
        pending: Arc<Mutex<Option<Plan>>>,
        worker: Option<JoinHandle<()>>,
    }

    impl Hotkeys {
        /// Callbacks run on the message thread and should enqueue work without waiting.
        pub fn start(
            press: impl Fn(Binding) + Send + 'static,
            report: impl Fn(Report) + Send + 'static,
        ) -> io::Result<Self> {
            let (ready, rx) = mpsc::sync_channel(1);
            let pending = Arc::new(Mutex::new(None));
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
                                report(Report {
                                    errors: vec![format!(
                                        "GetMessageW failed: {}",
                                        io::Error::last_os_error()
                                    )],
                                    ..Report::default()
                                });
                                break;
                            }
                            0 => break,
                            _ => {}
                        }
                        match msg.message {
                            RELOAD => {
                                let plan = updates.lock().unwrap().take();
                                if let Some(plan) = plan {
                                    report(registry.replace(plan, register, unregister));
                                }
                            }
                            WM_HOTKEY => {
                                if let Ok(id) = i32::try_from(msg.wParam)
                                    && let Some(binding) = registry.0.get(&id)
                                {
                                    press(binding.clone());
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

        pub fn replace(&self, plan: Plan) -> io::Result<()> {
            *self.pending.lock().unwrap() = Some(plan);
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
            let tx = tx.clone();
            let press = press.clone();
            Hotkeys::start(
                move |key| press.send(key).unwrap(),
                move |status| tx.send(status).unwrap(),
            )
            .unwrap()
        };
        let timeout = Duration::from_secs(3);
        let register = |worker: &Hotkeys| {
            worker
                .replace(Plan {
                    launcher: "meh-9".into(),
                    commands: BTreeMap::from([("picker".into(), "meh-8".into())]),
                    available: HashSet::from(["picker".into()]),
                })
                .unwrap();
            rx.recv_timeout(timeout).unwrap()
        };
        let first = start();
        let second = start();
        let initial = register(&first);
        assert_eq!(initial.registered, 2, "{initial:?}");
        assert_eq!(initial.launcher.as_deref(), Some("ctrl-alt-shift-9"));
        // Post virtual keys directly, independent of the desktop's keyboard layout.
        // `meh` is config shorthand; callbacks carry the canonical chord.
        for (vk, chord, command) in [
            (VK_9, "ctrl-alt-shift-9", None),
            (VK_8, "ctrl-alt-shift-8", Some("picker")),
        ] {
            let key = Key {
                modifiers: MOD_CONTROL | MOD_ALT | MOD_SHIFT,
                vk: vk.into(),
            };
            let data = ((key.vk << 16) | key.modifiers) as isize;
            // SAFETY: exercise only this test's queue, without injecting keyboard input.
            let sent = unsafe { PostThreadMessageW(first.id, WM_HOTKEY, key.id() as usize, data) };
            assert_ne!(sent, 0);
            let binding = presses.recv_timeout(timeout).unwrap();
            assert_eq!(binding.chord, chord);
            assert_eq!(binding.command.as_deref(), command);
        }
        let conflict = register(&second);
        assert_eq!(conflict.registered, 0, "{conflict:?}");
        assert_eq!(conflict.errors.len(), 2, "{conflict:?}");
        for error in &conflict.errors {
            assert!(error.contains("already registered"), "{error}");
        }
        drop(first);
        let retry = register(&second);
        assert_eq!(retry.registered, 2, "{retry:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(launcher: &str, commands: &[(&str, &str)]) -> Plan {
        Plan {
            launcher: launcher.into(),
            commands: commands
                .iter()
                .map(|&(k, v)| (k.into(), v.into()))
                .collect(),
            available: commands.iter().map(|&(k, _)| k.to_owned()).collect(),
        }
    }

    fn id(spec: &str) -> i32 {
        Key::parse(spec).unwrap().0.id()
    }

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
            assert_eq!(Key::parse(spec).unwrap().0, Key { modifiers, vk });
        }
        assert!(
            Key::parse("Double+Shift")
                .unwrap_err()
                .contains("non-modifier")
        );
        assert!(Key::parse("alt-f12").is_err());
    }

    #[test]
    fn meh_bindings_deliver_canonical_chords_and_match_the_original_config() {
        let mut registry = Registry::default();
        let config = || plan("meh-9", &[("picker", "meh-8")]);
        let report = registry.replace(config(), |_| Ok(()), |_| unreachable!());
        assert_eq!(report.launcher.as_deref(), Some("ctrl-alt-shift-9"));
        let live = config();
        for (chord, command) in [
            ("ctrl-alt-shift-9", None),
            ("ctrl-alt-shift-8", Some("picker")),
        ] {
            let binding = &registry.0[&id(chord)];
            assert_eq!(binding.chord, chord);
            assert_eq!(binding.command.as_deref(), command);
            assert!(binding.matches(&live.launcher, &live.commands));
        }
    }

    #[test]
    fn reload_reuses_grabs_rejects_stale_presses_and_drops_disabled_commands() {
        let mut registry = Registry::default();
        let initial = plan("alt-space", &[("one", "ctrl-b"), ("two", "ctrl-c")]);
        registry.replace(initial, |_| Ok(()), |_| unreachable!());
        let old = registry.0.clone();
        let mut changed = plan("Ctrl+B", &[("one", "Alt+Space"), ("two", "ctrl-c")]);
        changed.available.remove("two");
        assert!(!old[&id("ctrl-b")].matches(&changed.launcher, &changed.commands));
        assert!(!old[&id("alt-space")].matches(&changed.launcher, &changed.commands));
        let mut removed = vec![];
        let report = registry.replace(
            changed,
            |_| panic!("already registered"),
            |id| {
                removed.push(id);
                Ok(())
            },
        );
        assert_eq!(removed, [id("ctrl-c")]);
        assert_eq!(report.registered, 2);
        assert_eq!(report.launcher.as_deref(), Some("ctrl-b"));
        assert_eq!(registry.0[&id("alt-space")].command.as_deref(), Some("one"));
    }

    #[test]
    fn conflict_preserves_only_an_unclaimed_launcher_and_retries_on_reload() {
        let mut registry = Registry::default();
        registry.replace(plan("alt-space", &[]), |_| Ok(()), |_| unreachable!());
        let changed = || plan("ctrl-space", &[("one", "ctrl-p"), ("two", "ctrl-c")]);
        let busy = |key: Key| {
            if key.id() == id("ctrl-c") {
                Ok(())
            } else {
                Err("already registered".into())
            }
        };
        let report = registry.replace(changed(), busy, |_| unreachable!());
        assert_eq!(report.errors.len(), 2);
        assert!(report.errors[0].contains("ctrl-space: already registered (kept alt-space)"));
        assert_eq!(report.registered, 2);
        let kept = registry.0[&id("alt-space")].clone();
        assert!(kept.matches("Control+Space", &changed().commands));
        assert!(!kept.matches("ctrl-q", &changed().commands));
        let report = registry.replace(changed(), |_| Ok(()), |_| Ok(()));
        assert!(report.errors.is_empty());
        assert_eq!(report.registered, 3);
        assert!(!registry.0.contains_key(&id("alt-space")));

        let mut reserved = plan("ctrl-q", &[("missing", "Ctrl+Space")]);
        reserved.available.clear();
        let report = registry.replace(reserved, busy, |_| Ok(()));
        assert!(report.launcher.is_none());
        assert_eq!(report.registered, 0);
    }
}
