use super::*;
use cast_protocol::{FrameId, SessionId};

#[test]
fn quick_add_publishes_a_form_before_any_worker_reply_and_preserves_the_draft() {
    use cast_protocol::ViewNode;
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let config = AeroCastConfig::parse_for_profile(
        "[plugins.\"builtin.todoist\"]\nenabled=true\n[os.macos.hotkeys]\n\"builtin.todoist:quick-add\"=\"cmd+opt+ctrl+t\"",
        OsProfile::Macos,
    ).unwrap();
    let (state, plugins) = index_catalog(
        config,
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    let (sender, _updates) = BrainSender::channel(0);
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
    let result = brain.run_command("hotkey:ctrl+opt+cmd+t", None);
    assert!(matches!(result, IpcResponse::Ok { .. }), "{result:?}");
    let snapshot = brain.mailbox.read_latest().1;
    let session_id = snapshot.session_id.unwrap();
    let Some(ViewNode::Form { frame_id, .. }) = snapshot.active_view else {
        panic!("expected form")
    };
    brain.handle_intent(UiIntent::FormEditField {
        session_id,
        frame_id,
        field_id: "text".into(),
        value: "Call Sam tomorrow".into(),
    });
    brain.complete_outcome(
        PluginId::new("builtin.todoist"),
        None,
        PluginActionOutcome::FormValidationErrors(std::collections::BTreeMap::from([(
            "text".into(),
            "Offline".into(),
        )])),
        false,
        Some((session_id, frame_id)),
        None,
    );
    let Some(ViewNode::Form { fields, .. }) = brain.mailbox.read_latest().1.active_view else {
        panic!("expected draft")
    };
    assert_eq!(fields[0].value, "Call Sam tomorrow");
}

#[test]
fn repeated_return_is_ignored_only_while_the_same_todoist_form_is_pending() {
    let (sender, _updates) = BrainSender::channel(0);
    let mut workers = Workers::new(&sender, Arc::new(Mutex::new(None)));
    let guard = Arc::new((SessionId(7), FrameId(11)));
    workers.pending_todoist = Arc::downgrade(&guard);
    let submit = |session_id, frame_id| UiIntent::FormSubmit {
        session_id: SessionId(session_id),
        frame_id: FrameId(frame_id),
    };
    assert!(workers.repeats_todoist_submit(&submit(7, 11)));
    assert!(!workers.repeats_todoist_submit(&submit(8, 11)));
    assert!(!workers.repeats_todoist_submit(&submit(7, 12)));
    drop(guard);
    assert!(!workers.repeats_todoist_submit(&submit(7, 11)));
}
