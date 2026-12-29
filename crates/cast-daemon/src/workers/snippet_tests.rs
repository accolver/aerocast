use super::*;
use cast_platform::{
    BackendCapabilities, ClipboardCapture, ClipboardSensitivity, MockPlatformBackend,
};
use cast_protocol::ViewNode;
use std::time::Duration;

#[test]
fn snippets_invalid_reload_fails_without_replacing_current_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.toml");
    let config = AeroCastConfig::parse_for_profile(
        &format!(
            "[scripts]\ndirectories=[]\n[snippets]\nfile='{}'",
            file.display()
        ),
        OsProfile::LinuxX11,
    )
    .unwrap();
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let stage = || {
        index_catalog(
            config.clone(),
            &backend,
            vec![],
            &HashMap::new(),
            CatalogLoad::Reload,
        )
    };
    std::fs::write(&file, "[[snippets]]\nid='ok'\nname='Keep'\ntext='x'").unwrap();
    let (_, old) = stage().unwrap();
    for bad in ["[[snippets]]\ntext='SECRET'", "not toml SECRET"] {
        std::fs::write(&file, bad).unwrap();
        let error = stage().err().expect("invalid stage");
        assert!(!error.contains("SECRET"));
        let (_, startup) = index_catalog(
            config.clone(),
            &backend,
            vec![],
            &HashMap::new(),
            CatalogLoad::Startup,
        )
        .unwrap();
        assert!(
            startup[&PluginId::new("builtin.snippets")]
                .root_items()
                .is_empty()
        );
        assert_eq!(
            old[&PluginId::new("builtin.snippets")].root_items()[0].title,
            "Keep"
        );
    }
}

#[test]
fn snippets_feedback_replaces_contradictory_messages() {
    let (mut brain, _, _) = activate("test", false);
    brain.state.show_toast(ToastStyle::Failure, "error", None);
    brain.state.show_hud("Copied");
    assert!(brain.state.snapshot().toast.is_none());
    brain.state.show_toast(ToastStyle::Failure, "error", None);
    assert!(brain.state.snapshot().hud.is_none());
}

#[test]
fn snippets_revalidate_before_dequeued_side_effect() {
    let mut stale = vec![];
    for change in ["hide", "query", "activate", "reload", "worker-hide"] {
        for paste in [false, true] {
            let (mut brain, updates, mock) = activate("must not leak", paste);
            let (release, wait) = sync_channel(1);
            brain
                .workers
                .clipboard
                .send(Box::new(move || {
                    wait.recv_timeout(Duration::from_secs(3)).unwrap();
                }))
                .unwrap();
            updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
            let snap = brain.state.snapshot();
            let session_id = snap.session_id.unwrap();
            let Some(ViewNode::List {
                frame_id, sections, ..
            }) = snap.active_view
            else {
                panic!()
            };
            let item = &sections[0].items[0];
            match change {
                "hide" => {
                    brain.handle_ipc(IpcRequest::Hide, None, OsProfile::LinuxX11);
                }
                "worker-hide" => {
                    brain.complete(
                        PluginId::new("builtin.apps"),
                        PluginActionOutcome::Done {
                            hide_overlay: true,
                            hud: None,
                            toast: None,
                        },
                        false,
                    );
                }
                "query" => brain.handle_intent(UiIntent::QueryChanged {
                    session_id,
                    frame_id,
                    query: "new".into(),
                }),
                "activate" => brain.handle_intent(UiIntent::Activate {
                    session_id,
                    frame_id,
                    target_item_id: item.id.clone(),
                    action_id: item.actions[0].id.clone(),
                }),
                _ => brain.workers.invalidate(),
            }
            let (done, finished) = sync_channel(1);
            brain
                .workers
                .clipboard
                .send(Box::new(move || done.send(()).unwrap()))
                .unwrap();
            release.send(()).unwrap();
            finished.recv_timeout(Duration::from_secs(3)).unwrap();
            if mock.clipboard.lock().unwrap().is_some() {
                stale.push((change, paste));
            }
        }
    }
    assert!(stale.is_empty(), "{stale:?}");
}

#[test]
fn snippets_read_policy_revoked_by_dismissal_or_lock_even_before_brain_drains_lock() {
    for lock in [false, true] {
        let (mut brain, _updates, _) = activate("test", false);
        let policy = brain.snippet_read_policy();
        assert!(policy.permits(&normal()));
        if lock {
            brain.sender.session_event(true, &brain.mailbox);
            assert!(!brain.state.is_locked());
        } else {
            brain.handle_ipc(IpcRequest::Hide, None, OsProfile::LinuxX11);
        }
        assert!(!policy.live());
        assert!(!policy.permits(&normal()));
    }
}

