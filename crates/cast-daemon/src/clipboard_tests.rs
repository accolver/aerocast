#[test]
fn clipboard_launcher_private_search_copy_and_purge() {
    use cast_platform::{ClipboardCapture, ClipboardSensitivity};
    use cast_protocol::{ActionId, ViewNode};
    let (sender, updates) = BrainSender::channel(0);
    sender.monitored.store(true, Ordering::Release);
    let mock = Arc::new(MockPlatformBackend::default());
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::parse_for_profile(
            "[clipboard]\nenabled=true\n[hotkeys]\n'builtin.clipboard:paste-next'='ctrl-alt-j'",
            OsProfile::LinuxX11,
        ).unwrap(),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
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
    assert!(brain.private_history_command("hotkey:ctrl-alt-j"));
    assert!(brain.private_history_command("builtin.clipboard:paste-next#paste-next"));
    assert!(brain.private_history_command("context:[builtin.clipboard]reset-sequence"));
    assert!(!brain.private_history_command("builtin.clipboard:history"));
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
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "private".into(),
    });
    next(&mut brain);
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{sections,..}) if sections[0].items[0].actions.iter().any(|a|a.id.0=="unpin"))
    );
    brain.capture_history(ClipboardCapture {
        text: "second private phrase".into(),
        source_app_id: Some("editor".into()),
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    });
    brain.handle_intent(activate("unpin"));
    next(&mut brain);
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{sections,selected_index:Some(1),..}) if sections[0].items[1].id==row.id)
    );
    brain.handle_intent(activate("preview"));
    next(&mut brain);
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::Detail{markdown,..}) if markdown=="visible private phrase")
    );
    brain.handle_intent(UiIntent::Escape { session_id });
    brain.handle_intent(activate("copy"));
    let late_copy = updates.recv_timeout(Duration::from_secs(3)).unwrap();
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "visible".into(),
    });
    late_copy(&mut brain);
    assert!(brain.state.is_visible());
    assert!(mock.clipboard.lock().unwrap().is_none());
    *mock.fail_clipboard_write.lock().unwrap() = true;
    brain.handle_intent(activate("copy"));
    next(&mut brain);
    next(&mut brain);
    assert!(brain.state.is_visible());
    assert_eq!(
        brain.state.snapshot().toast.unwrap().title,
        "Clipboard write failed"
    );
    assert!(brain.state.snapshot().hud.is_none());
    assert!(mock.clipboard.lock().unwrap().is_none());
    *mock.fail_clipboard_write.lock().unwrap() = false;
    // Revoke a copy after decryption but before the clipboard worker runs.
    let (release, blocked) = sync_channel(1);
    brain.workers.clipboard.send(Box::new(move || {
        blocked.recv().unwrap();
    })).unwrap();
    brain.handle_intent(activate("copy"));
    next(&mut brain);
    brain.handle_intent(UiIntent::QueryChanged {
        session_id, frame_id, query: "visible private".into(),
    });
    release.send(()).unwrap();
    let (finished, barrier) = sync_channel(1);
    brain.workers.clipboard.send(Box::new(move || finished.send(()).unwrap())).unwrap();
    barrier.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(mock.clipboard.lock().unwrap().is_none());
    brain.handle_intent(activate("copy"));
    next(&mut brain);
    assert!(
        brain.state.is_visible(),
        "must wait for write acknowledgement"
    );
    let (done, wait) = sync_channel(1);
    brain
        .workers
        .clipboard
        .send(Box::new(move || done.send(()).unwrap()))
        .unwrap();
    wait.recv_timeout(Duration::from_secs(3)).unwrap();
    next(&mut brain);
    assert!(!brain.state.is_visible());
    assert_eq!(
        mock.clipboard.lock().unwrap().as_deref(),
        Some("visible private phrase")
    );
    // Command bindings use the same activation path as Enter. A failed
    // clipboard write must leave the newest item at the head of the sequence.
    for (op, fail, expected) in [
        ("paste-next", true, "visible private phrase"),
        ("paste-next", false, "second private phrase"),
        ("reset-sequence", false, "second private phrase"),
        ("paste-next", false, "second private phrase"),
        ("paste-next", false, "visible private phrase"),
    ] {
        *mock.fail_clipboard_write.lock().unwrap() = fail;
        assert!(matches!(
            brain.run_command(&format!("builtin.clipboard:{op}"), None),
            IpcResponse::Ok { .. }
        ));
        next(&mut brain);
        if op == "paste-next" {
            next(&mut brain);
        }
        assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some(expected));
    }
    sender.session_event(true, &mailbox);
    next(&mut brain);
    assert_eq!(mailbox.read_latest().1, UiSnapshot::hidden(1));
    assert!(brain.state.clipboard_entries().is_empty());
}

#[test]
fn sleep_ack_waits_for_purge_and_monitor_loss_revokes_access() {
    use cast_platform::{SleepEvent::*, clipboard::Watch};
    let (sender, updates) = BrainSender::channel(0);
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (state, plugins) = index_catalog(
        AeroCastConfig::parse_for_profile("[clipboard]\nenabled=true", OsProfile::LinuxX11)
            .unwrap(),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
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
    let next = |brain: &mut BrainHost| updates.recv_timeout(Duration::from_secs(2)).unwrap()(brain);
    brain.init_history();
    assert!(brain.workers.history.policy().is_none());
    sender.power_event(Awake, false, &mailbox, sync_channel(1).0);
    next(&mut brain);
    assert!(brain.workers.history.policy().is_some());
    let (ack, done) = sync_channel(1);
    sender.power_event(Preparing, false, &mailbox, ack);
    assert!(brain.workers.history.policy().is_none());
    assert!(done.try_recv().is_err());
    next(&mut brain);
    assert!(brain.state.is_locked());
    next(&mut brain);
    done.recv_timeout(Duration::from_secs(2)).unwrap();
    sender.power_event(Awake, false, &mailbox, sync_channel(1).0);
    next(&mut brain);
    assert!(brain.workers.history.policy().is_some());
    sender.power_event(Unavailable, false, &mailbox, sync_channel(1).0);
    next(&mut brain);
    next(&mut brain);
    assert!(!brain.state.is_locked());
    assert!(brain.workers.history.policy().is_none());
}
