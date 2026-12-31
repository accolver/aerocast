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

static POOL_TEST: Mutex<()> = Mutex::new(());

#[test]
fn exhausted_pool_stops_waiting_and_clipboard_images_still_load() {
    let _guard = POOL_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let _slots = [FileSlot::reserve().unwrap(), FileSlot::reserve().unwrap()];
    let mut cache = PreviewImageCache::default();
    assert!(cache.request("/local/photo.png"));
    let mut load = FileLoad::Waiting(cache.take_job().unwrap());
    assert!(matches!(load.poll(Duration::ZERO, false), FileStep::Wait));
    assert!(matches!(
        load.poll(Duration::from_millis(500), false),
        FileStep::Fallback
    ));
    cache.fallback();
    assert!(matches!(cache.file, Some(ClipboardPreviewKind::PlainText)));
    assert!(!cache.request("/local/photo.png"));
    assert!(cache.take_job().is_none());
    cache.clear(|_| unreachable!());
    assert!(cache.request(&format!("\0PNG 1×1\nP:{PNG}")));
    let result = cache.take_job().unwrap().load(|_| unreachable!());
    assert!(cache.finish(result));
    assert!(cache.image.is_some());
}

#[test]
fn stalled_read_stops_waiting_even_after_metadata_arrives() {
    let mut cache = PreviewImageCache::default();
    assert!(cache.request("/mounted/slow.png"));
    let job = cache.take_job().unwrap();
    let file = ClipboardPreviewKind::File {
        name: "slow.png".into(),
        size_bytes: 512,
        is_dir: false,
        is_image_file: true,
        path: "/mounted/slow.png".into(),
    };
    assert!(cache.finish(PreviewResult {
        generation: job.generation,
        cache_key: None,
        file: Some(file.clone()),
        image: None,
    }));
    let (_blocked, receiver) = mpsc::channel();
    let mut load = FileLoad::Reading(receiver);
    assert!(matches!(load.poll(Duration::ZERO, true), FileStep::Wait));
    assert!(matches!(
        load.poll(Duration::from_secs(3), true),
        FileStep::Fallback
    ));
    cache.fallback();
    assert!(job.current.upgrade().is_none());
    assert!(!cache.finish(PreviewResult {
        generation: job.generation,
        cache_key: None,
        file: None,
        image: None,
    }));
    assert_eq!(cache.file, Some(file));
    assert!(!cache.request("/mounted/slow.png"));
}

#[test]
fn stalled_loader_does_not_block_new_preview_after_purge() {
    let _guard = POOL_TEST.lock().unwrap_or_else(|e| e.into_inner());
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

#[test]
fn revisiting_clipboard_image_hits_cache_synchronously_until_purged() {
    let img_a = format!("\0PNG 1×1\nP:{PNG}");
    let img_b = format!("\0PNG 2×2\nP:{PNG}");
    let mut cache = PreviewImageCache::default();

    // First visit decodes asynchronously and populates the decoded cache.
    assert!(cache.request(&img_a));
    let result_a = cache.take_job().unwrap().load(|_| unreachable!());
    assert!(cache.finish(result_a));
    assert!(cache.image.is_some());

    // Navigating away clears the active selection without dropping the cached RenderImage.
    cache.clear_active(|_| panic!("cached RenderImage must not be dropped on selection change"));
    assert!(cache.image.is_none());

    // Visit a different image.
    assert!(cache.request(&img_b));
    let result_b = cache.take_job().unwrap().load(|_| unreachable!());
    assert!(cache.finish(result_b));
    assert!(cache.image.is_some());

    // Navigate back to img_a: cache hit is synchronous, no background job needed.
    cache.clear_active(|_| panic!("cached RenderImage must not be dropped on selection change"));
    assert!(!cache.request(&img_a));
    assert!(cache.take_job().is_none());
    assert!(cache.image.is_some());

    // Full purge (hide/lock/frame change) releases all cached RenderImages and forces re-decode.
    let mut dropped = 0;
    cache.clear(|_| dropped += 1);
    assert_eq!(dropped, 2);
    assert!(cache.image.is_none());
    assert!(cache.request(&img_a));
}
