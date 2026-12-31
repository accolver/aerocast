use super::*;
use cast_platform::MockPlatformBackend;
use cast_protocol::{ActionId, FrameId, ListItem, ViewNode};
use std::time::Duration;

type Updates = std::sync::mpsc::Receiver<Box<dyn FnOnce(&mut BrainHost) + Send>>;

fn fixture_files(mock: &MockPlatformBackend, names: &[&str]) -> tempfile::TempDir {
    // Search excludes hidden components such as tempfile's default `.tmp…`.
    let dir = tempfile::Builder::new()
        .prefix("aerocast-files-")
        .tempdir()
        .unwrap();
    *mock.files.lock().unwrap() = names
        .iter()
        .map(|name| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            path.to_str().unwrap().to_owned()
        })
        .collect();
    dir
}

fn setup(enabled: bool) -> (BrainHost, Updates, Arc<MockPlatformBackend>) {
    let mock = Arc::new(MockPlatformBackend::default());
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let cfg = AeroCastConfig::parse_for_profile(
        &format!("[scripts]\ndirectories=[]\n[plugins.\"builtin.files\"]\nenabled={enabled}"),
        OsProfile::Macos,
    )
    .unwrap();
    let (mut state, plugins) =
        index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let (sender, updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        workers: Workers::new(&sender, store.clone()),
        sender,
        state,
        backend,
        plugins,
        store,
        boot_instant: Instant::now(),
    };
    query(&mut brain, "Search Files");
    (brain, updates, mock)
}

fn list(b: &BrainHost) -> (FrameId, Vec<ListItem>, bool) {
    let Some(ViewNode::List {
        frame_id,
        sections,
        is_loading,
        ..
    }) = b.state.snapshot().active_view
    else {
        panic!("expected list")
    };
    (
        frame_id,
        sections.into_iter().flat_map(|s| s.items).collect(),
        is_loading,
    )
}

fn query(b: &mut BrainHost, text: &str) {
    b.handle_intent(UiIntent::QueryChanged {
        session_id: b.state.snapshot().session_id.unwrap(),
        frame_id: list(b).0,
        query: text.into(),
    });
}

fn activate(b: &mut BrainHost, item: &ListItem, action: ActionId) {
    b.handle_intent(UiIntent::Activate {
        session_id: b.state.snapshot().session_id.unwrap(),
        frame_id: list(b).0,
        target_item_id: item.id.clone(),
        action_id: action,
    });
}

fn enter(b: &mut BrainHost, _updates: &Updates) {
    let (root, items, _) = list(b);
    let command = items
        .iter()
        .find(|i| i.stable_key.as_str() == "builtin.files:search")
        .expect("Search Files root command");
    activate(b, command, command.actions[0].id.clone());
    assert_ne!(root, list(b).0);
    assert!(list(b).1.is_empty());
    assert!(b.state.active_root_query().is_none());
}

