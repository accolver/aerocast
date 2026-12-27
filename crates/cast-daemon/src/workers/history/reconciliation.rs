use super::*;
use cast_platform::MockPlatformBackend;
use cast_protocol::{ActionId, ViewNode};

enum Race {
    Panel,
    Confirmation,
    Detail,
    DelayedDetail,
    Saturated,
    Purge,
}

#[test]
fn clear_with_reopened_action_panel() {
    clear(Race::Panel)
}
#[test]
fn clear_with_second_confirmation() {
    clear(Race::Confirmation)
}
#[test]
fn clear_under_full_detail() {
    clear(Race::Detail)
}
#[test]
fn clear_before_delayed_detail() {
    clear(Race::DelayedDetail)
}
#[test]
fn clear_with_saturated_brain() {
    clear(Race::Saturated)
}
#[test]
fn purge_overtakes_blocked_clear_reply() {
    clear(Race::Purge)
}

fn clear(race: Race) {
    let (sender, updates) = BrainSender::channel(0);
    sender.monitored.store(true, Ordering::Release);
    let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
    let (mut state, plugins) = index_catalog(
        AeroCastConfig::parse_for_profile("[clipboard]\nenabled=true", OsProfile::LinuxX11)
            .unwrap(),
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
    brain.capture_history(ClipboardCapture {
        text: "deleted private text".into(),
        source_app_id: None,
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    });
    brain.history_action(StableCommandKey::new(ID, "history"), "open".into());
    let receive = || {
        updates
            .recv_timeout(Duration::from_secs(2))
            .expect("history completion lost")
    };
    receive()(&mut brain);
    let snap = brain.state.snapshot();
    let session_id = snap.session_id.unwrap();
    let Some(ViewNode::List {
        frame_id, sections, ..
    }) = snap.active_view
    else {
        panic!()
    };
    let target = &sections[0].items[0];
    let activate = |op: &str| UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: target.id.clone(),
        action_id: ActionId(op.into()),
    };
    let mut preview = matches!(race, Race::Detail | Race::DelayedDetail).then(|| {
        brain.handle_intent(activate("preview"));
        receive()
    });
    brain.handle_intent(activate("clear"));
    let confirm_gen = brain.state.snapshot().confirmation.unwrap().confirm_gen;
    brain.handle_intent(UiIntent::ConfirmationToggleFocus {
        session_id,
        confirm_gen,
    });
    brain.boot_instant -= Duration::from_secs(1);
    let mut backlog = 0;
    if matches!(race, Race::Saturated | Race::Purge) {
        while sender.tx.try_send(Box::new(|_| {})).is_ok() {
            backlog += 1;
        }
    }
    brain.handle_intent(UiIntent::ConfirmationConfirm {
        session_id,
        confirm_gen,
    });
    assert!(brain.state.snapshot().confirmation.is_none());
    match race {
        Race::Panel => {
            brain.handle_intent(UiIntent::ToggleActionPanel {
                session_id,
                frame_id,
            });
            assert!(brain.state.snapshot().action_panel.is_some());
        }
        Race::Confirmation => {
            brain.handle_intent(activate("delete"));
            assert!(brain.state.snapshot().confirmation.is_some());
        }
        Race::Detail => {
            preview.take().unwrap()(&mut brain);
            // The newer confirmation already revoked the delayed preview.
            assert!(!brain.state.private_detail());
            // Also exercise reconciliation with a detail already on the stack.
            brain.state.push_detail(
                PluginId::new(ID),
                "Clipboard Text".into(),
                "deleted private text".into(),
                vec![],
            );
            assert!(brain.state.private_detail());
        }
        _ => {}
    }
    // A full Brain must not stall the session owner or prevent key purge.
    let (done, wait) = sync_channel(1);
    assert!(brain.workers.history.queue.push(Box::new(move |s| {
        assert!(
            s.as_ref()
                .unwrap()
                .db
                .list_clipboard_previews(1)
                .unwrap()
                .is_empty()
        );
        done.send(()).unwrap();
    })));
    wait.recv_timeout(Duration::from_secs(2))
        .expect("history worker stalled on delivery");
    if matches!(race, Race::Purge) {
        // Keep the Brain full while revoking the result and dropping keys.
        sender.epoch.fetch_add(1, Ordering::AcqRel);
        mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
        brain.change_lock(true);
        let (ack, purged) = sync_channel(1);
        brain.workers.history.purge_barrier(ack);
        purged
            .recv_timeout(Duration::from_secs(2))
            .expect("purge blocked by reply");
    }
    for _ in 0..backlog {
        receive()(&mut brain);
    }
    receive()(&mut brain);
    if let Some(late) = preview {
        late(&mut brain);
    }
    let snapshot = mailbox.read_latest().1;
    if matches!(race, Race::Purge) {
        assert!(brain.state.is_locked());
        assert_eq!(snapshot, cast_protocol::UiSnapshot::hidden(1));
        return;
    }
    assert!(snapshot.action_panel.is_none() && snapshot.confirmation.is_none());
    assert!(
        matches!(snapshot.active_view,Some(ViewNode::List{sections,detail_pane:None,..}) if sections.is_empty())
    );
    brain.handle_intent(UiIntent::QueryChanged {
        session_id,
        frame_id,
        query: "private".into(),
    });
    assert!(
        matches!(brain.state.snapshot().active_view,Some(ViewNode::List{sections,..}) if sections.is_empty())
    );
}
