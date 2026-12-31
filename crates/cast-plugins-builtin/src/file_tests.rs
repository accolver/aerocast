use super::*;
use cast_platform::{MockPlatformBackend, OsProfile};

fn provider_with_backend() -> (Arc<MockPlatformBackend>, Box<dyn BuiltinPlugin>) {
    provider_with_profile(OsProfile::Macos)
}

fn provider_with_profile(profile: OsProfile) -> (Arc<MockPlatformBackend>, Box<dyn BuiltinPlugin>) {
    let backend = Arc::new(MockPlatformBackend {
        profile: Some(profile),
        ..Default::default()
    });
    let config = AeroCastConfig::default_for_profile(profile);
    let plugin = default_builtin_plugins(backend.clone(), config)
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.files")
        .expect("files provider");
    (backend, plugin)
}

fn provider() -> Box<dyn BuiltinPlugin> {
    provider_with_backend().1
}

#[test]
fn files_is_an_explicit_view_not_an_inline_provider() {
    let files = provider();
    assert_eq!(files.manifest().commands[0].mode, CommandMode::View);
    assert!(files.inline_query("notes", SimWallTime(0)).is_none());
    let entries = files.root_items();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].stable_key.as_str(), "builtin.files:search");
    assert_eq!(entries[0].title, "Search Files");
}