#[test]
fn settings_shortcut_groups_rows_and_restores_the_selected_setting_after_reload() {
    let (mut brain, updates, _) = setup(false);
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::OpenSettings { session_id });
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    let Some(ViewNode::List {
        settings: true,
        sections,
        frame_id,
        view_gen,
        ..
    }) = brain.state.snapshot().active_view
    else {
        panic!("expected settings panel")
    };
    let titles: Vec<_> = sections
        .iter()
        .map(|s| s.title.as_deref().unwrap())
        .collect();
    assert!(titles.starts_with(&["General", "Launcher", "Shortcuts", "Keyboard", "Appearance"]));
    for section in ["Calculator", "Clipboard", "Plugins", "Advanced"] {
        assert!(titles.contains(&section), "{titles:?}");
    }
    assert_eq!(
        titles
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        titles.len()
    );
    let index = sections
        .iter()
        .flat_map(|s| &s.items)
        .position(|row| row.actions.iter().any(|a| a.id.0.starts_with("preset:")))
        .unwrap();
    let old_item = sections.iter().flat_map(|s| &s.items).nth(index).unwrap().id.clone();
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::SelectIndex {
        session_id,
        frame_id,
        view_gen,
        index,
    });
    let mut config = brain.state.config().clone();
    config.general.theme = "forest".into();
    let (staged, plugins) = index_catalog(
        config,
        &brain.backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    commit_settings_reload(&mut brain, staged, plugins);
    let snapshot = brain.mailbox.read_latest().1;
    assert_eq!(snapshot.session_id, Some(session_id));
    let Some(ViewNode::List { settings: true, sections, selected_index, frame_id: refreshed_frame, view_gen: refreshed_gen, is_loading: false, .. }) =
        snapshot.active_view else { panic!("expected populated settings in the first reload snapshot") };
    assert_eq!(refreshed_frame, frame_id);
    assert_ne!(refreshed_gen, view_gen);
    assert_eq!(selected_index, Some(index));
    assert_eq!(sections.iter().flat_map(|s| &s.items).nth(index).unwrap().accessories[0].text, "Forest");
    assert_eq!(snapshot.toast.unwrap().title, "Config reloaded");
    brain.handle_intent(UiIntent::SelectIndex { session_id, frame_id, view_gen, index: 0 });
    brain.handle_intent(UiIntent::ToggleSelectionActionPanel {
        session_id,
        frame_id,
        view_gen,
        target_item_id: old_item,
    });
    assert!(brain.state.snapshot().action_panel.is_none());
    assert!(matches!(brain.state.snapshot().active_view,
        Some(ViewNode::List { selected_index: Some(i), .. }) if i == index));
    brain.handle_intent(UiIntent::ToggleSelectionActionPanel {
        session_id,
        frame_id,
        view_gen: refreshed_gen,
        target_item_id: sections.iter().flat_map(|s| &s.items).nth(index).unwrap().id.clone(),
    });
    assert!(brain.state.snapshot().action_panel.is_some());
    brain.handle_intent(UiIntent::Escape { session_id });

    query(&mut brain, "default currency");
    while list(&brain).2 {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    }
    let (staged, plugins) = index_catalog(brain.state.config().clone(), &brain.backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
    commit_settings_reload(&mut brain, staged, plugins);
    let (_, _, query) = brain.state.active_search().unwrap();
    assert_eq!(query, "default currency");
    let (refreshed_frame, rows, loading) = list(&brain);
    assert_eq!(refreshed_frame, frame_id);
    assert!(!loading);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].title.contains("Currency"));
}

fn commit_settings_reload(brain: &mut BrainHost, state: LauncherState, plugins: Providers) {
    let ticket = brain.sender.reload_ticket();
    let staged = StagedCatalog {
        state,
        plugins,
        discovered: vec![],
        extension_files: None,
        favorites: None,
        auto_expand: vec![],
    };
    assert!(matches!(brain.commit_reload_staged(ticket, staged), IpcResponse::Ok { .. }));
}

#[test]
fn launcher_recorder_rejects_command_conflicts_before_saving() {
    let (mut brain, updates, _) = setup(false);
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::OpenSettings { session_id });
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    let launcher = list(&brain)
        .1
        .into_iter()
        .find(|row| row.actions[0].id.0 == "record-launcher")
        .unwrap();
    activate(&mut brain, &launcher, launcher.actions[0].id.clone());
    let snapshot = brain.state.snapshot();
    let panel = snapshot.action_panel.unwrap();
    assert_eq!(panel.recorder.unwrap().key, "general.hotkey");
    brain.handle_intent(UiIntent::EditShortcut {
        session_id: snapshot.session_id.unwrap(),
        revision: panel.revision,
        edit: cast_protocol::ShortcutEdit::Input("mod-shift-v".into()),
    });
    let editor = brain
        .state
        .snapshot()
        .action_panel
        .unwrap()
        .recorder
        .unwrap();
    assert!(editor.error.unwrap().contains("builtin.clipboard:history"));
}

#[test]
fn settings_shortcuts_open_an_action_catalog_and_escape_returns_to_settings() {
    let (mut brain, updates, _) = setup(false);
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::OpenSettings { session_id });
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    let command = list(&brain)
        .1
        .into_iter()
        .find(|row| row.actions[0].id.0 == "manage-shortcuts")
        .unwrap();
    activate(&mut brain, &command, command.actions[0].id.clone());
    assert_eq!(
        brain.state.active_search().unwrap().1.as_str(),
        "builtin.shortcuts"
    );
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    assert!(!list(&brain).1.is_empty());
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::Escape { session_id });
    assert_eq!(
        brain.state.active_search().unwrap().1.as_str(),
        "builtin.settings"
    );
    assert!(!list(&brain).1.is_empty());
}

