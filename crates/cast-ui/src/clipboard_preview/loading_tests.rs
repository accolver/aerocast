use super::*;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

#[test]
fn invalid_previews_are_cached_until_selection_changes() {
    let mut cache = PreviewImageCache::default();
    for value in ["/nonexistent/invalid.png", "\0PNG 1×1\nP:bad"] {
        assert!(cache.request(value));
        let result = cache.take_job().unwrap().load();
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
    let result = std::thread::spawn(move || job.load()).join().unwrap();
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
    let result = cache.take_job().unwrap().load();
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
fn rapid_selection_replaces_pending_work_and_purge_rejects_late_pixels() {
    let value = format!("\0PNG 1×1\nP:{PNG}");
    let mut cache = PreviewImageCache::default();
    assert!(cache.request(&value));
    let stale = cache.take_job().unwrap();
    for i in 0..100 {
        cache.clear(|_| unreachable!());
        assert!(!cache.request(&format!("/not-selected-{i}.jpg")));
    }
    cache.clear(|_| unreachable!());
    assert!(!cache.request(&value));
    assert!(!cache.finish(stale.load()));
    assert!(cache.image.is_none());
    let latest = cache.take_job().unwrap();
    assert!(cache.take_job().is_none());
    let result = latest.load();
    assert!(result.image.is_some());
    cache.clear(|_| unreachable!());
    assert!(!cache.finish(result));
    assert!(cache.image.is_none());
    assert!(cache.take_job().is_none());
    assert!(cache.request(&value));
}