#[test]
fn files_actions_refuse_nonlocal_ambiguous_or_spoofed_targets() {
    let files = provider();
    let key = StableCommandKey::new("builtin.files", "search");
    for path in [
        "",
        "-exec",
        "file:///tmp/a",
        "https://example.com",
        "relative",
        "/tmp/bad\nfile",
        "/tmp/foo ",
        "/tmp/\u{202e}txt.exe",
        "/tmp/\0",
    ] {
        let payload = BTreeMap::from([("path".into(), path.into())]);
        assert!(matches!(
            files.execute(&key, "open", &payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes ' $");
    std::fs::write(&path, "").unwrap();
    let payload = BTreeMap::from([("path".into(), path.display().to_string())]);
    for action in ["copy-path", "copy_path"] {
        assert!(
            matches!(files.execute(&key, action, &payload, None), PluginActionOutcome::CopyToClipboard{text,..} if text == payload["path"])
        );
    }
    assert!(
        matches!(files.execute(&key, "copy-name", &payload, None), PluginActionOutcome::CopyToClipboard{text,..} if text=="notes ' $")
    );
    assert!(matches!(
        files.execute(&key, "delete", &payload, None),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn search_exposes_rich_file_actions_and_quicklook_dismiss_behavior() {
    let (backend, files) = provider_with_backend();
    let dir = tempfile::tempdir().unwrap();
    let txt = dir.path().join("notes.md");
    let png = dir.path().join("diagram.png");
    std::fs::write(&txt, "# Notes").unwrap();
    std::fs::write(&png, b"\x89PNG").unwrap();
    *backend.files.lock().unwrap() = vec![
        txt.to_string_lossy().into_owned(),
        png.to_string_lossy().into_owned(),
    ];

    let rows = files.search("", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows[0]
            .subtitle
            .as_deref()
            .is_some_and(|s| s.ends_with("notes.md"))
    );
    assert!(
        rows[1]
            .subtitle
            .as_deref()
            .is_some_and(|s| s.ends_with("diagram.png"))
    );
    let ids: Vec<&str> = rows[0].actions.iter().map(|a| a.id.0.as_str()).collect();
    assert_eq!(&ids[..3], &["open", "copy-path", "reveal"]);
    for id in [
        "quicklook",
        "copy-name",
        "duplicate",
        "compress",
        "editor",
        "terminal",
        "copy-text",
        "copy-url",
        "copy-link",
    ] {
        assert!(ids.contains(&id));
    }
    assert!(
        !rows[1]
            .actions
            .iter()
            .any(|a| matches!(a.id.0.as_str(), "copy-text" | "editor"))
    );
    assert!(rows[1].actions.iter().any(|a| a.id.0 == "open-preview"));
    assert_eq!(rows[0].actions[0].shortcut.as_deref(), Some("Enter"));
    assert_eq!(rows[0].actions[1].shortcut.as_deref(), Some("Mod+Enter"));
    assert!(rows[0].actions.last().unwrap().destructive);

    // Binary and text previews both stay in the launcher.
    assert!(!files.dismiss_before_execute(&rows[0].stable_key, "quicklook", &rows[0].payload));
    assert!(!files.dismiss_before_execute(&rows[1].stable_key, "quicklook", &rows[1].payload));
    assert!(matches!(
        files.execute(&rows[1].stable_key, "quicklook", &rows[1].payload, None),
        PluginActionOutcome::PushDetailWithActions { markdown, metadata, .. }
            if markdown.is_empty() && metadata.iter().any(|(k, v)| k == "Path" && v == &png.to_string_lossy())
    ));

    // Platforms without Quick Look can still show metadata and file actions.
    let (_linux_backend, linux_files) = provider_with_profile(OsProfile::LinuxWaylandLayerShell);
    assert!(!linux_files.dismiss_before_execute(
        &rows[1].stable_key,
        "quicklook",
        &rows[1].payload
    ));
    assert!(matches!(
        linux_files.execute(&rows[1].stable_key, "quicklook", &rows[1].payload, None),
        PluginActionOutcome::PushDetailWithActions { .. }
    ));
}

#[test]
fn folder_actions_and_bounded_file_copies() {
    let (backend, files) = provider_with_backend();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes #1.md");
    std::fs::write(&file, "hello").unwrap();
    *backend.files.lock().unwrap() =
        vec![dir.path().display().to_string(), file.display().to_string()];
    let rows = files.search("", 2, &|| false).unwrap();
    assert!(rows[0].actions.iter().any(|a| a.id.0 == "terminal"));
    assert!(
        !rows[0]
            .actions
            .iter()
            .any(|a| matches!(a.id.0.as_str(), "copy-text" | "duplicate" | "copy-stem"))
    );
    let run = |id| files.execute(&rows[1].stable_key, id, &rows[1].payload, None);
    assert!(
        matches!(run("copy-text"), PluginActionOutcome::CopyToClipboard { text, concealed: true, .. } if text == "hello")
    );
    assert!(
        matches!(run("copy-url"), PluginActionOutcome::CopyToClipboard { text, .. } if text.ends_with("notes%20%231.md"))
    );
    std::fs::write(&file, vec![b'x'; 65537]).unwrap();
    assert!(matches!(run("copy-text"), PluginActionOutcome::Error(_)));
    #[cfg(unix)]
    {
        let other = dir.path().join("other.md");
        std::fs::write(&other, "private").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(other, file).unwrap();
        for id in ["copy-text", "editor", "terminal"] {
            assert!(matches!(run(id), PluginActionOutcome::Error(_)));
        }
    }
}

#[test]
fn duplicate_copies_without_clobbering_and_rejects_symlinks() {
    let files = provider();
    let key = StableCommandKey::new("builtin.files", "search");
    let dir = tempfile::tempdir().unwrap();
    let orig = dir.path().join("report.txt");
    std::fs::write(&orig, "v1").unwrap();
    let payload = BTreeMap::from([("path".into(), orig.to_string_lossy().into_owned())]);

    assert!(matches!(
        files.execute(&key, "duplicate", &payload, None),
        PluginActionOutcome::Done {
            hide_overlay: false,
            ..
        }
    ));
    let copy1 = dir.path().join("report copy.txt");
    assert_eq!(std::fs::read_to_string(&copy1).unwrap(), "v1");

    // Mutate original and duplicate again -> creates "report copy 2.txt" without overwriting copy 1.
    std::fs::write(&orig, "v2").unwrap();
    assert!(matches!(
        files.execute(&key, "duplicate", &payload, None),
        PluginActionOutcome::Done { .. }
    ));
    let copy2 = dir.path().join("report copy 2.txt");
    assert_eq!(std::fs::read_to_string(&copy1).unwrap(), "v1");
    assert_eq!(std::fs::read_to_string(&copy2).unwrap(), "v2");

    #[cfg(unix)]
    {
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&orig, &link).unwrap();
        let link_payload = BTreeMap::from([("path".into(), link.to_string_lossy().into_owned())]);
        assert!(matches!(
            files.execute(&key, "duplicate", &link_payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
}

#[test]
fn quicklook_previews_text_files_and_rejects_symlinks() {
    let files = provider();
    let key = StableCommandKey::new("builtin.files", "search");
    let dir = tempfile::tempdir().unwrap();
    let json_path = dir.path().join("config.json");
    std::fs::write(&json_path, r#"{"hello":"world"}"#).unwrap();
    let payload = BTreeMap::from([("path".into(), json_path.to_string_lossy().into_owned())]);

    match files.execute(&key, "quicklook", &payload, None) {
        PluginActionOutcome::PushDetail {
            title,
            markdown,
            metadata,
        } => {
            assert_eq!(title, "config.json");
            assert!(markdown.contains(r#"{"hello":"world"}"#));
            assert!(
                metadata
                    .iter()
                    .any(|(k, v)| k == "Path" && v == &json_path.to_string_lossy())
            );
            assert!(metadata.iter().any(|(k, _)| k == "Size"));
            assert!(metadata.iter().any(|(k, v)| k == "Type" && v == "JSON"));
        }
        other => panic!("expected PushDetail, got {other:?}"),
    }

    // Large text files (> 64 KiB) return bounded metadata detail without panicking.
    let big = dir.path().join("huge.txt");
    std::fs::write(&big, vec![b'a'; 70 * 1024]).unwrap();
    let big_payload = BTreeMap::from([("path".into(), big.to_string_lossy().into_owned())]);
    match files.execute(&key, "quicklook", &big_payload, None) {
        PluginActionOutcome::PushDetail { markdown, .. } => {
            assert!(markdown.contains("64 KiB"));
        }
        other => panic!("expected PushDetail for large file, got {other:?}"),
    }

    #[cfg(unix)]
    {
        let link = dir.path().join("alias.json");
        std::os::unix::fs::symlink(&json_path, &link).unwrap();
        let link_payload = BTreeMap::from([("path".into(), link.to_string_lossy().into_owned())]);
        assert!(matches!(
            files.execute(&key, "quicklook", &link_payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
}

#[test]
fn trash_invokes_backend_and_session_lock_blocks_every_action() {
    let (backend, files) = provider_with_backend();
    let key = StableCommandKey::new("builtin.files", "search");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("old.txt");
    std::fs::write(&target, "bye").unwrap();
    let payload = BTreeMap::from([("path".into(), target.to_string_lossy().into_owned())]);

    assert!(matches!(
        files.execute(&key, "trash", &payload, None),
        PluginActionOutcome::Done {
            hide_overlay: false,
            hud: Some(_),
            toast: None,
        }
    ));
    assert_eq!(*backend.trashed_paths.lock().unwrap(), vec![target.clone()]);

    // Lock session: search returns empty and every action is rejected.
    backend.trashed_paths.lock().unwrap().clear();
    *backend.files.lock().unwrap() = vec![target.to_string_lossy().into_owned()];
    *backend.locked.lock().unwrap() = true;
    assert!(files.search("", 10, &|| false).unwrap().is_empty());
    for action in [
        "open",
        "reveal",
        "quicklook",
        "open-preview",
        "email",
        "terminal",
        "editor",
        "copy-text",
        "copy-path",
        "copy-name",
        "duplicate",
        "compress",
        "trash",
    ] {
        assert!(matches!(
            files.execute(&key, action, &payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
    assert!(backend.trashed_paths.lock().unwrap().is_empty());
}