#[test]
fn suggested_shortcuts_publish_the_destination_directly_from_hidden() {
    let (mut brain, updates, _) = setup(false);
    let config = AeroCastConfig::parse_for_profile(
        r#"
        [clipboard]
        enabled = true
        [plugins."builtin.todoist"]
        enabled = true
        [os.macos.hotkeys]
        "builtin.clipboard:history" = "cmd+opt+ctrl+c"
        "builtin.todoist:quick-add" = "cmd+opt+ctrl+t"
    "#,
        OsProfile::Macos,
    )
    .unwrap();
    let (state, plugins) = index_catalog(
        config,
        &brain.backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    brain.state = state;
    brain.plugins = plugins;
    brain.sender.simulate_awake();
    brain.init_history();
    for key in ["t", "c"] {
        assert!(!brain.state.is_visible());
        let chord = format!("hotkey:ctrl+opt+cmd+{key}");
        let response = brain.run_command(&chord, None);
        assert!(
            matches!(response, IpcResponse::Ok { .. }),
            "{chord}: {response:?}"
        );
        let snapshot = brain.mailbox.read_latest().1;
        match (key, snapshot.active_view) {
            ("t", Some(ViewNode::Form { fields, .. })) => {
                assert_eq!(fields.len(), 1);
                assert_eq!(fields[0].id, "text");
                assert!(fields[0].value.is_empty());
            }
            ("c", Some(ViewNode::List { .. })) => {
                assert_eq!(
                    brain.state.private_owner(),
                    Some(PluginId::new("builtin.clipboard"))
                );
                query(&mut brain, "typed while loading");
                updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
                assert!(matches!(brain.state.snapshot().active_view,
                    Some(ViewNode::List { query, .. }) if query == "typed while loading"));
            }
            _ => panic!("wrong initial view for {chord}"),
        }
        assert!(matches!(
            brain.run_command(&chord, None),
            IpcResponse::Ok { .. }
        ));
        assert_eq!(brain.state.snapshot().session_id, snapshot.session_id);
        brain.handle_ipc(IpcRequest::Hide, None, OsProfile::Macos);
    }
}

#[test]
fn provider_commands_filter_survives_disabling_the_selected_command() {
    let (mut brain, updates, _) = setup(true);
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::OpenSettings { session_id });
    let finish =
        |brain: &mut BrainHost| updates.recv_timeout(Duration::from_secs(3)).unwrap()(brain);
    finish(&mut brain);
    let action = ActionId("find-commands:builtin.files".into());
    let plugin = list(&brain)
        .1
        .into_iter()
        .find(|r| r.actions.iter().any(|a| a.id == action))
        .unwrap();
    activate(&mut brain, &plugin, action);
    finish(&mut brain);
    let key = "builtin.files:search";
    let commands = list(&brain).1;
    assert!(commands.iter().any(|r| r.subtitle.as_deref() == Some(key)));
    let mut config = brain.state.config().clone();
    config.search.disabled_commands.insert(key.into());
    let (staged, plugins) = index_catalog(
        config,
        &brain.backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Reload,
    )
    .unwrap();
    brain
        .state
        .install_catalog(staged, brain.now_monotonic(), brain.now_wall());
    brain.plugins = plugins;
    brain.publish_snapshot();
    finish(&mut brain);
    assert_eq!(
        brain.state.active_search().unwrap().2,
        "commands builtin.files: "
    );
    assert!(
        list(&brain)
            .1
            .iter()
            .any(|r| r.subtitle.as_deref() == Some(key) && r.actions[0].title == "Enable")
    );
}

