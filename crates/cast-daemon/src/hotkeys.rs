use super::*;
use cast_core::hotkeys::{Activation, Plan, Registration};
use status::{Phase, Status};

#[cfg(target_os = "linux")]
pub(super) mod linux;
#[cfg(any(target_os = "macos", windows, test))]
mod registration;
pub(super) mod status;
#[cfg(windows)]
pub(super) mod windows;

pub(super) fn refresh(brain: &BrainHost) {
    let plan = brain.state.hotkey_plan();
    #[cfg(target_os = "linux")]
    linux::refresh(plan);
    #[cfg(target_os = "macos")]
    mac::refresh(plan);
    #[cfg(windows)]
    windows::refresh(plan, &brain.sender);
}

/// Pin a press to both its desktop registration and its lock epoch. A retry
/// can change the active binding even when the config has not changed.
struct Press {
    status: Arc<Status>,
    chord: String,
    epoch: u64,
}

impl Press {
    fn capture(sender: &BrainSender, chord: &str) -> Option<Self> {
        let epoch = sender.epoch();
        let status = status::current()?;
        (epoch % 2 == 0 && status.registration.active.contains_key(chord)).then(|| Self {
            status,
            chord: chord.into(),
            epoch,
        })
    }

    fn dispatch(self, sender: &BrainSender, backend: &dyn PlatformBackend) {
        if sender.epoch() != self.epoch || backend.is_session_locked() {
            return;
        }
        let origin = backend.frontmost_app();
        let profile = backend.profile();
        let queued = sender.tx.try_send(Box::new(move |brain| {
            if brain.sender.epoch() != self.epoch
                || !status::current().is_some_and(|s| Arc::ptr_eq(&s, &self.status))
            {
                return;
            }
            let binding = &self.status.registration.active[&self.chord];
            let request = match brain.state.activate_hotkey(self.epoch, binding) {
                None => return,
                Some(Activation::Recorded) => {
                    brain.publish_snapshot();
                    return;
                }
                Some(Activation::Toggle) => IpcRequest::Toggle,
                Some(Activation::Command(stable_key)) => IpcRequest::RunCommand {
                    stable_key,
                    args: vec![],
                },
            };
            if let IpcResponse::Error { message, .. } = brain.handle_ipc(request, origin, profile) {
                tracing::warn!("Hotkey: {message}");
            }
        }));
        if queued.is_err() {
            tracing::warn!("Hotkey queue full");
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
fn registration_failure(brain: &mut BrainHost) {
    let reason = "Check Setup & Diagnostics in Settings.";
    if brain.state.is_visible() {
        brain
            .state
            .show_toast(ToastStyle::Warning, "Shortcut unavailable", Some(reason.into()));
        brain.publish_snapshot();
    } else {
        brain.state.queue_hidden_feedback(
            None,
            Some((ToastStyle::Warning, format!("Shortcut unavailable. {reason}"))),
        );
    }
}

#[cfg(target_os = "macos")]
pub(super) mod mac {
    use super::*;
    use std::sync::{OnceLock, mpsc};

    enum Event {
        MenuToggle(u64),
        Press(Press),
    }

    struct Events {
        sender: BrainSender,
        tx: mpsc::SyncSender<Event>,
    }

    static EVENTS: OnceLock<Events> = OnceLock::new();

    pub(crate) fn toggle() {
        if let Some(events) = EVENTS.get() {
            let _ = events.tx.try_send(Event::MenuToggle(events.sender.epoch()));
        }
    }

    pub(crate) fn start(
        mailbox: &UiMailbox,
        sender: BrainSender,
        backend: Arc<dyn PlatformBackend>,
    ) {
        let (tx, rx) = mpsc::sync_channel(16);
        let events = Events {
            sender: sender.clone(),
            tx,
        };
        mailbox.set_on_ready(move || {
            cast_backend_macos::configure_accessory_app();
            if EVENTS.set(events).is_err() {
                return;
            }
            std::thread::spawn(move || run(sender, backend, rx));
        });
    }

    fn run(
        sender: BrainSender,
        backend: Arc<dyn PlatformBackend>,
        rx: mpsc::Receiver<Event>,
    ) {
        // Always register the latest catalog, even during a lock transition.
        // Wait only on this worker, never on the main queue.
        if sender
            .tx
            .send(Box::new(|brain| super::refresh(brain)))
            .is_err()
        {
            return;
        }
        for event in rx {
            let epoch = match event {
                Event::Press(press) => {
                    press.dispatch(&sender, backend.as_ref());
                    continue;
                }
                Event::MenuToggle(epoch) => epoch,
            };
            if epoch % 2 != 0 || sender.epoch() != epoch || backend.is_session_locked() {
                continue;
            }
            let origin = backend.frontmost_app();
            let response = sender.request(move |brain| {
                if brain.state.lock_epoch() != epoch || brain.sender.epoch() != epoch {
                    return error("session_changed", "Session changed");
                }
                brain.handle_ipc(IpcRequest::Toggle, origin, OsProfile::Macos)
            });
            if let IpcResponse::Error { message, .. } = response {
                tracing::warn!("Hotkey: {message}");
            }
        }
    }

    pub(super) fn refresh(plan: Plan) {
        let Some(events) = EVENTS.get() else { return };
        cast_backend_macos::replace_command_hotkeys(
            move |chord| {
                if let Some(press) = Press::capture(&events.sender, chord) {
                    let _ = events.tx.try_send(Event::Press(press));
                }
            },
            registration::update(plan, events.sender.clone(), "Carbon"),
        );
    }
}

impl BrainHost {
    pub(super) fn run_command(
        &mut self,
        input: &str,
        origin: Option<cast_platform::FrontmostApp>,
    ) -> IpcResponse {
        if self.script_modal() {
            return error("busy", "Finish the active script first");
        }
        // A desktop fallback can deliver an already-grabbed chord via IPC.
        if let Some(chord) = input.strip_prefix("hotkey:")
            && self.state.capture_registered_shortcut(chord)
        {
            self.publish_snapshot();
            return IpcResponse::Ok { message: None, data: None };
        }
        let key = match self.state.resolve_command(input) {
            Ok(key) => key,
            Err(e) => return error("invalid_hotkey", &e),
        };
        let contextual = key.as_str().starts_with("context:");
        let intent = match self.state.focus_hotkey(
            key.as_str(),
            origin,
            self.now_monotonic(),
            self.now_wall(),
        ) {
            Ok(Some(intent)) => intent,
            Ok(None) => {
                self.publish_snapshot();
                return IpcResponse::Ok {
                    message: Some(format!("Focused {}", key.as_str())),
                    data: None,
                };
            }
            Err(e) => {
                if self.state.is_visible() {
                    self.state.show_toast(
                        ToastStyle::Warning,
                        "Hotkey unavailable",
                        Some(e.into()),
                    );
                    self.publish_snapshot();
                }
                return error("unavailable", e);
            }
        };
        // Invalidate previous searches before scheduling any asynchronous action.
        if !contextual {
            self.sync_search();
            self.workers.sync_ticket(self.state.active_list_ticket());
        }
        self.handle_intent(intent);
        IpcResponse::Ok {
            message: Some(format!("Activated {}", key.as_str())),
            data: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_hotkey_and_other_preferences_reload_together() {
        let backend: Arc<dyn PlatformBackend> =
            Arc::new(cast_platform::MockPlatformBackend::default());
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        config.scripts.directories.clear();
        config.extensions.directories.clear();
        let state = LauncherState::new(config.clone(), backend.capabilities());
        let (sender, _updates) = BrainSender::channel(0);
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            mailbox: UiMailbox::new(state.snapshot(), |_| {}),
            workers: Workers::new(&sender, store.clone()),
            state,
            plugins: Providers::new(),
            boot_instant: Instant::now(),
            backend: backend.clone(),
            store: store.clone(),
            sender: sender.clone(),
        };
        for (hotkey, count) in [("cmd-p", 10), ("cmd-p", 20), ("Space+Option", 30)] {
            config.general.hotkey = hotkey.into();
            config.search.max_results = count;
            let staged = stage(config.clone(), &backend, &store, CatalogLoad::Reload).unwrap();
            assert!(matches!(
                brain.commit_reload_staged(sender.reload_ticket(), staged),
                IpcResponse::Ok { .. }
            ));
            let live = brain.state.config();
            assert_eq!(live.search.max_results, count);
            assert_eq!(live.general.hotkey, hotkey);
        }
    }

    #[test]
    fn hotkey_uses_live_catalog_and_normal_navigation() {
        let backend: Arc<dyn PlatformBackend> =
            Arc::new(cast_platform::MockPlatformBackend::default());
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.hotkeys
            .insert("builtin.emoji:picker".into(), "mod-shift-e".into());
        cfg.hotkeys.insert("context:missing".into(), "ctrl-shift-t".into());
        cfg.hotkeys.insert("builtin.settings:search#open".into(), "ctrl-shift-o".into());
        cfg.hotkeys.insert("builtin.settings:search#stale".into(), "ctrl-shift-y".into());
        let (state, plugins) =
            index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
        assert!(state.hotkey_available("builtin.settings:search#open"));
        assert!(!state.hotkey_available("builtin.settings:search#stale"));
        assert!(state.hotkey_available("context:missing"));
        let (sender, _updates) = BrainSender::channel(0);
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            mailbox: UiMailbox::new(state.snapshot(), |_| {}),
            boot_instant: Instant::now(),
            workers: Workers::new(&sender, store.clone()),
            sender,
            state,
            plugins,
            store,
            backend,
        };
        let run = |host: &mut BrainHost, input: &str| {
            host.handle_ipc(
                IpcRequest::RunCommand {
                    stable_key: input.into(),
                    args: vec![],
                },
                None,
                OsProfile::Macos,
            )
        };
        assert!(matches!(
            run(&mut brain, "hotkey:Ctrl+Shift+T"),
            IpcResponse::Error { .. }
        ));
        assert!(!brain.state.is_visible());
        assert!(matches!(
            run(&mut brain, "hotkey:Shift+Cmd+E"),
            IpcResponse::Ok { .. }
        ));
        assert_eq!(brain.state.active_root_query().unwrap().1, "emoji ");
        let picker = brain.state.snapshot();
        let Some(cast_protocol::ViewNode::List { frame_id, .. }) = picker.active_view else {
            panic!("expected emoji picker");
        };
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: picker.session_id.unwrap(),
            frame_id,
            query: "emoji grinning".into(),
        });
        let filtered = brain.state.active_root_query().unwrap().0;
        assert!(matches!(run(&mut brain, "hotkey:mod-shift-e"), IpcResponse::Ok { .. }));
        assert_eq!(brain.state.active_root_query(), Some((filtered, "emoji grinning")));
        for missing in ["hotkey:ctrl-b", "missing:key"] {
            assert!(matches!(
                run(&mut brain, missing),
                IpcResponse::Error { .. }
            ));
            assert_eq!(brain.state.active_root_query().unwrap().1, "emoji grinning");
        }
        assert!(matches!(
            run(&mut brain, "builtin.shortcuts:manage"),
            IpcResponse::Ok { .. }
        ));
        assert_eq!(
            brain.state.active_search().unwrap().1.as_str(),
            "builtin.shortcuts"
        );
        let editor_ticket = brain.state.active_search().unwrap().0;
        assert!(matches!(run(&mut brain, "builtin.shortcuts:manage"), IpcResponse::Ok { .. }));
        assert_eq!(brain.state.active_search().unwrap().0, editor_ticket);
        let editor = &brain.plugins[&PluginId::new("builtin.shortcuts")];
        let rows = editor
            .search("alias ep builtin.emoji:picker", 1, &|| false)
            .unwrap();
        assert_eq!(rows[0].payload["key"], "builtin.emoji:picker");
        // Stable picker children and secondary actions are also shortcut targets.
        let child_rows = editor.search("hotkey ctrl-g grinning", 5, &|| false).unwrap();
        assert!(child_rows.iter().any(|r| {
            let key = &r.payload["key"];
            key.starts_with("builtin.emoji:") && key != "builtin.emoji:picker"
                && brain.state.hotkey_available(key)
        }));
        let rows = editor.search("builtin.settings:search#open", 1, &|| false).unwrap();
        assert_eq!(rows[0].payload["key"], "builtin.settings:search#open");
        // Pressing Escape from a hotkey-launched search view must return to the full root catalog.
        let sid = brain.state.snapshot().session_id.unwrap();
        brain.handle_intent(UiIntent::Escape { session_id: sid });
        assert!(brain.state.active_root_query().is_some());
        if let Some(cast_protocol::ViewNode::List { sections, .. }) =
            brain.state.snapshot().active_view
        {
            let count: usize = sections.iter().map(|s| s.items.len()).sum();
            assert!(count > 1, "expected full root catalog after Escape, got {count}");
        } else {
            panic!("expected root list view after Escape");
        }
        let session_id = brain.state.snapshot().session_id.unwrap();
        brain.handle_intent(UiIntent::OpenSettings { session_id });
        assert_eq!(brain.state.active_search().unwrap().1.as_str(), "builtin.settings");
        assert!(matches!(
            run(&mut brain, "builtin.system:restart"),
            IpcResponse::Ok { .. }
        ));
        assert!(brain.state.snapshot().confirmation.is_some());
        assert!(matches!(
            run(&mut brain, "hotkey:mod-shift-e"),
            IpcResponse::Error { .. }
        ));
        let confirm = brain.state.snapshot().confirmation.unwrap();
        let sid = brain.state.snapshot().session_id.unwrap();
        brain.handle_intent(UiIntent::OpenSettings { session_id: sid });
        assert_eq!(brain.state.snapshot().confirmation.as_ref(), Some(&confirm));
        brain.handle_intent(UiIntent::ConfirmationCancel {
            session_id: sid,
            confirm_gen: confirm.confirm_gen,
        });
        if let Some(cast_protocol::ViewNode::List { sections, .. }) =
            brain.state.snapshot().active_view
        {
            let count: usize = sections.iter().map(|s| s.items.len()).sum();
            assert!(
                count > 1,
                "expected full root catalog after cancelling confirmation, got {count}"
            );
        } else {
            panic!("expected root list view after cancelling confirmation");
        }
        brain.state.on_session_locked();
        assert!(matches!(
            run(&mut brain, "hotkey:mod-shift-e"),
            IpcResponse::Error { .. }
        ));
    }
}
