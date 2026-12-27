use super::*;
use cast_platform::MockPlatformBackend;
use cast_protocol::ViewNode;
use std::time::Duration;

#[test]
fn emoji_through_default_catalog_worker_clipboard_and_sqlite() {
    let mock = Arc::new(MockPlatformBackend::default());
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let catalog = |enabled| {
        let cfg = AeroCastConfig::parse_for_profile(
            &format!("[scripts]\ndirectories=[]\n[plugins.\"builtin.emoji\"]\nenabled={enabled}"),
            OsProfile::Macos,
        )
        .unwrap();
        index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap()
    };
    let id = PluginId::new("builtin.emoji");
    assert!(!catalog(false).1.contains_key(&id));
    let (mut state, plugins) = catalog(true);
    assert!(plugins.contains_key(&id));
    state.show(None, SimInstant(0), SimWallTime(0));
    let (sender, updates) = BrainSender::channel(0);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let store = Arc::new(Mutex::new(Some(Store::open(&path).unwrap())));
    let mut brain = BrainHost {
        mailbox: UiMailbox::new(state.snapshot(), |_| {}),
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        sender: sender.clone(),
        state,
        plugins,
        store: store.clone(),
        backend,
    };
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    let timeout = Duration::from_secs(5);
    sender.ui(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "emoji 👩🏽‍💻".into(),
    });
    updates.recv_timeout(timeout).unwrap()(&mut brain);
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!()
    };
    let item = &sections[0].items[0];
    assert_eq!(item.stable_key.plugin_id(), Some(id.as_str()));
    assert_eq!(item.actions[0].id.0, "copy");
    assert!(item.title.contains("👩🏽‍💻"));
    let activate = UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: item.id.clone(),
        action_id: item.actions[0].id.clone(),
    };
    sender.ui(activate.clone());
    updates.recv_timeout(timeout).unwrap()(&mut brain);
    let late = updates.recv_timeout(timeout).unwrap();
    brain.handle_intent(activate);
    late(&mut brain);
    assert!(brain.state.is_visible(), "superseded copy hid the newer activation");
    updates.recv_timeout(timeout).unwrap()(&mut brain);
    assert!(!brain.state.is_visible());
    // FIFO barriers ensure writes completed without time-based guesses.
    for lane in [&brain.workers.clipboard, &brain.workers.storage] {
        let (tx, rx) = sync_channel(1);
        lane.send(Box::new(move || tx.send(()).unwrap())).unwrap();
        rx.recv_timeout(timeout).unwrap();
    }
    assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some("👩🏽‍💻"));
    let records = Store::open(&path).unwrap().load_frecency().unwrap();
    assert_eq!(records[&item.stable_key].0, 2.);
}
