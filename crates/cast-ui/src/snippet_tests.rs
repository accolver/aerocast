use super::*;

#[test]
fn snippets_unsubmitted_fallback_cannot_survive_hide() {
    for lock in [false, true] {
        let mut snap = UiSnapshot::hidden(0);
        snap.visible = true;
        let mailbox = UiMailbox::new(snap, |_| {});
        assert!(mailbox.queue_activated_copy(
            "stale".into(),
            0,
            || false,
            || panic!("stale feedback")
        ));
        if lock {
            mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
        } else {
            mailbox.publish(BrainToUi::Snapshot(UiSnapshot::hidden(0)));
        }
        mailbox.consume_clipboard(|_| panic!("stale write"));
        assert!(!mailbox.queue_activated_copy("late".into(), 0, || false, || panic!()));
    }
}

#[test]
fn snippets_fallback_submits_once_only_after_dispatch() {
    let mut snap = UiSnapshot::hidden(2);
    snap.visible = true;
    let mailbox = UiMailbox::new(snap, |_| {});
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(!mailbox.queue_activated_copy("old".into(), 0, || false, || panic!()));
    assert!(mailbox.queue_activated_copy("stale".into(), 2, || true, || panic!()));
    mailbox.consume_clipboard(|_| panic!("revoked write"));
    assert!(mailbox.queue_activated_copy("text".into(), 2, || false, move || tx.send(()).unwrap()));
    assert!(!mailbox.queue_activated_copy("excess".into(), 2, || false, || panic!()));
    assert!(rx.try_recv().is_err());
    mailbox.consume_clipboard(|s| {
        assert_eq!(s, "text");
        assert!(rx.try_recv().is_err());
    });
    rx.try_recv().unwrap();
    mailbox.consume_clipboard(|_| panic!("duplicate write"));
}
