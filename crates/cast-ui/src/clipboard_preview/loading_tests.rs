use super::*;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[test]
fn invalid_previews_are_cached_until_selection_changes() {
    let mut cache = PreviewImageCache::default();
    for value in ["/nonexistent/invalid.png", "\0PNG 1×1\nP:bad"] {
        assert!(cache.request(value));
        let result = cache.take_job().unwrap().load(|_| unreachable!());
        assert!(cache.finish(result));
        assert!(cache.image.is_none());
        assert!(!cache.request(value));
        assert!(cache.take_job().is_none());
        cache.clear(|_| unreachable!());
    }
    assert!(legacy_thumbnail("1:1:AAAA").is_some());
    assert!(legacy_thumbnail("1:1:AAAAAAAA").is_none());
}

#[test]
fn identical_paths_do_not_bridge_selection_session_or_lock_boundaries() {
    let mut snap = UiSnapshot::hidden(1);
    snap.visible = true;
    snap.session_id = Some(cast_protocol::SessionId(1));
    snap.active_view = Some(ViewNode::List {
        settings: false,
        frame_id: FrameId(1),
        view_gen: cast_protocol::ViewGen(1),
        search_placeholder: String::new(),
        query: String::new(),
        is_loading: false,
        sections: vec![],
        selected_index: Some(0),
        detail_pane: Some(cast_protocol::DetailPane {
            thumbnails: Default::default(),
            markdown: "/image.png".into(),
            metadata: vec![],
            plain_text: false,
        }),
        empty_state: None,
        filter: None,
        checklist: None,
    });
    assert!(same_selection(&snap, &snap));
    let mut next = snap.clone();
    next.lock_epoch += 1;
    assert!(!same_selection(&snap, &next));
    next = snap.clone();
    next.session_id = Some(cast_protocol::SessionId(2));
    assert!(!same_selection(&snap, &next));
    next = snap.clone();
    next.visible = false;
    assert!(!same_selection(&snap, &next));
    next = snap.clone();
    if let Some(ViewNode::List { selected_index, .. }) = &mut next.active_view {
        *selected_index = Some(1);
    }
    assert!(!same_selection(&snap, &next));
}

#[test]
fn cold_file_is_read_only_by_worker_and_invalid_results_are_cached() {
    let path = std::env::temp_dir().join(format!("preview-{}.png", std::process::id()));
    let value = path.to_str().unwrap();
    let mut cache = PreviewImageCache::default();
    assert!(cache.request(value));
    assert!(cache.image.is_none());
    std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
    let job = cache.take_job().unwrap();
    assert!(matches!(
        cache.file,
        Some(ClipboardPreviewKind::PendingFile)
    ));
    let result = job.load(|metadata| {
        assert!(cache.finish(metadata));
        assert!(matches!(
            cache.file,
            Some(ClipboardPreviewKind::File {
                is_image_file: true,
                ..
            })
        ));
        assert!(cache.image.is_none());
    });
    assert!(cache.finish(result));
    assert!(matches!(cache.image, Some((1, 1, _))));
    assert!(!cache.request(value));
    let mut released = false;
    cache.clear(|_| released = true);
    assert!(released);
    // Preserve a valid PNG prefix: rejection must come from the byte limit.
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    drop(file);
    assert!(cache.request(value));
    let result = cache.take_job().unwrap().load(|_| unreachable!());
    assert!(cache.finish(result));
    assert!(cache.image.is_none());
    assert!(matches!(
        cache.file,
        Some(ClipboardPreviewKind::File {
            is_image_file: false,
            ..
        })
    ));
    assert!(!cache.request(value));
    assert!(cache.take_job().is_none());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn stalled_loader_does_not_block_new_preview_after_purge() {
    let path = std::env::temp_dir().join(format!("stalled-{}.png", std::process::id()));
    std::fs::write(&path, STANDARD.decode(PNG).unwrap()).unwrap();
    let mut cache = PreviewImageCache::default();
    assert!(cache.request(path.to_str().unwrap()));
    let first = cache.take_job().unwrap();
    let (release, blocked) = std::sync::mpsc::channel();
    let (started, ready) = std::sync::mpsc::channel();
    let slot = FileSlot::reserve().unwrap();
    let stalled = std::thread::spawn(move || {
        let _slot = slot;
        first.load(|metadata| {
            started.send(metadata).unwrap();
            let _ = blocked.recv();
        })
    });
    let late_metadata = ready.recv_timeout(Duration::from_secs(2)).unwrap();
    cache.clear(|_| unreachable!());
    assert!(cache.request(path.to_str().unwrap()), "new driver required");
    assert!(!cache.finish(late_metadata));
    let slot = FileSlot::reserve().expect("independent file capacity");
    assert!(FileSlot::reserve().is_none(), "file concurrency is bounded");
    let receiver = slot.start(cache.take_job().unwrap());
    let metadata = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(cache.finish(metadata));
    assert!(cache.image.is_none());
    let result = receiver.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(cache.finish(result));
    assert!(cache.image.is_some());
    cache.clear(|_| {});
    assert!(
        cache.request(&format!("\0PNG 1×1\nP:{PNG}")),
        "new driver required"
    );
    let second = cache.take_job().unwrap();
    assert!(cache.finish(second.load(|_| unreachable!())));
    assert!(cache.image.is_some());
    release.send(()).unwrap();
    let cancelled = stalled.join().unwrap();
    assert!(
        cancelled.image.is_none(),
        "cancel before reading a valid PNG"
    );
    assert!(!cache.finish(cancelled));
    assert!(cache.image.is_some());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn row_jpegs_accept_platform_thumbnails_and_reject_excess_or_mismatched_sizes() {
    let png = STANDARD.decode(PNG).unwrap();
    let envelope = cast_platform::clipboard::decode("image/png", &png, 4096).unwrap();
    let jpeg = envelope.lines().nth(1).unwrap();
    assert!(decode_row_thumb(jpeg).is_some());
    assert!(decode_row_thumb(&jpeg.replace("J:1:1:", "J:2:1:")).is_none());
    assert!(decode_row_thumb(&format!("J:1:1:{}", "A".repeat(2404))).is_none());
}

#[test]
fn rapid_selection_replaces_pending_work_and_purge_rejects_late_pixels() {
    let value = format!("\0PNG 1×1\nP:{PNG}");
    let mut cache = PreviewImageCache::default();
    assert!(cache.request(&value));
    let stale = cache.take_job().unwrap();
    for i in 0..100 {
        cache.clear(|_| unreachable!());
        assert_eq!(cache.request(&format!("/not-selected-{i}.jpg")), i == 0);
    }
    cache.clear(|_| unreachable!());
    assert!(!cache.request(&value));
    assert!(!cache.finish(stale.load(|_| unreachable!())));
    assert!(cache.image.is_none());
    let latest = cache.take_job().unwrap();
    assert!(cache.take_job().is_none());
    let result = latest.load(|_| unreachable!());
    assert!(result.image.is_some());
    cache.clear(|_| unreachable!());
    assert!(!cache.finish(result));
    assert!(cache.image.is_none());
    assert!(cache.take_job().is_none());
    assert!(cache.request(&value));
}
