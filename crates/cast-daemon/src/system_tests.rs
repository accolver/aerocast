use super::system::*;
use cast_platform::system::*;

#[test]
fn root_activation_reaches_worker_picker_and_unsupported_backend_fails_closed() {
    use super::*;
    use cast_protocol::{ActionId, ViewNode};
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let cfg =
        AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos).unwrap();
    let (mut state, plugins) = index_catalog(cfg, &backend, vec![], &HashMap::new()).unwrap();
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
    brain.handle_intent(UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: row.id.clone(),
        action_id: ActionId("run".into()),
    });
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
    brain.handle_intent(UiIntent::ActionPanelRunSelected { session_id });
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
    let options = process_choices(rows);
    assert_eq!(options.len(), 2);
    for ((title, action), want) in options.into_iter().zip([Signal::Term, Signal::Kill]) {
        for field in ["42", "demo", "12.4%", "2 MiB"] {
            assert!(title.contains(field), "{title}");
        }
        assert!(matches!(action,SystemAction::Signal(p,s) if p.pid==42 && s==want));
    }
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
