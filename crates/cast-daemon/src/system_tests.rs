use super::system::*;
use cast_platform::system::*;

#[test]
fn staged_reload_loses_to_newer_commit_and_lock_unlock() {
    use super::*;
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let catalog = |count| {
        index_catalog(
            AeroCastConfig::parse_for_profile(
                &format!("[scripts]\ndirectories=[]\n[search]\nmax-results={count}"),
                OsProfile::Macos,
            )
            .unwrap(),
            &backend,
            vec![],
            &HashMap::new(),
            CatalogLoad::Reload,
        )
        .unwrap()
    };
    let (state, plugins) = catalog(12);
    let (sender, updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        backend: backend.clone(),
        boot_instant: Instant::now(),
        state,
        plugins,
        workers: Workers::new(&sender, store.clone()),
        store,
        sender: sender.clone(),
    };
    let expired = sender.reload_ticket();
    let staged = catalog(15);
    sender.request_with_timeout(std::time::Duration::ZERO, move |host| {
        host.commit_reload(expired, staged)
    });
    updates.try_recv().unwrap()(&mut brain);
    assert_eq!(brain.state.config().search.max_results, 12);
    let old = sender.reload_ticket();
    let slow = catalog(15);
    assert!(matches!(
        brain.commit_reload(sender.reload_ticket(), catalog(20)),
        IpcResponse::Ok { .. }
    ));
    assert!(matches!(
        brain.commit_reload(old, slow),
        IpcResponse::Error { .. }
    ));
    assert_eq!(brain.state.config().search.max_results, 20);
    let pending = sender.reload_ticket();
    sender.session_event(true, &brain.mailbox);
    sender.session_event(false, &brain.mailbox);
    assert!(matches!(
        brain.commit_reload(pending, catalog(19)),
        IpcResponse::Error { .. }
    ));
    for _ in 0..2 {
        updates.recv().unwrap()(&mut brain);
    }
    assert!(matches!(
        brain.commit_reload(pending, catalog(21)),
        IpcResponse::Error { .. }
    ));
    assert_eq!(brain.state.config().search.max_results, 20);
    // A pending local edit must not be replaced by an older staged database snapshot.
    let db = brain.store.clone();
    let blocked = db.lock().unwrap();
    brain.apply_effects(vec![CoreEffect::SaveFavorites(vec![
        "builtin.system:open-config".into(),
    ])]);
    let result = brain.commit_reload(sender.reload_ticket(), catalog(25));
    drop(blocked);
    assert!(matches!(result, IpcResponse::Error { .. }));
}

#[cfg(target_os = "linux")]
#[test]
fn linux_launcher_hotkey_is_rebound_on_reload() {
    use super::*;
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let catalog = |hotkey: &str| {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.general.hotkey = hotkey.into();
        index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Reload).unwrap()
    };
    let (state, plugins) = catalog("alt-space");
    let (sender, _updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        backend: backend.clone(),
        boot_instant: Instant::now(),
        state,
        plugins,
        workers: Workers::new(&sender, store.clone()),
        store,
        sender: sender.clone(),
    };
    let response = brain.commit_reload(sender.reload_ticket(), catalog("mod-space"));
    assert!(matches!(response, IpcResponse::Ok { .. }));
    assert_eq!(brain.state.config().general.hotkey, "mod-space");
}

#[test]
fn lock_success_needs_fresh_positive_watcher_evidence() {
    use super::*;
    let (sender, _updates) = BrainSender::channel(0);
    let mailbox = UiMailbox::new(cast_protocol::UiSnapshot::hidden(0), |_| {});
    let brief = std::time::Duration::from_millis(5);
    assert!(sender.await_lock(0, brief, &|| false).is_err());
    sender.session_observation(None, &mailbox);
    assert!(
        sender.await_lock(0, brief, &|| false).is_err(),
        "bus loss isn't proof"
    );
    sender.session_observation(Some(false), &mailbox);
    sender.session_observation(Some(true), &mailbox);
    assert!(sender.await_lock(2, brief, &|| true).is_ok());
    sender.session_observation(Some(false), &mailbox);
    assert!(sender.await_lock(4, brief, &|| false).is_err());
    // Transition racing the worker's cancellation read is evidence too.
    assert!(
        sender
            .await_lock(4, brief, &|| {
                sender.session_observation(Some(true), &mailbox);
                true
            })
            .is_ok()
    );
}

