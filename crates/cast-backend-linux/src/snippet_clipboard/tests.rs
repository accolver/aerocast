use super::*;
use cast_platform::{ClipboardSensitivity, OsProfile, PlatformBackend};
use std::collections::VecDeque;
use std::sync::Arc;

fn policy() -> ClipboardTextPolicy {
    ClipboardTextPolicy {
        excluded_apps: vec!["Bitwarden".into()],
        max_bytes: 7,
        deadline: Instant::now() + Duration::from_secs(1),
        cancelled: Arc::new(|| false),
    }
}

fn property(kind: impl Into<Atom>, format: u8, value: &[u8]) -> GetPropertyReply {
    GetPropertyReply {
        type_: kind.into(),
        format,
        value_len: (value.len() * 8 / usize::from(format)) as u32,
        value: value.to_vec(),
        ..Default::default()
    }
}

fn owner(id: Window, class: &[u8]) -> (Window, GetPropertyReply) {
    (id, property(AtomEnum::STRING, 8, class))
}

struct Mock {
    owners: VecDeque<(Window, GetPropertyReply)>,
    names: Vec<String>,
    offered: GetPropertyReply,
    payload: GetPropertyReply,
    requests: Vec<(Atom, usize)>,
    target_reads: usize,
    pending: Option<Atom>,
    on_targets: Option<Box<dyn FnOnce() + Send>>,
    on_notify: Option<Box<dyn FnOnce() + Send>>,
}

impl Mock {
    fn new(names: &[&str]) -> Self {
        let ids = (100..100 + names.len() as u32)
            .flat_map(u32::to_ne_bytes)
            .collect::<Vec<_>>();
        Self {
            owners: vec![owner(71, b"editor\0EditApp\0"); 3].into(),
            names: names.iter().map(|s| s.to_string()).collect(),
            offered: property(AtomEnum::ATOM, 32, &ids),
            payload: property(100u32, 8, "héllo!".as_bytes()),
            requests: vec![],
            target_reads: 0,
            pending: None,
            on_targets: None,
            on_notify: None,
        }
    }
}

impl Transport for Mock {
    fn owner(&mut self) -> Option<(Window, GetPropertyReply)> {
        self.owners.pop_front()
    }
    fn targets(&mut self) -> Option<GetPropertyReply> {
        self.target_reads += 1;
        if let Some(f) = self.on_targets.take() {
            f();
        }
        Some(self.offered.clone())
    }
    fn name(&mut self, id: Atom) -> Option<String> {
        self.names.get(id.checked_sub(100)? as usize).cloned()
    }
    fn request_data(&mut self, target: Atom) -> Option<()> {
        self.pending = Some(target);
        if let Some(f) = self.on_notify.take() {
            f();
        }
        Some(())
    }
    fn retrieve_data(&mut self, cap: usize) -> Option<GetPropertyReply> {
        let target = self.pending.take()?;
        self.requests.push((target, cap));
        Some(self.payload.clone())
    }
}

#[test]
fn x11_snippet_cancel_during_targets_never_requests_text() {
    delayed_response(true);
}

#[test]
fn x11_snippet_cancel_during_notify_never_retrieves_text() {
    delayed_response(false);
}

fn delayed_response(targets: bool) {
    let mut x = Mock::new(&["UTF8_STRING"]);
    let (started, ready) = sync_channel(1);
    let (release, wait) = sync_channel(1);
    let block = Box::new(move || {
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(2)).unwrap();
    });
    if targets {
        x.on_targets = Some(block);
    } else {
        x.on_notify = Some(block);
    }
    let revoked = Arc::new(AtomicBool::new(false));
    let flag = revoked.clone();
    let p = ClipboardTextPolicy {
        cancelled: Arc::new(move || flag.load(Ordering::Acquire)),
        ..policy()
    };
    let worker = std::thread::spawn(move || {
        let result = fetch(&mut x, &p);
        (x, result)
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    revoked.store(true, Ordering::Release);
    release.send(()).unwrap();
    let (x, result) = worker.join().unwrap();
    assert!(x.requests.is_empty(), "retrieved text after cancellation");
    assert_eq!(
        x.pending,
        (!targets).then_some(100),
        "requested text after cancellation"
    );
    assert!(result.is_none());
}

#[test]
fn x11_snippet_uses_actual_owner_and_prefers_utf8_with_byte_cap() {
    let mut x = Mock::new(&[
        "text/plain",
        "TARGETS",
        "UTF8_STRING",
        "TIMESTAMP",
        "STRING",
    ]);
    x.payload.type_ = 102;
    let result = fetch(&mut x, &policy()).expect("plain text");
    assert_eq!(result.text, "héllo!");
    assert_eq!(result.source_app_id.as_deref(), Some("EditApp"));
    assert_eq!(result.sensitivity, ClipboardSensitivity::Normal);
    assert_eq!(x.requests, [(102, 7)]);
    assert!(x.owners.is_empty());
    for mime in [
        "text/plain",
        "text/plain;charset=utf-8",
        "text/plain; charset=UTF-8",
    ] {
        assert!(
            fetch(&mut Mock::new(&[mime]), &policy()).is_some(),
            "{mime}"
        );
    }
}

#[test]
fn x11_snippet_blocked_transport_releases_caller_and_rejects_parallel_reads() {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let (release, wait) = sync_channel(1);
    let (started, ready) = sync_channel(1);
    let before = Instant::now();
    let capture = bounded(&BUSY, before + Duration::from_millis(250), move || {
        started.send(()).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(3));
        fetch(&mut Mock::new(&["UTF8_STRING"]), &policy())
    });
    assert!(capture.is_none());
    ready.try_recv().unwrap();
    assert!(before.elapsed() < Duration::from_secs(2));
    assert!(BUSY.load(Ordering::Acquire));
    assert!(bounded(&BUSY, policy().deadline, || panic!("parallel job")).is_none());
    release.send(()).unwrap();
}

