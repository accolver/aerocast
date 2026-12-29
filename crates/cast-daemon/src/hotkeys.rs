use super::*;
use cast_platform::hotkey::canonical;
use cast_protocol::StableCommandKey;

#[cfg(target_os = "linux")]
pub(super) mod linux;

#[cfg(target_os = "macos")]
pub(super) mod mac {
    use super::*;
    use std::sync::{OnceLock, mpsc};

    enum Event {
        Ready,
        Toggle(Option<String>),
        Press(cast_backend_macos::CommandHotkey),
        Failure(String),
    }

    static EVENTS: OnceLock<mpsc::SyncSender<Event>> = OnceLock::new();

    pub(crate) fn toggle() {
        if let Some(tx) = EVENTS.get() {
            let _ = tx.try_send(Event::Toggle(None));
        }
    }

    pub(crate) fn start(
        mailbox: &UiMailbox,
        sender: BrainSender,
        backend: Arc<dyn PlatformBackend>,
        toggle: String,
    ) {
        let (tx, rx) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            for event in rx {
                let epoch = sender.epoch();
                let pressed = matches!(event, Event::Press(_) | Event::Toggle(_));
                if pressed && (epoch % 2 != 0 || backend.is_session_locked()) {
                    continue;
                }
                let origin = pressed.then(|| backend.frontmost_app()).flatten();
                let response = sender.request(move |brain| {
                    match event {
                        Event::Ready => refresh(&brain.state),
                        Event::Press(_) | Event::Toggle(_) => {
                            if brain.state.lock_epoch() != epoch {
                                return error("session_changed", "Session changed");
                            }
                            let config = brain.state.config();
                            let (chord, req) = match event {
                                Event::Toggle(chord) if chord.as_ref().is_none_or(|spec| {
                                    canonical(spec) == canonical(&config.general.hotkey)
                                }) => (chord, IpcRequest::Toggle),
                                Event::Press(key)
                                    if key.matches(&config.hotkeys, &config.general.hotkey)
                                        && brain.state.hotkey_available(&key.command) =>
                                {
                                    (
                                        Some(key.chord),
                                        IpcRequest::RunCommand {
                                            stable_key: key.command,
                                            args: vec![],
                                        },
                                    )
                                }
                                _ => return error("stale_hotkey", "Shortcut changed"),
                            };
                            if let Some(chord) = chord
                                && brain.state.capture_registered_shortcut(&chord)
                            {
                                brain.publish_snapshot();
                                return IpcResponse::Ok {
                                    message: None,
                                    data: None,
                                };
                            }
                            return brain.handle_ipc(req, origin, OsProfile::Macos);
                        }
                        Event::Failure(reason) => {
                            if brain.state.is_visible() {
                                brain.state.show_toast(
                                    ToastStyle::Warning,
                                    "Hotkey unavailable",
                                    Some(reason),
                                );
                                brain.publish_snapshot();
                            } else {
                                brain.state.queue_hidden_feedback(
                                    None,
                                    Some((
                                        ToastStyle::Warning,
                                        format!("Hotkey unavailable: {reason}"),
                                    )),
                                );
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
        });
        mailbox.set_on_ready(move || {
            cast_backend_macos::configure_accessory_app();
            let _ = EVENTS.set(tx.clone());
            let _ = tx.try_send(Event::Ready);
            let actual = toggle.clone();
            let presses = tx.clone();
            if let Err(e) = cast_backend_macos::register_global_hotkey(
                &toggle,
                Box::new(move || {
                    let _ = presses.try_send(Event::Toggle(Some(actual.clone())));
                }),
            ) {
                tracing::warn!("Global hotkey registration failed: {e}");
                let _ = tx.try_send(Event::Failure(format!("{toggle}: {e}")));
            }
        });
    }

    pub(crate) fn refresh(state: &LauncherState) {
        let Some(tx) = EVENTS.get() else { return };
        let available = state
            .config()
            .hotkeys
            .keys()
            .filter(|key| state.hotkey_available(key))
            .cloned()
            .collect();
        cast_backend_macos::replace_command_hotkeys(
            state.config().hotkeys.clone(),
            available,
            move |key| {
                let _ = tx.try_send(Event::Press(key));
            },
            move |reason| {
                tracing::warn!("Hotkey unavailable: {reason}");
                let _ = tx.try_send(Event::Failure(reason));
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