#[test]
fn snippets_raw_ui_read_must_not_supply_unattributed_text() {
    let (mut brain, updates, mock) = activate("{clipboard}", false);
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    assert!(brain.state.snapshot().toast.is_some());
    assert!(mock.clipboard.lock().unwrap().is_none());
}

fn activate(
    text: &str,
    paste: bool,
) -> (
    BrainHost,
    std::sync::mpsc::Receiver<Update>,
    Arc<MockPlatformBackend>,
) {
    activate_with(text, paste, None, false)
}

fn activate_with(
    text: &str,
    paste: bool,
    capture: Option<ClipboardCapture>,
    write_unavailable: bool,
) -> (
    BrainHost,
    std::sync::mpsc::Receiver<Update>,
    Arc<MockPlatformBackend>,
) {
    let (mut brain, updates, mock) = snippet_launcher(text, paste, capture, write_unavailable);
    activate_snippet(&mut brain);
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    (brain, updates, mock)
}

fn snippet_launcher(
    text: &str,
    paste: bool,
    capture: Option<ClipboardCapture>,
    write_unavailable: bool,
) -> (
    BrainHost,
    std::sync::mpsc::Receiver<Update>,
    Arc<MockPlatformBackend>,
) {
    snippet_launcher_options(text, paste, capture, write_unavailable, "")
}

fn snippet_launcher_options(
    text: &str,
    paste: bool,
    capture: Option<ClipboardCapture>,
    write_unavailable: bool,
    options: &str,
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
            "[clipboard]\nenabled=true\n[scripts]\ndirectories=[]\n[snippets]\nfile='{}'\n{options}",
            file.display()
        ),
        OsProfile::LinuxX11,
    )
    .unwrap();
    let mock = Arc::new(MockPlatformBackend {
        clipboard_capture: Mutex::new(capture),
        clipboard_write_unavailable: write_unavailable,
        profile: Some(OsProfile::LinuxX11),
        caps: Some(if paste {
            BackendCapabilities::SYNTHETIC_PASTE
        } else {
            BackendCapabilities::empty()
        }),
        ..Default::default()
    });
    let backend: Arc<dyn PlatformBackend> = mock.clone();
    let (mut state, plugins) = index_catalog(
        config,
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Reload,
    )
    .unwrap();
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
    let brain = BrainHost {
        state,
        boot_instant: Instant::now(),
        backend,
        workers: Workers::new(&sender, store.clone()),
        store,
        plugins,
        mailbox: mailbox.clone(),
        sender,
    };
    (brain, updates, mock)
}

#[test]
fn snippets_immediate_delay_is_cancelled_before_reading_and_respects_copy_only() {
    let (mut brain, updates, mock) = snippet_launcher_options(
        "test",
        true,
        None,
        false,
        "auto-expand=true\nexpand-trigger='immediate'\nword-boundary='word'\nexpand-delay-ms=70\npaste-on-expand=false",
    );
    brain.plugins.remove(&PluginId::new("builtin.files"));
    brain.workers.expander = expander::AutoExpander::from_config(
        brain.state.config(),
        OsProfile::LinuxX11,
        vec![(";sig".into(), "Signature".into())],
    );
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    let type_char = |c: char| UiIntent::EditQuery {
        session_id,
        frame_id,
        panel: false,
        insert: Some(c.to_string()),
    };
    for c in ";sigx".chars() {
        brain.handle_intent(type_char(c));
    }
    assert!(updates.recv_timeout(Duration::from_millis(120)).is_err());
    assert!(mock.clipboard.lock().unwrap().is_none());
    let start = Instant::now();
    for c in " ;sig".chars() {
        brain.handle_intent(type_char(c));
    }
    for _ in 0..3 {
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
    }
    assert!(start.elapsed() >= Duration::from_millis(70));
    assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some("Signature"));
    assert!(brain.state.is_visible());
}

#[test]
fn snippets_delete_requires_confirmation_before_file_access() {
    let (mut brain, _, _) = snippet_launcher("test", false, None, false);
    assert!(matches!(
        brain.run_command("builtin.snippets:hello#delete-snippet", None),
        IpcResponse::Ok { .. }
    ));
    let snap = brain.state.snapshot();
    assert!(snap.confirmation.is_some());
    brain.handle_intent(UiIntent::Escape {
        session_id: snap.session_id.unwrap(),
    });
    assert!(brain.state.snapshot().confirmation.is_none());
}