#[test]
fn disabled_command_leaves_catalog_but_is_still_editable() {
    let (brain, _, _) = setup(true);
    let mut config = brain.state.config().clone();
    let id = "builtin.files:search";
    config.search.disabled_commands.insert(id.into());
    config.hotkeys.insert(id.into(), "ctrl-alt-mod-f".into());
    let (staged, plugins) = index_catalog(
        config,
        &brain.backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    assert!(
        !staged
            .catalog_entries()
            .any(|e| e.stable_key.as_str() == id)
    );
    assert!(!staged.hotkey_available(id));
    let settings = &plugins[&PluginId::new("builtin.settings")];
    let results = settings.search("commands disabled", 10, &|| false).unwrap();
    assert!(
        results
            .iter()
            .any(|r| r.payload["command"] == id && r.payload["current"] == "Off")
    );
}

#[test]
fn settings_appearance_search_routes_edits_and_clears_hints() {
    let (mut brain, updates, _) = setup(false);
    let session_id = brain.state.snapshot().session_id.unwrap();
    brain.handle_intent(UiIntent::OpenSettings { session_id });
    let settle = |brain: &mut BrainHost| {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(brain);
        list(brain).1
    };
    settle(&mut brain);
    query(&mut brain, "background");
    let rows = settle(&mut brain);
    assert_eq!(rows[0].title, "Background");
    activate(&mut brain, &rows[0], rows[0].actions[0].id.clone());
    assert!(settle(&mut brain).is_empty());
    assert!(matches!(brain.state.snapshot().active_view,
        Some(ViewNode::List { empty_state: Some(hint), .. }) if hint.description.contains("six hex")));
    query(&mut brain, "background #14161c");
    let rows = settle(&mut brain);
    assert_eq!(rows[0].accessories[0].text, "#14161C");
    assert_eq!(rows[0].actions[0].id.0, "background:#14161C");
    query(&mut brain, "Background Opacity");
    assert_eq!(settle(&mut brain)[0].title, "Background Opacity");
    query(&mut brain, "opacity 87");
    assert_eq!(settle(&mut brain)[0].actions[0].id.0, "opacity:87");
    query(&mut brain, "background nonexistent");
    assert!(settle(&mut brain).is_empty());
    assert!(matches!(brain.state.snapshot().active_view,
        Some(ViewNode::List { empty_state: Some(hint), .. }) if hint.title == "No results"));
}

#[test]
fn settings_lists_current_values_before_typing_and_after_clearing() {
    let (mut brain, updates, _) = setup(false);
    query(&mut brain, "AeroCast Settings");
    let command = list(&brain)
        .1
        .into_iter()
        .find(|row| row.stable_key.plugin_id() == Some("builtin.settings"))
        .unwrap();
    activate(&mut brain, &command, command.actions[0].id.clone());
    for q in [None, Some("default currency"), Some("")] {
        if let Some(text) = q {
            query(&mut brain, text);
        }
        assert!(list(&brain).2);
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
        let (_, rows, loading) = list(&brain);
        assert!(!loading);
        assert!(rows.iter().any(|r| r.title.contains("Currency")));
        assert_eq!(rows.len() == 1, q == Some("default currency"));
    }
}

struct InlineProbe<F>(Arc<dyn BuiltinPlugin>, F);

impl<F: Fn(&str) + Send + Sync> BuiltinPlugin for InlineProbe<F> {
    fn manifest(&self) -> PluginManifest {
        self.0.manifest()
    }

    fn inline_query(
        &self,
        q: &str,
        wall: SimWallTime,
    ) -> Option<cast_plugin_api::InlineProviderResult> {
        (self.1)(q);
        self.0.inline_query(q, wall)
    }
}

fn await_inline(brain: &mut BrainHost, updates: &Updates) -> ListItem {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let update = updates
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        update(brain);
        if let Some(top) = list(brain).1.into_iter().next()
            && top.id.0.starts_with("inline:")
        {
            return top;
        }
    }
}

#[test]
fn slow_inline_provider_cannot_stall_the_launcher() {
    let (mut brain, updates, _) = setup(false);
    let id = PluginId::new("builtin.calc");
    let mailbox = brain.mailbox.clone();
    let (entered, calls) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let probe = InlineProbe(brain.plugins[&id].clone(), move |q: &str| {
        let Some(ViewNode::List { query, .. }) = mailbox.read_latest().1.active_view else {
            panic!("missing first publish");
        };
        entered.send((q.to_owned(), query)).unwrap();
        if q == "6 * 7" {
            wait.lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
        }
    });
    brain.plugins.insert(id, Arc::new(probe));

    // A causal guard, independent of CI scheduler speed: even the first
    // provider instruction must see the new local snapshot in the mailbox.
    query(&mut brain, "6 * 7");
    let next = || calls.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(next(), ("6 * 7".into(), "6 * 7".into()));
    for text in ["2", "2+", "2+3"] {
        query(&mut brain, text);
    }
    assert!(calls.try_recv().is_err());
    release.send(()).unwrap();
    assert_eq!(next(), ("2+3".into(), "2+3".into()));
    assert_eq!(await_inline(&mut brain, &updates).title, "= 5");
    assert!(!list(&brain).1.iter().any(|r| r.title == "= 42"));
}