#[test]
fn root_activation_reaches_worker_picker_and_unsupported_backend_fails_closed() {
    use super::*;
    use cast_protocol::{ActionId, ViewNode};
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let cfg =
        AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos).unwrap();
    let (mut state, plugins) =
        index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let session_id = state.snapshot().session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = state.snapshot().active_view else {
        panic!()
    };
    let (sender, updates) = BrainSender::channel(0);
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        backend,
        boot_instant: Instant::now(),
        state,
        plugins,
        workers: Workers::new(&sender, store.clone()),
        store,
        sender,
    };
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "Volume Control".into(),
    });
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!()
    };
    let row = sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|r| r.title == "Volume Control")
        .unwrap();
    let activate = UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: row.id.clone(),
        action_id: ActionId("run".into()),
    };
    brain.handle_intent(activate.clone());
    let late = updates
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    brain.handle_intent(activate);
    late(&mut brain);
    assert!(brain.state.snapshot().action_panel.is_none());
    updates
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()(&mut brain);
    assert_eq!(
        brain.state.snapshot().action_panel.unwrap().actions.len(),
        101
    );
    brain.handle_intent(UiIntent::ActionPanelQueryChanged {
        session_id,
        query: "37%".into(),
    });
    brain.handle_intent(
        brain
            .state
            .snapshot()
            .action_panel
            .unwrap()
            .run_selected(session_id)
            .unwrap(),
    );
    updates
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap()(&mut brain);
    assert_eq!(
        brain.state.snapshot().toast.unwrap().title,
        "System controls unavailable"
    );
}

#[test]
fn editor_treats_paths_and_quoted_arguments_as_data() {
    let cmd = editor(
        r#""/opt/My Editor" --wait "two words""#,
        "/tmp/$(oops) file".as_ref(),
    )
    .unwrap();
    assert_eq!(cmd.get_program(), "/opt/My Editor");
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        ["--wait", "two words", "/tmp/$(oops) file"]
    );
    for bad in ["", "  ", "'oops", "\"\""] {
        assert!(editor(bad, "x".as_ref()).is_err());
    }
}
#[test]
fn process_menu_displays_metrics_and_keeps_identity_for_both_signals() {
    let rows = parse_ps("42 12.4 2048 Sat Dec 26 21:03:00 2026 demo\n");
    let options = process_choices(rows, cast_platform::OsProfile::LinuxX11);
    assert_eq!(options.len(), 2);
    for ((title, action), want) in options.into_iter().zip([Signal::Term, Signal::Kill]) {
        for field in ["42", "demo", "12.4%", "2 MiB"] {
            assert!(title.contains(field), "{title}");
        }
        assert!(matches!(action,SystemAction::Signal(p,s) if p.pid==42 && s==want));
    }
}

#[test]
fn windows_quit_choices_identify_the_app_and_keep_the_creation_time() {
    let rows = parse_ps("42 0.0 0 Sat Dec 26 21:03:00 2026 demo.exe\n");
    let id = rows[0].id.clone();
    let options = process_choices(rows, cast_platform::OsProfile::Windows);
    assert_eq!(
        options,
        [
            ("Quit · demo.exe · PID 42".into(), SystemAction::Signal(id.clone(), Signal::Term)),
            ("Force Quit · demo.exe · PID 42".into(), SystemAction::Signal(id, Signal::Kill)),
        ]
    );
}

#[test]
fn exported_doctor_data_is_private_create_only_and_verbatim() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dest = temp.path().join("doctor.json");
    let data = serde_json::json!({"apps_discovered":1});
    write_report(&dest, &data).unwrap();
    assert_eq!(
        std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(write_report(&dest, &serde_json::Value::Null).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&dest).unwrap()).unwrap(),
        data
    );
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&dest, &link).unwrap();
    assert!(write_report(&link, &data).is_err());
}
