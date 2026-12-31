use super::*;
use cast_platform::hotkey::canonical;
use cast_protocol::StableCommandKey;

#[cfg(target_os = "linux")]
pub(super) mod linux;
#[cfg(windows)]
pub(super) mod windows;

#[cfg(any(target_os = "macos", windows))]
fn registration_failure(brain: &mut BrainHost, reason: String) {
    if brain.state.is_visible() {
        brain
            .state
            .show_toast(ToastStyle::Warning, "Hotkey unavailable", Some(reason));
        brain.publish_snapshot();
    } else {
        brain.state.queue_hidden_feedback(
            None,
            Some((ToastStyle::Warning, format!("Hotkey unavailable: {reason}"))),
        );
    }
}

#[cfg(target_os = "macos")]
pub(super) mod mac {
    use super::*;
    use cast_backend_macos::{CommandHotkey, HotkeyReport};
    use std::sync::{OnceLock, mpsc};

    enum Event {
        MenuToggle,
        Press(Arc<HotkeyReport>, CommandHotkey),
        Failure(Arc<HotkeyReport>),
    }

    struct Events {
        sender: BrainSender,
        tx: mpsc::SyncSender<(u64, Event)>,
    }

    impl Events {
        fn send(&self, event: Event) {
            // Capture before either queue: even a full lock/unlock invalidates a press.
            let _ = self.tx.try_send((self.sender.epoch(), event));
        }
    }

    static EVENTS: OnceLock<Events> = OnceLock::new();
    static REGISTRATION: Mutex<Option<Arc<HotkeyReport>>> = Mutex::new(None);

    fn current(report: &Arc<HotkeyReport>) -> bool {
        REGISTRATION
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(r, report))
    }

    pub(crate) fn status() -> serde_json::Value {
        let mut status = desktop::status();
        let report = REGISTRATION.lock().unwrap().clone();
        status["hotkeys_active"] = report.as_ref().is_some_and(|r| r.registered() > 0).into();
        if let Some(report) = report {
            status["launcher_hotkey"] = serde_json::json!(report.launcher());
            status["hotkeys"] = format!("Carbon: {} registered", report.registered()).into();
            status["hotkey_errors"] = serde_json::json!(report.errors);
        } else {
            status["hotkeys"] = "Not started".into();
        }
        status
    }

    pub(crate) fn toggle() {
        if let Some(events) = EVENTS.get() {
            events.send(Event::MenuToggle);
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
        rx: mpsc::Receiver<(u64, Event)>,
    ) {
        // Always register the latest catalog, even during a lock transition.
        // Wait only on this worker, never on the main queue.
        if sender
            .tx
            .send(Box::new(|brain| refresh(&brain.state)))
            .is_err()
        {
            return;
        }
        for (epoch, event) in rx {
            let pressed = matches!(event, Event::Press(..) | Event::MenuToggle);
            if pressed && (epoch % 2 != 0 || sender.epoch() != epoch || backend.is_session_locked())
            {
                continue;
            }
            let origin = pressed.then(|| backend.frontmost_app()).flatten();
            let response = sender.request(move |brain| {
                if pressed && brain.state.lock_epoch() != epoch {
                    return error("session_changed", "Session changed");
                }
                match event {
                    Event::MenuToggle => {
                        return brain.handle_ipc(IpcRequest::Toggle, origin, OsProfile::Macos);
                    }
                    Event::Press(report, key) => {
                        let config = brain.state.config();
                        if !current(&report)
                            || !report.accepts(&key, &config.general.hotkey, &config.hotkeys)
                        {
                            return error("stale_hotkey", "Shortcut changed");
                        }
                        let req = match key.command {
                            None => IpcRequest::Toggle,
                            Some(stable_key) if brain.state.hotkey_available(&stable_key) => {
                                IpcRequest::RunCommand {
                                    stable_key,
                                    args: vec![],
                                }
                            }
                            Some(_) => return error("stale_hotkey", "Command unavailable"),
                        };
                        if !brain.state.capture_registered_shortcut(&key.chord) {
                            return brain.handle_ipc(req, origin, OsProfile::Macos);
                        }
                        brain.publish_snapshot();
                    }
                    Event::Failure(report) => {
                        if current(&report) {
                            registration_failure(brain, report.errors.join("; "));
                        }
                    }
                }
                IpcResponse::Ok {
                    message: None,
                    data: None,
                }
            });
            if let IpcResponse::Error { message, .. } = response {
                tracing::warn!("Hotkey: {message}");
            }
        }
    }

    pub(crate) fn refresh(state: &LauncherState) {
        let Some(events) = EVENTS.get() else { return };
        let available = state
            .config()
            .hotkeys
            .keys()
            .filter(|key| state.hotkey_available(key))
            .cloned()
            .collect();
        cast_backend_macos::replace_command_hotkeys(
            state.config().general.hotkey.clone(),
            state.config().hotkeys.clone(),
            available,
            move |key| {
                if let Some(report) = REGISTRATION.lock().unwrap().clone() {
                    events.send(Event::Press(report, key));
                }
            },
            move |report| {
                let report = Arc::new(report);
                *REGISTRATION.lock().unwrap() = Some(report.clone());
                if !report.errors.is_empty() {
                    tracing::warn!("Hotkey unavailable: {}", report.errors.join("; "));
                    events.send(Event::Failure(report));
                }
            },
        );
    }
}

pub(super) fn resolve(config: &AeroCastConfig, input: &str) -> Result<StableCommandKey, String> {
    // Desktop environments can keep a single command per chord across reassignments.
    let Some(spec) = input.strip_prefix("hotkey:") else {
        return Ok(StableCommandKey(input.to_owned()));
    };
    let chord = canonical(spec)?;
    config
        .hotkeys
        .iter()
        .find(|(_, binding)| canonical(binding).as_ref() == Ok(&chord))
        .map(|(key, _)| StableCommandKey(key.clone()))
        .ok_or_else(|| format!("No command bound to {chord}"))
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
        let key = match resolve(self.state.config(), input) {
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
