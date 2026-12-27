use super::*;
use cast_platform::{BackendCapabilities, MockPlatformBackend};
use cast_protocol::ViewNode;
use std::time::Duration;

fn activate(
    text: &str,
    paste: bool,
) -> (
    BrainHost,
    std::sync::mpsc::Receiver<Update>,
    Arc<MockPlatformBackend>,
) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.toml");
    std::fs::write(
        &file,
        format!("[[snippets]]\nid='hello'\nname='ZyxSnippet'\ntext='{text}'"),
    )
    .unwrap();
    let config = AeroCastConfig::parse_for_profile(
        &format!(
            "[scripts]\ndirectories=[]\n[snippets]\nfile='{}'",
            file.display()
        ),
        OsProfile::LinuxX11,
    )
    .unwrap();
    let mock = Arc::new(MockPlatformBackend {
        profile: Some(OsProfile::LinuxX11),
        caps: Some(if paste {
            BackendCapabilities::SYNTHETIC_PASTE
        } else {
            BackendCapabilities::empty()
        }),
        ..Default::default()
    });
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let (mut state, plugins) = index_catalog(config, &backend, vec![], &HashMap::new()).unwrap();
    state.show(
        Some(FrontmostApp {
            app_id: "example".into(),
            name: "Editor".into(),
            pid: 1234567,
            process_start_time: 1,
        }),
        SimInstant(0),
        SimWallTime(0),
    );
    let (sender, updates) = BrainSender::channel(0);
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        boot_instant: Instant::now(),
        backend,
        workers: Workers::new(&sender, store.clone()),
        store,
        plugins,
        mailbox: mailbox.clone(),
        sender,
    };
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "ZyxSnippet".into(),
    });
    let Some(ViewNode::List { sections, .. }) = brain.state.snapshot().active_view else {
        panic!()
    };
    let item = &sections[0].items[0];
    assert_eq!(item.title, "ZyxSnippet");
    brain.handle_intent(UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: item.id.clone(),
        action_id: item.actions[0].id.clone(),
    });
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    (brain, updates, mock)
}

#[test]
fn snippets_enter_through_catalog_and_brain_copies_with_visible_cursor_hud() {
    let (mut brain, updates, mock) = activate("Hello {cursor}🌍!", false);
    brain
        .mailbox
        .service_read(|| panic!("unexpected clipboard access"));
    for _ in 0..2 {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
        if brain.state.snapshot().hud.is_some() {
            break;
        }
    }
    let snap = brain.mailbox.read_latest().1;
    assert!(snap.visible);
    let message = snap.hud.unwrap().message;
    assert!(message.contains("Ctrl+V") && message.contains('2'));
    assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some("Hello 🌍!"));
}

#[test]
fn snippets_paste_reads_once_then_hides_on_success() {
    let (mut brain, updates, mock) = activate("{clipboard} + {clipboard}", true);
    brain.mailbox.service_read(|| Some("{date}".into()));
    for _ in 0..2 {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    }
    assert!(!brain.state.is_visible());
    assert_eq!(
        mock.clipboard.lock().unwrap().as_deref(),
        Some("{date} + {date}")
    );
}

#[test]
fn snippets_cursor_inside_text_forces_manual_positioning_even_with_paste_support() {
    let (mut brain, updates, mock) = activate("{cursor}abc", true);
    for _ in 0..2 {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    }
    assert!(brain.state.is_visible());
    assert!(
        brain
            .state
            .snapshot()
            .hud
            .unwrap()
            .message
            .ends_with("← × 3")
    );
    assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some("abc"));
}

#[test]
fn snippets_worker_completion_cannot_write_after_lock() {
    let (mut brain, updates, mock) = activate("{clipboard}", true);
    brain.mailbox.service_read(|| Some("sensitive".into()));
    let completion = updates.recv_timeout(Duration::from_secs(3)).unwrap();
    brain.sender.session_event(true, &brain.mailbox);
    completion(&mut brain);
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    assert!(brain.state.is_locked());
    assert!(mock.clipboard.lock().unwrap().is_none());
}

#[test]
fn snippets_no_write_when_read_fails_or_is_invalidated() {
    for hide in [true, false] {
        let (mut brain, updates, mock) = activate("prefix {clipboard}", true);
        if hide {
            brain.state.hide(false, SimInstant(9));
            brain.publish_snapshot();
        }
        brain.mailbox.service_read(|| {
            assert!(!hide);
            None
        });
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
        assert!(mock.clipboard.lock().unwrap().is_none());
        assert_eq!(brain.state.snapshot().toast.is_some(), !hide);
    }
}