#[test]
fn inline_result_over_budget_is_discarded_even_when_ticket_stays_current() {
    let (mut brain, updates, _) = setup(false);
    let id = PluginId::new("builtin.calc");
    let budget = brain.state.config().plugins_runtime.inline_timeout_ms;
    let (started, running) = std::sync::mpsc::channel();
    let probe = InlineProbe(brain.plugins[&id].clone(), move |_: &str| {
        started.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(budget + 1));
    });
    brain.plugins.insert(id, Arc::new(probe));
    query(&mut brain, "6 * 7");
    running.recv_timeout(Duration::from_secs(3)).unwrap();
    // A fence on the same lane avoids racing the worker's deadline check.
    let (done, finished) = std::sync::mpsc::channel();
    brain.inline_with_budget(
        move |_| {
            done.send(()).unwrap();
            None::<()>
        },
        |_, _| unreachable!(),
    );
    finished.recv_timeout(Duration::from_secs(3)).unwrap();
    for update in updates.try_iter() {
        update(&mut brain);
    }
    assert!(!list(&brain).1.iter().any(|r| r.id.0.starts_with("inline:")));
}

#[test]
fn queued_inline_answers_require_a_live_query_and_unlocked_epoch() {
    let (mut brain, updates, _) = setup(false);
    query(&mut brain, "6 * 7");
    let late = updates.recv_timeout(Duration::from_secs(3)).unwrap();
    query(&mut brain, "Search Files");
    let local = brain.mailbox.read_latest();
    late(&mut brain);
    assert_eq!(brain.mailbox.read_latest(), local);

    query(&mut brain, "2+3");
    let late = updates.recv_timeout(Duration::from_secs(3)).unwrap();
    brain.sender.session_event(true, &brain.mailbox);
    // The watcher has purged the mailbox; the Brain hasn't processed the lock yet.
    late(&mut brain);
    assert!(!list(&brain).1.iter().any(|r| r.id.0.starts_with("inline:")));
    assert!(!brain.mailbox.read_latest().1.visible);
}

#[test]
fn returning_to_the_same_root_ticket_retires_old_inline_actions() {
    let (mut brain, updates, _) = setup(false);
    query(&mut brain, "6 * 7");
    let old = await_inline(&mut brain, &updates);
    let ticket = brain.state.active_root_query().unwrap().0;
    brain.state.push_search(
        PluginId::new("builtin.dictionary"),
        "Dictionary".into(),
    );
    brain.publish_snapshot();
    assert!(brain.state.active_root_query().is_none());
    brain.handle_intent(UiIntent::Escape {
        session_id: ticket.session_id(),
    });
    assert_eq!(brain.state.active_root_query().unwrap().0, ticket);
    assert!(!list(&brain).1.iter().any(|row| row.id == old.id));
    activate(&mut brain, &old, old.actions[0].id.clone());
    assert!(brain.state.is_visible());
    assert_ne!(await_inline(&mut brain, &updates).id, old.id);
}

/// Includes UI dispatch, the real bounded Brain queue, built-in catalog,
/// snapshot publication and mailbox readback, but not GPU painting or OS I/O.
/// Set CAST_KEYSTROKE_P99_US on a dedicated runner to enforce a limit.
#[test]
#[ignore = "cargo test --release -p cast-daemon keystroke_latency -- --ignored --nocapture"]
fn keystroke_latency() {
    let (mut brain, updates, _) = setup(false);
    query(&mut brain, "");
    let sender = brain.sender.clone();
    let ui = UiMailbox::new(brain.state.snapshot(), move |intent| sender.ui(intent));
    brain.mailbox = ui.clone();
    let session_id = brain.state.visible_session().unwrap();
    let frame_id = list(&brain).0;
    let (published, ready) = std::sync::mpsc::sync_channel(1);
    let owner = std::thread::spawn(move || {
        let mut previous = brain.state.active_root_query().unwrap().0;
        while let Ok(update) = updates.recv_timeout(Duration::from_secs(3)) {
            update(&mut brain);
            let Some((ticket, _)) = brain.state.active_root_query() else {
                break;
            };
            if previous != ticket {
                previous = ticket;
                published.send(()).unwrap();
            }
        }
    });
    let mut samples = Vec::new();
    let mut expected = "";
    let edits = ["s", "se", "sea", "se", "s", "", "é", "éd", "édi", "éd", "é", ""];
    for (n, query) in edits.into_iter().cycle().take(600).enumerate() {
        let intent = UiIntent::ReplaceQuery {
            session_id,
            frame_id,
            panel_revision: None,
            serial: n as u64 + 1,
            expected: expected.into(),
            query: query.into(),
            typed: query.starts_with(expected),
        };
        let start = Instant::now();
        ui.emit(intent);
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let (_, snapshot) = ui.read_latest();
        samples.push(start.elapsed());
        assert!(matches!(snapshot.active_view, Some(ViewNode::List { query: q, .. }) if q == query));
        expected = query;
    }
    ui.emit(UiIntent::BlurHide);
    owner.join().unwrap();
    samples.sort_unstable();
    let p99 = samples[samples.len() * 99 / 100 - 1];
    eprintln!(
        "UI → Brain → mailbox: median {:?}, p95 {:?}, p99 {p99:?}",
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100 - 1]
    );
    if let Ok(budget) = std::env::var("CAST_KEYSTROKE_P99_US") {
        let limit = Duration::from_micros(budget.parse().unwrap());
        assert!(p99 <= limit, "keystroke p99 {p99:?} exceeds {limit:?}");
    }
}