#[test]
fn x11_snippet_enforces_absolute_offer_and_payload_limits() {
    let mut x = Mock::new(&["UTF8_STRING"; MAX_TARGETS + 1]);
    assert!(fetch(&mut x, &policy()).is_none());
    assert!(x.requests.is_empty());
    let mut x = Mock::new(&["UTF8_STRING"]);
    x.payload = property(100u32, 8, &vec![b'x'; MAX_TEXT + 1]);
    assert!(
        fetch(
            &mut x,
            &ClipboardTextPolicy {
                max_bytes: usize::MAX,
                ..policy()
            }
        )
        .is_none()
    );
    assert_eq!(x.requests, [(100, MAX_TEXT)]);
}

#[test]
fn x11_snippet_checks_both_class_fields_before_requesting_targets() {
    for class in [
        b"bitwarden\0Editor\0".as_slice(),
        b"app\0 BITWARDEN \0",
        b"app\0",
        b"\0Editor\0",
        b"app\0Editor",
        b"app\0Editor\0extra\0",
        b"app\0\xff\0",
        b"x\n\0y\0",
    ] {
        let mut x = Mock::new(&["UTF8_STRING"]);
        x.owners[0] = owner(1, class);
        assert!(fetch(&mut x, &policy()).is_none());
        assert_eq!(x.owners.len(), 2);
        assert_eq!(x.target_reads, 0);
    }
    for i in 0..4 {
        let mut x = Mock::new(&["UTF8_STRING"]);
        match i {
            0 => x.owners[0].0 = 0,
            1 => x.owners[0].1.bytes_after = 1,
            2 => x.owners[0].1.format = 16,
            _ => x.owners[0].1.type_ = 0,
        }
        assert!(fetch(&mut x, &policy()).is_none());
        assert_eq!(x.target_reads, 0);
    }
}

#[test]
fn x11_snippet_mixed_private_and_nontext_offers_never_fetch_payload() {
    for marker in [
        "org.nspasteboard.ConcealedType",
        "org.nspasteboard.TransientType",
        "org.nspasteboard.AutoGeneratedType",
        "X-KDE-passwordManagerHint=secret",
        "application/x-nspasteboard-concealed",
        "io.aerocast.self-echo",
        "CanIncludeInClipboardHistory",
        "ExcludeClipboardContentFromMonitorProcessing",
        "text/uri-list",
        "public.file-url",
        "x-special/gnome-copied-files",
        "image/png",
        "text/html",
        "text/plain;charset=utf-16",
        "application/octet-stream",
        "unknown",
    ] {
        let mut x = Mock::new(&["UTF8_STRING", marker]);
        assert!(fetch(&mut x, &policy()).is_none(), "{marker}");
        assert_eq!(x.target_reads, 1);
        assert!(x.requests.is_empty());
    }
    for names in [&[][..], &["STRING", "TARGETS"], &["text/uri-list"]] {
        let mut x = Mock::new(names);
        assert!(fetch(&mut x, &policy()).is_none());
        assert!(x.requests.is_empty());
    }
}

#[test]
fn x11_snippet_rechecks_xid_and_identity_on_both_sides_of_payload() {
    for i in [1, 2] {
        for replacement in [
            owner(72, b"editor\0EditApp\0"),
            owner(71, b"other\0EditApp\0"),
            owner(71, b"editor\0Other\0"),
        ] {
            let mut x = Mock::new(&["UTF8_STRING"]);
            x.owners[i] = replacement;
            assert!(fetch(&mut x, &policy()).is_none());
            assert_eq!(x.requests.len(), i - 1);
        }
    }
}

#[test]
fn x11_snippet_validates_complete_wire_types_and_rejects_incr_and_invalid_text() {
    for i in 0..5 {
        let mut x = Mock::new(&["UTF8_STRING"]);
        match i {
            0 => x.offered.bytes_after = 4,
            1 => x.offered.format = 8,
            2 => x.offered.type_ = 0,
            3 => x.names.clear(),
            _ => x.offered.value.push(1),
        }
        assert!(fetch(&mut x, &policy()).is_none());
        assert!(x.requests.is_empty());
    }
    for i in 0..7 {
        let mut x = Mock::new(&["UTF8_STRING"]);
        match i {
            0 => x.payload.bytes_after = 1,
            1 => x.payload.format = 16,
            2 => x.payload.type_ = 999,
            3 => x.payload = property(100u32, 8, b""),
            4 => x.payload = property(100u32, 8, b"text\0"),
            5 => x.payload = property(100u32, 8, b"\xff"),
            _ => x.payload = property(100u32, 8, b"12345678"),
        }
        assert!(fetch(&mut x, &policy()).is_none());
        assert_eq!(x.requests, [(100, 7)]);
    }
}

#[test]
fn x11_snippet_rejects_expired_zero_budget_and_wayland_without_connecting() {
    for p in [
        ClipboardTextPolicy {
            deadline: Instant::now(),
            ..policy()
        },
        ClipboardTextPolicy {
            max_bytes: 0,
            ..policy()
        },
    ] {
        let mut x = Mock::new(&["UTF8_STRING"]);
        assert!(fetch(&mut x, &p).is_none());
        assert_eq!(x.owners.len(), 3);
    }
    for profile in [
        OsProfile::LinuxWaylandGnome,
        OsProfile::LinuxWaylandLayerShell,
    ] {
        assert!(
            crate::LinuxBackend::with_profile(profile)
                .read_filtered_text(&policy())
                .is_none()
        );
    }
}
