use super::*;

#[test]
fn snippets_clipboard_reads_require_a_live_visible_revision_and_are_one_shot() {
    let mut snap = UiSnapshot::hidden(0);
    let mailbox = UiMailbox::new(snap.clone(), |_| {});
    assert!(mailbox.request_clipboard(0).is_none());
    snap.visible = true;
    mailbox.publish(BrainToUi::Snapshot(snap.clone()));
    assert!(mailbox.request_clipboard(1).is_none());
    let stale = mailbox.request_clipboard(0).unwrap();
    mailbox.publish(BrainToUi::Snapshot(snap));
    mailbox.service_read(|| panic!("stale read"));
    assert!(stale.try_recv().is_err());
    let current = mailbox.request_clipboard(0).unwrap();
    assert!(mailbox.request_clipboard(0).is_none());
    mailbox.service_read(|| Some("x".into()));
    assert_eq!(current.try_recv().unwrap().as_deref(), Some("x"));
    mailbox.service_read(|| panic!("duplicate read"));
    let locked = mailbox.request_clipboard(0).unwrap();
    mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
    mailbox.service_read(|| panic!("locked read"));
    assert!(locked.try_recv().is_err());
}

#[test]
fn snippets_discard_results_if_session_changes_during_os_read() {
    let mut snap = UiSnapshot::hidden(0);
    snap.visible = true;
    let mailbox = UiMailbox::new(snap, |_| {});
    let read = mailbox.request_clipboard(0).unwrap();
    mailbox.service_read(|| {
        mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
        Some("private".into())
    });
    assert!(read.try_recv().is_err());
    assert!(!mailbox.queue_clipboard("stale".into(), 0));
    mailbox.consume_clipboard(|_| panic!("stale write"));
}

#[test]
fn snippets_queue_reports_backpressure_and_preserves_fifo() {
    let mailbox = UiMailbox::new(UiSnapshot::hidden(2), |_| {});
    for i in 0..8 {
        assert!(mailbox.queue_clipboard(i.to_string(), 2));
    }
    assert!(!mailbox.queue_clipboard("excess".into(), 2));
    let mut out = String::new();
    mailbox.consume_clipboard(|item| out.push_str(&item));
    assert_eq!(out, "01234567");
}
