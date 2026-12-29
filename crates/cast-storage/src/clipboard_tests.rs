#[test]
fn clipboard_quota_ttl_and_tampered_lengths() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(&dir.path().join("db")).unwrap();
    db.unlock_with_keychain(&MemKeychain::empty(), 0);
    let limits = ClipboardLimits {
        items: 4,
        bytes: 900,
        ttl: 10,
    };
    let a = db.capture("a", None, 0, limits).unwrap();
    let b = db.capture("b", None, 1, limits).unwrap();
    assert!(db.pin(&a, true, limits).unwrap());
    assert!(db.pin(&b, true, limits).unwrap());
    let c = db.capture("c", None, 2, limits).unwrap();
    assert!(!db.pin(&c, true, limits).unwrap());
    db.conn
        .execute("UPDATE clipboard_items SET padded_blob_len=1", [])
        .unwrap();
    let d = db.capture("d", None, 3, limits).unwrap();
    assert!(db.decrypt_clipboard_item(&c).unwrap().is_none());
    assert_eq!(db.capture("d", None, 4, limits).unwrap(), d);
    db.prune(13, limits).unwrap();
    assert!(db.decrypt_clipboard_item(&d).unwrap().is_some());
    db.prune(14, limits).unwrap();
    assert_eq!(db.list_clipboard_previews(99).unwrap().len(), 2);
    assert_eq!(
        std::fs::metadata(dir.path().join("db-wal")).unwrap().len(),
        0
    );
    assert!(db.capture(&"x".repeat(2000), None, 16, limits).is_err());
    assert_eq!(db.list_clipboard_previews(99).unwrap().len(), 2);
    db.lock_and_zeroize(KeyStateKind::Locked);
    assert!(db.pin(&a, false, limits).is_err());
    assert!(db.prune(100, limits).is_err());
}

#[test]
fn clipboard_sequence_wraps_by_capture_order_regardless_of_pins() {
    let mut db = Store::memory().unwrap();
    db.unlock_with_keychain(&MemKeychain::empty(), 0);
    let limits = ClipboardLimits {
        items: 10,
        bytes: 4096,
        ttl: 60,
    };
    assert!(db.clipboard_at_offset(0).unwrap().is_none());
    let first = db.capture("first", None, 1, limits).unwrap();
    db.capture("next", None, 1, limits).unwrap();
    assert!(db.pin(&first, true, limits).unwrap());
    for (offset, expected) in ["next", "first", "next"].into_iter().enumerate() {
        assert_eq!(
            db.clipboard_at_offset(offset).unwrap().unwrap().as_str(),
            expected
        );
    }
}

#[test]
fn clipboard_byte_pin_headroom_and_same_second_duplicate() {
    let mut db = Store::memory().unwrap();
    db.unlock_with_keychain(&MemKeychain::empty(), 0);
    let limits = ClipboardLimits {
        items: 10,
        bytes: 640,
        ttl: 10,
    };
    let a = db.capture("a", None, 1, limits).unwrap();
    let b = db.capture("b", None, 1, limits).unwrap();
    assert!(db.pin(&a, true, limits).unwrap());
    assert!(!db.pin(&b, true, limits).unwrap());
    assert!(db.pin(&a, false, limits).unwrap());
    assert_eq!(db.capture("a", None, 1, limits).unwrap(), a);
    db.capture("c", None, 1, limits).unwrap();
    assert!(db.decrypt_clipboard_item(&b).unwrap().is_none());
    assert!(db.decrypt_clipboard_item(&a).unwrap().is_some());
}

#[test]
fn clipboard_no_payload_or_source_on_disk_and_aead_rejects_swapped_uid() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut db = Store::open(&path).unwrap();
    let keys = MemKeychain::empty();
    db.unlock_with_keychain(&keys, 0);
    let text = "a-very-specific-private-payload";
    let source = "io.private-source.app";
    let id = db.upsert_clipboard_text(text, Some(source), 2, 10).unwrap();
    for file in [&path, &dir.path().join("store.db-wal")] {
        let bytes = std::fs::read(file).unwrap();
        for secret in [text, source] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()));
        }
    }
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(db.unlock_with_keychain(&keys, 4), KeyStateKind::Unlocked);
    assert_eq!(
        db.decrypt_clipboard_item(&id).unwrap().unwrap().as_str(),
        text
    );
    db.conn
        .execute("UPDATE clipboard_items SET item_uid=zeroblob(16)", [])
        .unwrap();
    assert!(db.decrypt_clipboard_item(&[0; 16]).is_err());
    assert!(db.list_clipboard_previews(10).is_err());
}
#[test]
fn all_rows_remain_reachable_when_preview_budget_is_exhausted() {
    let mut db = Store::memory().unwrap();
    db.unlock_with_keychain(&MemKeychain::empty(), 0);
    let base = "✨".repeat(1366);
    for n in 0..1027 {
        db.insert_text(&format!("{n:04}{base}"), None, n, &|| false)
            .unwrap();
    }
    let rows = db.list_clipboard_previews(10000).unwrap();
    assert_eq!(rows.len(), 1027);
    assert!(rows.last().unwrap().preview.starts_with("0000"));
    assert!(rows.iter().map(|r| r.preview.capacity()).sum::<usize>() <= 4 * 1024 * 1024);
}

#[test]
fn cancel_between_decryptions_and_before_commit() {
    let mut db = Store::memory().unwrap();
    db.unlock_with_keychain(&MemKeychain::empty(), 0);
    let limits = ClipboardLimits {
        items: 4,
        bytes: 2048,
        ttl: 10,
    };
    for text in ["one", "two", "three"] {
        db.capture(text, None, 1, limits).unwrap();
    }
    let calls = std::cell::Cell::new(0);
    let cancel = || {
        calls.set(calls.get() + 1);
        calls.get() >= 2
    };
    assert!(db.list_previews_until(4, &cancel).is_err());
    assert_eq!(calls.get(), 2);
    calls.set(0);
    assert!(db.capture_until("four", None, 2, limits, &cancel).is_err());
    assert_eq!(db.list_clipboard_previews(4).unwrap().len(), 3);
    calls.set(0);
    assert!(matches!(
        db.capture_until(&"x".repeat(4096), None, 2, limits, &cancel),
        Err(StorageError::Quota)
    ));
    assert_eq!(calls.get(), 0);
}