#[test]
fn inline_lock_checks_are_only_requested_for_relevant_intents() {
    let (mut brain, updates, _) = setup(false);
    let (tx, calls) = std::sync::mpsc::channel();
    for name in ["builtin.dictionary", "builtin.calc-history"] {
        let tx = tx.clone();
        let id = PluginId::new(name);
        let probe = InlineProbe(brain.plugins[&id].clone(), move |_: &str| tx.send(name).unwrap());
        brain.plugins.insert(id, Arc::new(probe));
    }
    query(&mut brain, "6 * 7");
    assert_eq!(await_inline(&mut brain, &updates).title, "= 42");
    assert!(calls.try_recv().is_err());
    query(&mut brain, "DEFINE ephemeral");
    assert!(await_inline(&mut brain, &updates).title.contains("ephemeral"));
    assert_eq!(calls.try_recv().unwrap(), "builtin.dictionary");
    query(&mut brain, "(ANS)+1");
    assert_eq!(calls.recv_timeout(Duration::from_secs(3)).unwrap(), "builtin.calc-history");
}

#[test]
fn only_accepted_calculations_enter_history_and_lock_resets_ans() {
    let (mut brain, updates, _) = setup(false);
    query(&mut brain, "6 * 7");
    assert_eq!(await_inline(&mut brain, &updates).title, "= 42");
    let history = brain.plugins[&PluginId::new("builtin.calc-history")].clone();
    assert!(history.inline_query("ans", SimWallTime(9)).is_none());
    query(&mut brain, "6 * 7");
    let answer = await_inline(&mut brain, &updates);
    assert_eq!(answer.title, "= 42");
    activate(&mut brain, &answer, answer.actions[0].id.clone());
    brain.state.show(None, SimInstant(10), SimWallTime(10));
    query(&mut brain, "ans+1");
    assert_eq!(await_inline(&mut brain, &updates).title, "= 43");
    brain.lock_for_test();
    assert!(history.inline_query("ans", SimWallTime(11)).is_none());
}

#[test]
fn file_frame_opens_before_the_next_keystroke() {
    let (mut brain, _updates, _) = setup(true);
    let (root, items, _) = list(&brain);
    let command = items
        .iter()
        .find(|i| i.stable_key.as_str() == "builtin.files:search")
        .unwrap();
    activate(&mut brain, command, command.actions[0].id.clone());
    brain.handle_intent(UiIntent::EditQuery {
        session_id: brain.state.snapshot().session_id.unwrap(),
        frame_id: root,
        panel: false,
        insert: Some("doc".into()),
    });
    assert_eq!(brain.state.active_search().map(|s| s.2), Some("doc"));
}

#[test]
fn panel_opened_search_accepts_edits_from_the_last_painted_panel() {
    let (mut brain, _, _) = setup(true);
    let session_id = brain.state.snapshot().session_id.unwrap();
    let frame_id = list(&brain).0;
    brain.handle_intent(UiIntent::ToggleActionPanel {
        session_id,
        frame_id,
    });
    let panel = brain.state.snapshot().action_panel.unwrap();
    brain.handle_intent(panel.run_selected(session_id).unwrap());
    brain.handle_intent(UiIntent::EditQuery {
        session_id,
        frame_id,
        panel: true,
        insert: Some("doc".into()),
    });
    assert_eq!(brain.state.active_search().map(|s| s.2), Some("doc"));
}

