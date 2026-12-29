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
        Press(IpcRequest),
        Failure(String),
    }

    static EVENTS: OnceLock<mpsc::SyncSender<Event>> = OnceLock::new();

    pub(crate) fn start(
        mailbox: &UiMailbox,
        sender: BrainSender,
        backend: Arc<dyn PlatformBackend>,
        toggle: String,
    ) {
        let (tx, rx) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            for event in rx {
                let origin = matches!(event, Event::Press(_))
                    .then(|| backend.frontmost_app())
                    .flatten();
                let response = sender.request(move |brain| {
                    match event {
                        Event::Ready => refresh(&brain.state),
                        Event::Press(req) => {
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
            if let Err(e) = cast_backend_macos::register_global_hotkey(
                &toggle,
                Box::new(move || {
                    let _ = tx.try_send(Event::Press(IpcRequest::Toggle));
                }),
            ) {
                tracing::warn!("Global hotkey registration failed: {e}");
            }
        });
    }

    pub(crate) fn refresh(state: &LauncherState) {
        let Some(tx) = EVENTS.get() else { return };
        let chords = state
            .catalog_entries()
            .filter(|e| !e.actions.is_empty())
            .filter_map(|entry| {
                state
                    .config()
                    .hotkeys
                    .get(entry.stable_key.as_str())
                    .cloned()
            })
            .collect();
        cast_backend_macos::replace_command_hotkeys(
            chords,
            move |chord| {
                let _ = tx.try_send(Event::Press(IpcRequest::RunCommand {
                    stable_key: format!("hotkey:{chord}"),
                    args: vec![],
                }));
            },
            move |reason| {
                tracing::warn!("Hotkey unavailable: {reason}");
                let _ = tx.try_send(Event::Failure(reason));
            },
        );
    }
}

fn resolve(config: &AeroCastConfig, input: &str) -> Result<StableCommandKey, String> {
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
        let key = match resolve(self.state.config(), input) {
            Ok(key) => key,
            Err(e) => return error("invalid_hotkey", &e),
        };
        let intent =
            match self
                .state
                .focus_command(&key, origin, self.now_monotonic(), self.now_wall())
            {
                Ok(intent) => intent,
                Err(e) => return error("unavailable", e),
            };
        // Invalidate previous searches before scheduling any asynchronous action.
        self.sync_search();
        self.workers.sync_ticket(self.state.active_list_ticket());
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
        let (state, plugins) =
            index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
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
            run(&mut brain, "hotkey:Shift+Cmd+E"),
            IpcResponse::Ok { .. }
        ));
        assert_eq!(brain.state.active_root_query().unwrap().1, "emoji ");
        for missing in ["hotkey:ctrl-b", "missing:key"] {
            assert!(matches!(
                run(&mut brain, missing),
                IpcResponse::Error { .. }
            ));
            assert_eq!(brain.state.active_root_query().unwrap().1, "emoji ");
        }
        assert!(matches!(
            run(&mut brain, "builtin.shortcuts:manage"),
            IpcResponse::Ok { .. }
        ));
        assert_eq!(
            brain.state.active_search().unwrap().1.as_str(),
            "builtin.shortcuts"
        );
        let editor = &brain.plugins[&PluginId::new("builtin.shortcuts")];
        let rows = editor
            .search("alias ep builtin.emoji:picker", 1, &|| false)
            .unwrap();
        assert_eq!(rows[0].payload["key"], "builtin.emoji:picker");
        // Picker child entries (e.g. individual emojis) must not pollute shortcut targets.
        let child_rows = editor.search("alias gr grinning", 5, &|| false).unwrap();
        assert!(
            child_rows
                .iter()
                .all(|r| !r.payload["key"].starts_with("builtin.emoji:") || r.payload["key"] == "builtin.emoji:picker")
        );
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
