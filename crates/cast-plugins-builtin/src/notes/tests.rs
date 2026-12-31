use super::*;
use cast_platform::MockPlatformBackend;

fn configured(root: &Path, obsidian: bool) -> Box<dyn BuiltinPlugin> {
    let backend = Arc::new(MockPlatformBackend::default());
    let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
    let prefs = &mut cfg
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences;
    prefs.insert("directory".into(), root.display().to_string());
    prefs.insert("obsidian".into(), obsidian.to_string());
    plugin(&cfg, backend)
}

fn run(notes: &dyn BuiltinPlugin, row: &CatalogEntry, action: &str) -> PluginActionOutcome {
    notes.execute(&row.stable_key, action, &row.payload, None)
}

#[test]
fn search_never_creates_directory_and_capture_saves_literal_text() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("missing");
    let notes = configured(&root, false);
    assert!(notes.search_on_empty());
    assert!(notes.search("", 10, &|| false).unwrap().is_empty());
    let rows = notes
        .search("+ https://example.org/a?b=1", 10, &|| false)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!root.exists());
    assert!(matches!(
        run(&*notes, &rows[0], "capture"),
        PluginActionOutcome::Done { .. }
    ));
    let rows = notes.search("EXAMPLE", 10, &|| false).unwrap();
    assert!(matches!(run(&*notes, &rows[0], "preview"),
        PluginActionOutcome::PushDetailWithActions { markdown, actions, .. }
        if markdown == "https://example.org/a?b=1\n" && actions[0].id.0 == "open"
            && actions.iter().any(|a| a.id.0 == "copy")
            && !actions.iter().any(|a| a.id.0 == "obsidian")));
    assert!(matches!(run(&*notes, &rows[0], "folder"),
        PluginActionOutcome::OpenTarget { target, .. } if Path::new(&target) == root));
    assert_eq!(notes.root_items().len(), 1);
    assert!(notes.search("", 10, &|| true).unwrap().is_empty());
    assert!(notes.search("example", 0, &|| false).unwrap().is_empty());
}

#[test]
fn create_is_exclusive_and_obsidian_is_opt_in() {
    let tmp = tempfile::tempdir().unwrap();
    let notes = configured(tmp.path(), true);
    let rows = notes.search("A & #β", 10, &|| false).unwrap();
    let create = rows.iter().find(|r| r.actions[0].id.0 == "create").unwrap();
    let path = tmp.path().join("A & #β.md");
    assert!(
        matches!(run(&*notes, create, "create"), PluginActionOutcome::OpenTarget { target, .. } if Path::new(&target) == path)
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "# A & #β\n\n");
    fs::write(&path, "edited").unwrap();
    assert!(matches!(
        run(&*notes, create, "create"),
        PluginActionOutcome::Error(_)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "edited");
    let rows = notes.search("", 1, &|| false).unwrap();
    let PluginActionOutcome::OpenTarget { target, .. } = run(&*notes, &rows[0], "obsidian") else {
        panic!("expected an Obsidian URL");
    };
    let directory = cast_script::percent_encode_rfc3986(tmp.path().to_str().unwrap());
    let separator = if cfg!(windows) { "%5C" } else { "%2F" };
    assert_eq!(
        target,
        format!("obsidian://open?path={directory}{separator}A%20%26%20%23%CE%B2.md")
    );
    assert!(matches!(
        run(&*configured(tmp.path(), false), &rows[0], "obsidian"),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn reject_traversal_and_recheck_files_after_search() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("notes");
    fs::create_dir(&root).unwrap();
    let notes = configured(&root, false);
    fs::write(tmp.path().join("outside.md"), "private").unwrap();
    fs::write(root.join("inside.md"), "ok").unwrap();
    fs::write(root.join(".private.md"), "hidden").unwrap();
    fs::write(root.join("ignored.txt"), "ignored").unwrap();
    let rows = notes.search("", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 1);
    let mut forged = rows[0].clone();
    forged.payload.insert("name".into(), "../outside.md".into());
    forged.payload.insert("text".into(), "../new".into());
    for action in ["preview", "open", "create"] {
        assert!(matches!(
            run(&*notes, &forged, action),
            PluginActionOutcome::Error(_)
        ));
    }
    assert!(!tmp.path().join("new.md").exists());
    fs::remove_file(root.join("inside.md")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(tmp.path().join("outside.md"), root.join("inside.md")).unwrap();
    assert!(notes.search("", 10, &|| false).unwrap().is_empty());
    assert!(matches!(
        run(&*notes, &rows[0], "open"),
        PluginActionOutcome::Error(_)
    ));
    assert!(matches!(
        run(&*notes, &rows[0], "preview"),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn strips_md_case_insensitively_and_rejects_windows_reserved_names() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("private-notes");
    let notes = configured(&root, false);
    let rows = notes.search("Project.MD", 10, &|| false).unwrap();
    let create = rows.iter().find(|r| r.actions[0].id.0 == "create").unwrap();
    assert!(matches!(
        run(&*notes, create, "create"),
        PluginActionOutcome::OpenTarget { target, .. } if Path::new(&target) == root.join("Project.md")
    ));
    assert_eq!(
        fs::read_to_string(root.join("Project.md")).unwrap(),
        "# Project\n\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(root.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }

    for reserved in [
        "CON",
        "prn",
        "Aux",
        "NUL",
        "COM1",
        "com9",
        "LPT1",
        "lpt9",
        "con.extra",
    ] {
        assert!(
            note_path(&root, &format!("{reserved}.md")).is_none(),
            "{reserved}"
        );
        let mut forged = create.clone();
        forged.payload.insert("text".into(), reserved.into());
        assert!(matches!(
            run(&*notes, &forged, "create"),
            PluginActionOutcome::Error(_)
        ));
    }
}

#[test]
fn fails_closed_when_session_locked() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("secret.md"), "top secret content").unwrap();
    let backend = Arc::new(MockPlatformBackend::default());
    let mut cfg = AeroCastConfig::default_for_profile(backend.profile());
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("directory".into(), tmp.path().display().to_string());
    let notes = plugin(&cfg, backend.clone());
    let rows = notes.search("top secret", 10, &|| false).unwrap();
    let note_row = rows
        .iter()
        .find(|r| r.payload.get("name").map(String::as_str) == Some("secret.md"))
        .expect("secret.md should be found when unlocked");

    *backend.locked.lock().unwrap() = true;
    assert!(
        notes
            .search("top secret", 10, &|| false)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        run(&*notes, note_row, "preview"),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
}