#[test]
fn files_rapid_edits_target_the_search_frame() {
    let (mut brain, updates, _) = setup(true);
    enter(&mut brain, &updates);
    let session_id = brain.state.snapshot().session_id.unwrap();
    let frame_id = list(&brain).0;
    for text in ["a", "b", "文"] {
        brain.handle_intent(UiIntent::EditQuery {
            session_id,
            frame_id,
            panel: false,
            insert: Some(text.into()),
        });
    }
    assert_eq!(brain.state.active_search().unwrap().2, "ab文");
}

#[test]
fn files_oversized_edit_never_enters_snapshot_or_pending_work() {
    let (mut b, updates, _) = setup(true);
    enter(&mut b, &updates);
    query(&mut b, &"é".repeat(512));
    assert_eq!(b.state.active_search().unwrap().2.len(), 1024);
    query(&mut b, &"é".repeat(513));
    assert!(b.state.active_search().unwrap().2.len() <= 1024);
    assert!(!list(&b).2);
    let Some(ViewNode::List {
        query,
        empty_state: Some(empty),
        ..
    }) = b.state.snapshot().active_view
    else {
        panic!()
    };
    assert!(query.len() <= 1024);
    assert_eq!(empty.title, "Search failed");
}

#[test]
fn files_queued_open_is_cancelled_on_lock_and_reload() {
    for lock in [true, false] {
        let (mut b, updates, mock) = setup(true);
        let _dir = fixture_files(&mock, &["secret"]);
        enter(&mut b, &updates);
        query(&mut b, "secret");
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
        let item = list(&b).1.remove(0);
        let (release, wait) = std::sync::mpsc::channel();
        b.workers
            .enqueue_for_test(move || wait.recv_timeout(Duration::from_secs(2)).unwrap());
        activate(&mut b, &item, item.actions[0].id.clone());
        if lock {
            b.lock_for_test();
        } else {
            b.workers.invalidate();
            let (new, _, _) = setup(false);
            b.state
                .install_catalog(new.state, SimInstant(1), SimWallTime(1));
        }
        let (done, finished) = std::sync::mpsc::channel();
        b.workers.enqueue_for_test(move || done.send(()).unwrap());
        release.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(mock.opened.lock().unwrap().is_empty());
    }
}

#[test]
fn files_disabled_removes_command() {
    let (b, _, _) = setup(false);
    assert!(!b.plugins.contains_key(&PluginId::new("builtin.files")));
    assert!(!list(&b).1.iter().any(|i| i.title == "Search Files"));
}

#[test]
fn files_select_duplicate_basename_and_copy_exact_path_via_action_panel() {
    let (mut b, updates, mock) = setup(true);
    let dir = fixture_files(&mock, &["a/name", "二/name"]);
    enter(&mut b, &updates);
    query(&mut b, "name");
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    let snap = b.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List {
        frame_id, view_gen, ..
    }) = snap.active_view
    else {
        panic!()
    };
    b.handle_intent(UiIntent::MoveSelection {
        session_id,
        frame_id,
        view_gen,
        delta: 1,
    });
    b.handle_intent(UiIntent::ToggleActionPanel {
        session_id,
        frame_id,
    });
    query(&mut b, "interrupted");
    assert_eq!(b.state.active_search().unwrap().2, "name");
    b.handle_intent(UiIntent::ActionPanelMove {
        session_id,
        delta: 1,
    });
    b.handle_intent(
        b.state
            .snapshot()
            .action_panel
            .unwrap()
            .run_selected(session_id)
            .unwrap(),
    );
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    assert!(!b.state.is_visible());
    assert!(mock.opened.lock().unwrap().is_empty());
    let deadline = Instant::now() + Duration::from_secs(2);
    while mock.clipboard.lock().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        mock.clipboard.lock().unwrap().as_deref(),
        dir.path().join("二/name").to_str()
    );
}

#[test]
fn files_reject_double_completion_and_foreign_or_destructive_rows() {
    let (mut b, updates, _) = setup(true);
    enter(&mut b, &updates);
    query(&mut b, "test");
    let (ticket, owner, _) = b.state.active_search().unwrap();
    let mut foreign = b.plugins[owner].root_items().remove(0);
    let mut destructive = foreign.clone();
    foreign.plugin_id = PluginId::new("builtin.apps");
    destructive.actions[0].destructive = true;
    assert!(
        b.state
            .finish_search(ticket, Ok(vec![foreign, destructive]))
    );
    assert!(list(&b).1.is_empty());
    assert!(!b.state.finish_search(ticket, Err("stale error".into())));
    assert!(b.state.assert_invariants().is_ok());
}