#[test]
fn typed_keyword_and_space_expand_without_activating_search_links() {
    let (mut brain, updates, mock) = snippet_launcher("test", false, None, false);
    brain.plugins.remove(&PluginId::new("builtin.files"));
    brain.workers.expander =
        expander::AutoExpander::new(vec![(";sig".into(), "Signature".into())], vec![], true);
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List { frame_id, .. }) = snap.active_view else {
        panic!()
    };
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: ";sig ".into(),
    });
    assert!(updates.recv_timeout(Duration::from_millis(50)).is_err());
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: String::new(),
    });
    for c in ";sig ".chars() {
        brain.handle_intent(UiIntent::EditQuery {
            session_id,
            frame_id,
            panel: false,
            insert: Some(c.to_string()),
        });
    }
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
    updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
    assert_eq!(mock.clipboard.lock().unwrap().as_deref(), Some("Signature"));
}

fn activate_snippet(brain: &mut BrainHost) {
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
}

#[test]
fn snippets_enter_through_catalog_and_brain_copies_with_visible_cursor_hud() {
    let (mut brain, updates, mock) = activate("Hello {cursor}🌍!", false);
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
    let (mut brain, updates, mock) =
        activate_with("{clipboard} + {clipboard}", true, Some(normal()), false);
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
    let (mut brain, updates, mock) = activate_with("{clipboard}", true, Some(normal()), false);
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
        // Cancellation can suppress the callback entirely. Drain the action
        // lane before applying any completion already sent before the hide.
        let (done, finished) = sync_channel(1);
        brain
            .workers
            .actions
            .send(Box::new(move || done.send(()).unwrap()))
            .unwrap();
        finished.recv_timeout(Duration::from_secs(3)).unwrap();
        for update in updates.try_iter() {
            update(&mut brain);
        }
        assert!(mock.clipboard.lock().unwrap().is_none());
        assert_eq!(brain.state.snapshot().toast.is_some(), !hide);
    }
}

fn normal() -> ClipboardCapture {
    ClipboardCapture {
        text: "{date}".into(),
        source_app_id: Some("editor".into()),
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    }
}

#[test]
fn snippets_fail_closed_for_sensitive_unattributed_and_oversized_offers() {
    for capture in [
        ClipboardCapture {
            sensitivity: ClipboardSensitivity::Concealed,
            ..normal()
        },
        ClipboardCapture {
            sensitivity: ClipboardSensitivity::Transient,
            ..normal()
        },
        ClipboardCapture {
            sensitivity: ClipboardSensitivity::AutoGenerated,
            ..normal()
        },
        ClipboardCapture {
            source_app_id: None,
            ..normal()
        },
        ClipboardCapture {
            source_app_id: Some(" ".into()),
            ..normal()
        },
        ClipboardCapture {
            source_app_id: Some("  BitWarDen ".into()),
            ..normal()
        },
        ClipboardCapture {
            text: "x".repeat(1024 * 1024 + 1),
            ..normal()
        },
    ] {
        let (mut brain, updates, mock) = activate_with("{clipboard}", true, Some(capture), false);
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
        assert!(brain.state.snapshot().toast.is_some());
        assert!(mock.clipboard.lock().unwrap().is_none());
    }
}

#[test]
fn snippets_ui_admission_does_not_claim_success() {
    let (mut brain, updates, mock) = activate_with("test", false, None, true);
    for _ in 0..2 {
        updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    }
    assert!(brain.state.snapshot().hud.is_none());
    assert!(mock.clipboard.lock().unwrap().is_none());
}

#[test]
fn snippets_busy_clipboard_lane_times_out_without_late_read_or_write() {
    let (mut brain, updates, mock) = activate("{clipboard}", false);
    updates.recv_timeout(Duration::from_secs(3)).unwrap()(&mut brain);
    *mock.clipboard_capture.lock().unwrap() = Some(normal());
    let (release, wait) = sync_channel(1);
    brain
        .workers
        .clipboard
        .send(Box::new(move || {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        }))
        .unwrap();
    brain.state.show_hud("previous");
    brain.expand_template("{clipboard}".into());
    updates.recv_timeout(Duration::from_secs(4)).unwrap()(&mut brain);
    assert!(brain.state.snapshot().hud.is_none());
    assert!(brain.state.snapshot().toast.is_some());
    let (done, finished) = sync_channel(1);
    brain
        .workers
        .clipboard
        .send(Box::new(move || done.send(()).unwrap()))
        .unwrap();
    // Even a late read of the mock capture would block on this lock.
    let _guard = mock.clipboard_capture.lock().unwrap();
    release.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(mock.clipboard.lock().unwrap().is_none());
}
