#[test]
fn clipboard_launcher_private_search_copy_and_purge() {
    use cast_platform::{ClipboardCapture, ClipboardSensitivity};
    use cast_protocol::{ActionId, ViewNode};
    let (sender, updates) = BrainSender::channel(0);
    let mock = Arc::new(MockPlatformBackend::default());
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
        &backend,
        vec![],
        &HashMap::new(),
    )
    .unwrap();
    state.show(None, SimInstant(0), SimWallTime(0));
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox: mailbox.clone(),
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender: sender.clone(),
    };
    brain.init_history();
    for (text, source, sensitivity) in [
        ("hidden", "BiTwArDeN", ClipboardSensitivity::Normal),
        ("secret", "editor", ClipboardSensitivity::Concealed),
        (
            "visible private phrase",
            "editor",
            ClipboardSensitivity::Normal,
        ),
    ] {
        brain.capture_history(ClipboardCapture {
            text: text.into(),
            source_app_id: Some(source.into()),
            sensitivity,
            echo_nonce: None,
        });
    }
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "cb".into(),
    });
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!()
    };
    let cmd = &sections[0].items[0];
    assert_eq!(cmd.stable_key.as_str(), "builtin.clipboard:history");
    brain.handle_intent(UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: cmd.id.clone(),
        action_id: cmd.actions[0].id.clone(),
    });
    let next = |brain: &mut BrainHost| updates.recv_timeout(Duration::from_secs(3)).unwrap()(brain);
    next(&mut brain);
    let Some(ViewNode::List {
        frame_id, sections, ..
    }) = brain.state.snapshot().active_view
    else {
        panic!()
    };
    assert_eq!(sections[0].items.len(), 1);
    let row = &sections[0].items[0];
    assert!(row.title.contains("visible private"));
    assert!(!row.id.0.contains("private"));
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "absent".into(),
    });
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{sections,..}) if sections.is_empty())
    );
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "PHRASE".into(),
    });
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{detail_pane:Some(p),..}) if p.metadata.iter().any(|m|m.value.ends_with("3 words")))
    );
    let activate = |action: &str| UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: row.id.clone(),
        action_id: ActionId(action.into()),
    };
    brain.handle_intent(activate("delete"));
    assert!(brain.state.snapshot().confirmation.is_some());
    brain.handle_intent(UiIntent::Escape { session_id });
    brain.handle_intent(activate("pin"));
    next(&mut brain);
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{sections,..}) if sections[0].items[0].actions.iter().any(|a|a.id.0=="unpin"))
    );
    brain.handle_intent(activate("preview"));
    next(&mut brain);
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::Detail{markdown,..}) if markdown=="visible private phrase")
    );
    brain.handle_intent(UiIntent::Escape { session_id });
    brain.handle_intent(activate("copy"));
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "visible".into(),
    });
    next(&mut brain);
    assert!(brain.state.is_visible());
    assert!(mock.clipboard.lock().unwrap().is_none());
    brain.handle_intent(activate("copy"));
    next(&mut brain);
    let (done, wait) = sync_channel(1);
    brain
        .workers
        .clipboard
        .send(Box::new(move || done.send(()).unwrap()))
        .unwrap();
    wait.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        mock.clipboard.lock().unwrap().as_deref(),
        Some("visible private phrase")
    );
    sender.session_event(true, &mailbox);
    next(&mut brain);
    assert_eq!(mailbox.read_latest().1, UiSnapshot::hidden(1));
    assert!(brain.state.clipboard_entries().is_empty());
}