#[test]
fn files_ipc_hide_invalidates_even_a_queued_completion() {
    let (mut b, updates, mock) = setup(true);
    let _dir = fixture_files(&mock, &["secret"]);
    enter(&mut b, &updates);
    query(&mut b, "secret");
    let late = updates.recv_timeout(Duration::from_secs(2)).unwrap();
    b.handle_ipc(IpcRequest::Hide, None, OsProfile::Macos);
    b.handle_ipc(IpcRequest::Show, None, OsProfile::Macos);
    let before = b.state.snapshot();
    late(&mut b);
    assert_eq!(before, b.state.snapshot());
    assert_eq!(b.state.active_root_query().unwrap().1, "");
}

#[test]
fn files_pending_result_dropped_on_catalog_reload() {
    let (mut b, updates, mock) = setup(true);
    let _dir = fixture_files(&mock, &["secret"]);
    enter(&mut b, &updates);
    query(&mut b, "secret");
    let late = updates.recv_timeout(Duration::from_secs(2)).unwrap();
    let (disabled, _, _) = setup(false);
    b.state
        .install_catalog(disabled.state, SimInstant(1), SimWallTime(1));
    let before = b.state.snapshot();
    late(&mut b);
    assert_eq!(b.state.snapshot(), before);
}

#[test]
fn files_blank_and_invalid_query_leave_no_actionable_rows() {
    let (mut b, updates, _) = setup(true);
    enter(&mut b, &updates);
    query(&mut b, "   ");
    assert!(!list(&b).2);
    assert!(updates.try_recv().is_err());
    query(&mut b, "bad\0query");
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    assert!(!list(&b).2);
    assert!(list(&b).1.is_empty());
    let Some(ViewNode::List {
        empty_state: Some(empty),
        ..
    }) = b.state.snapshot().active_view
    else {
        panic!()
    };
    assert_eq!(empty.title, "Search failed");
}

#[test]
fn files_latest_only_stale_activation_rejected_and_opens_exact_path() {
    let (mut b, updates, mock) = setup(true);
    let dir = fixture_files(&mock, &["old", "new file"]);
    enter(&mut b, &updates);
    query(&mut b, "old");
    assert!(list(&b).2);
    let stale = updates.recv_timeout(Duration::from_secs(2)).unwrap();
    for n in 0..150 {
        query(&mut b, &format!("unused{n}"));
    }
    query(&mut b, "new");
    stale(&mut b);
    assert!(list(&b).1.is_empty());
    while list(&b).2 {
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    }
    let old_item = list(&b).1.remove(0);
    assert_eq!(old_item.title, "new file");
    query(&mut b, "old");
    assert!(list(&b).1.is_empty());
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    let item = list(&b).1.remove(0);
    activate(&mut b, &old_item, old_item.actions[0].id.clone());
    activate(&mut b, &item, ActionId("forged".into()));
    activate(&mut b, &item, item.actions[0].id.clone());
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut b);
    assert_eq!(
        *mock.opened.lock().unwrap(),
        [dir.path().join("old").to_str().unwrap()]
    );
    assert!(!b.state.is_visible());
}

#[test]
fn files_escape_clears_then_pops_and_late_results_cannot_cross_frames_or_lock() {
    let (mut b, updates, _) = setup(true);
    let root = list(&b).0;
    let session_id = b.state.snapshot().session_id.unwrap();
    enter(&mut b, &updates);
    query(&mut b, "a");
    let stale = updates.recv_timeout(Duration::from_secs(2)).unwrap();
    b.handle_intent(UiIntent::Escape { session_id });
    assert!(list(&b).1.is_empty() && !list(&b).2);
    b.handle_intent(UiIntent::Escape { session_id });
    assert_eq!(list(&b).0, root);
    assert_eq!(b.state.active_root_query().unwrap().1, "Search Files");
    enter(&mut b, &updates);
    query(&mut b, "a");
    stale(&mut b);
    assert!(list(&b).2);
    let late = updates.recv_timeout(Duration::from_secs(2)).unwrap();
    b.state.on_session_locked();
    late(&mut b);
    assert!(!b.state.is_visible());
    assert!(b.state.assert_invariants().is_ok());
}
