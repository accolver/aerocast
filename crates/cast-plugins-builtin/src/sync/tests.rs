use super::*;

const PROFILE: OsProfile = OsProfile::LinuxX11;
static TEST_SYNC_SERIAL: Mutex<()> = Mutex::new(());

fn settings(src: &str) -> Settings {
    portable(&AeroCastConfig::parse_for_profile(src, PROFILE).unwrap()).unwrap()
}

fn test_sync(
    repo: Option<PathBuf>,
    backend: Arc<cast_platform::MockPlatformBackend>,
    include: Vec<String>,
    local: Result<Settings, String>,
    config_path: Option<PathBuf>,
    bundle_paths: Option<bundle::BundlePaths>,
) -> SettingsSync {
    SettingsSync {
        repo,
        profile: PROFILE,
        backend,
        include,
        snippets_file: "~/.config/aerocast/snippets.toml".into(),
        local,
        config_path,
        bundle_paths,
    }
}

#[test]
fn preview_uses_local_scope_without_a_repository() {
    let sync = test_sync(
        None,
        Arc::new(cast_platform::MockPlatformBackend::default()),
        vec!["config".into()],
        Ok(settings("[general]\ntheme='forest'")),
        None,
        None,
    );
    let preview = |id| {
        sync.execute(
            &StableCommandKey::new(ID, id),
            "preview-sync",
            &BTreeMap::new(),
            None,
        )
    };
    assert!(
        matches!(preview("sync"), PluginActionOutcome::PushDetail { markdown, .. }
        if markdown.contains("forest"))
    );
    assert!(matches!(
        preview("export-bundle"),
        PluginActionOutcome::Error(_)
    ));
}

#[test]
fn snapshot_only_contains_validated_scalars() {
    let local = settings(
        r#"
        # secret comment
        [general]
        theme = "forest"
        [plugins."builtin.sync".preferences]
        repository = "/private/path"
        [aliases]
        "builtin.clipboard:history" = "private-alias"
        [[quicklinks]]
        id = "private"
        name = "Private"
        url = "https://example.com/?key=secret"
    "#,
    );
    let text = encode(&local);
    assert!(!text.contains("secret") && !text.contains("private") && !text.contains("clipboard"));
    assert_eq!(decode(&text, PROFILE).unwrap(), local);
    for invalid in [
        format!("{text}\n[ipc]\nallow-cli-clipboard = true\n"),
        text.replace("forest", "secret"),
        text.replace("max-results = 50", "max-results = 500"),
        format!("{text}# hand-edited\n"),
    ] {
        assert!(decode(&invalid, PROFILE).is_err());
    }
}

#[test]
fn merge_keeps_local_changes_and_comments_and_refuses_conflicts_atomically() {
    let src = "# keep\n[general]\ntheme = 'dark' # color\n[search]\nmax-results = 20\n[clipboard]\nenabled = true\n";
    let mut doc: DocumentMut = src.parse().unwrap();
    let local = settings(src);
    let base = settings("");
    let conflict = settings("[general]\ntheme = 'light'\n[search]\nmax-results = 35");
    assert!(
        merge(&mut doc, PROFILE, &local, Some(&base), &conflict)
            .unwrap_err()
            .contains("search.max-results")
    );
    assert_eq!(doc.to_string(), src);
    let incoming = settings("[general]\ntheme = 'light'");
    assert!(merge(&mut doc, PROFILE, &local, None, &incoming).is_err());
    merge(&mut doc, PROFILE, &local, Some(&base), &incoming).unwrap();
    let saved = doc.to_string();
    assert!(
        saved.contains("# color") && saved.contains("# keep") && saved.contains("enabled = true")
    );
    assert_eq!(
        settings(&saved),
        settings("[general]\ntheme = 'light'\n[search]\nmax-results = 20")
    );
}

#[test]
fn first_import_can_fill_missing_fields_but_not_override_os_or_stale_edits() {
    let remote = settings("[search]\nmax-results = 15");
    let mut doc = DocumentMut::new();
    merge(&mut doc, PROFILE, &settings(""), None, &remote).unwrap();
    assert_eq!(settings(&doc.to_string()), remote);
    for src in [
        "[os.linux.search]\nmax-results = 50",
        "[search]\nmax-results = 40",
    ] {
        let mut doc = src.parse().unwrap();
        assert!(
            merge(
                &mut doc,
                PROFILE,
                &settings(""),
                Some(&settings("")),
                &remote
            )
            .is_err()
        );
    }
}

#[test]
fn local_bare_git_round_trip_rejects_competing_push() {
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    let a = dir.path().join("a.git");
    let b = dir.path().join("b.git");
    for path in [&origin, &a, &b] {
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
        if path != &origin {
            assert!(
                Command::new("git")
                    .current_dir(path)
                    .args(["remote", "add", "origin"])
                    .arg(&origin)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }
    let first = git::Repo::open(&a, &|| false).unwrap();
    let second = git::Repo::open(&b, &|| false).unwrap();
    assert!(first.fetch().unwrap().is_none());
    let text = encode(&settings(""));
    let base = first.publish(&text, None).unwrap();
    first.remember(&base, None).unwrap();
    assert_eq!(first.baseline().unwrap().as_ref(), Some(&base));
    assert_eq!(second.fetch().unwrap().as_ref(), Some(&base));
    assert_eq!(second.snapshot(&base).unwrap(), text);
    let next = first
        .publish(&encode(&settings("[general]\ntheme = 'plum'")), Some(&base))
        .unwrap();
    assert!(
        second
            .publish(
                &encode(&settings("[general]\ntheme = 'light'")),
                Some(&base)
            )
            .is_err()
    );
    assert_eq!(second.fetch().unwrap().as_ref(), Some(&next));
    second.require_ancestor(&base, &next).unwrap();
}

#[test]
fn ls_remote_requires_exact_unique_branch_match() {
    let oid_a = "a".repeat(40);
    let oid_b = "b".repeat(40);
    assert_eq!(git::parse_ls_remote("").unwrap(), None);
    assert_eq!(
        git::parse_ls_remote(&format!("{oid_a}\trefs/heads/aerocast-settings-other\n")).unwrap(),
        None
    );
    assert_eq!(
        git::parse_ls_remote(&format!(
            "{oid_a}\trefs/tags/refs/heads/aerocast-settings\n"
        ))
        .unwrap(),
        None
    );
    assert_eq!(
        git::parse_ls_remote(&format!(
            "{oid_b}\trefs/tags/aerocast-settings\n{oid_a}\trefs/heads/aerocast-settings\n"
        ))
        .unwrap(),
        Some(oid_a.clone())
    );
    assert!(
        git::parse_ls_remote(&format!(
            "{oid_a}\trefs/heads/aerocast-settings\n{oid_b}\trefs/heads/aerocast-settings\n"
        ))
        .is_err()
    );
    assert!(git::parse_ls_remote("malformed-line").is_err());
}

#[test]
fn export_rejects_stale_local_settings_when_disk_changed() {
    let _serial = TEST_SYNC_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    let local_repo = dir.path().join("local.git");
    for path in [&origin, &local_repo] {
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }
    assert!(
        Command::new("git")
            .current_dir(&local_repo)
            .args(["remote", "add", "origin"])
            .arg(&origin)
            .status()
            .unwrap()
            .success()
    );

    let cfg_path = dir.path().join("aerocast.toml");
    std::fs::write(&cfg_path, "[general]\ntheme = 'light'\n").unwrap();
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let stale_sync = test_sync(
        Some(local_repo.clone()),
        backend.clone(),
        vec!["config".into()],
        Ok(settings("[general]\ntheme = 'dark'\n")),
        Some(cfg_path.clone()),
        None,
    );
    let err = stale_sync.run("export", &|| false).unwrap_err();
    assert_eq!(err, "Local settings changed; reload and retry");
    // Verify nothing was published to origin.
    let repo = git::Repo::open(&local_repo, &|| false).unwrap();
    assert!(repo.fetch().unwrap().is_none());

    // Once local matches disk, export succeeds.
    let fresh_sync = test_sync(
        Some(local_repo.clone()),
        backend,
        vec!["config".into()],
        Ok(settings("[general]\ntheme = 'light'\n")),
        Some(cfg_path),
        None,
    );
    assert!(matches!(
        fresh_sync.run("export", &|| false).unwrap(),
        PluginActionOutcome::Done { .. }
    ));
    assert!(repo.fetch().unwrap().is_some());
}

#[test]
fn encrypted_bundle_export_import_round_trip_and_wrong_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let src_dir = dir.path().join("src");
    let dst_dir = dir.path().join("dst");
    std::fs::create_dir_all(src_dir.join("workspaces")).unwrap();
    std::fs::create_dir_all(&dst_dir).unwrap();

    let src_cfg = "[general]\ntheme = \"forest\"\n[search]\nmax-results = 42\n";
    let src_snip = "[[snippets]]\nid = \"sig\"\nname = \"Signature\"\ntext = \"Best, AeroCast\"\n";
    let src_ws = r#"{"apps":["org.example.Editor"],"urls":["https://docs.rs"]}"#;
    std::fs::write(src_dir.join("aerocast.toml"), src_cfg).unwrap();
    std::fs::write(src_dir.join("snippets.toml"), src_snip).unwrap();
    std::fs::write(src_dir.join("workspaces/coding.json"), src_ws).unwrap();
    let favorites = vec![
        "builtin.clipboard:history".to_string(),
        "builtin.sync:export".into(),
    ];
    cast_storage::Store::open(&src_dir.join("store.db"))
        .unwrap()
        .save_favorites(&favorites)
        .unwrap();

    let backup_file = dir.path().join("export.aerocast-backup");
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());

    let exporter = test_sync(
        None,
        backend.clone(),
        vec!["config".into(), "snippets".into(), "workspaces".into()],
        Ok(settings(src_cfg)),
        None,
        Some(bundle::BundlePaths {
            config_path: src_dir.join("aerocast.toml"),
            snippets_path: src_dir.join("snippets.toml"),
            workspaces_dir: src_dir.join("workspaces"),
            store_path: src_dir.join("store.db"),
        }),
    );

    let export_key = StableCommandKey::new(ID, "export-bundle");
    let import_key = StableCommandKey::new(ID, "import-bundle");

    // PushForm verification for both commands.
    let export_form = exporter.execute(&export_key, "export-bundle", &BTreeMap::new(), None);
    assert!(matches!(
        export_form,
        PluginActionOutcome::PushForm { ref fields, .. }
            if fields.len() == 2 && fields[0].id == "path" && fields[1].id == "passphrase"
    ));
    let import_form = exporter.execute(&import_key, "import-bundle", &BTreeMap::new(), None);
    assert!(matches!(
        import_form,
        PluginActionOutcome::PushForm { ref fields, .. }
            if fields.len() == 2 && fields[0].id == "path" && fields[1].id == "passphrase"
    ));

    // Export succeeds and returns HUD message.
    let export_vals = BTreeMap::from([
        ("path".into(), backup_file.display().to_string()),
        ("passphrase".into(), "correct-horse-battery".into()),
    ]);
    let exported = exporter.submit_form(&export_key, &export_vals, &|| false);
    assert!(matches!(
        exported,
        PluginActionOutcome::Done {
            hud: Some(ref msg),
            ..
        } if msg == "Encrypted backup exported"
    ));
    assert!(backup_file.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&backup_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    let importer = test_sync(
        None,
        backend,
        vec!["config".into(), "snippets".into(), "workspaces".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: dst_dir.join("aerocast.toml"),
            snippets_path: dst_dir.join("snippets.toml"),
            workspaces_dir: dst_dir.join("workspaces"),
            store_path: dst_dir.join("store.db"),
        }),
    );

    // Wrong passphrase fails and leaves destination untouched.
    let wrong_vals = BTreeMap::from([
        ("path".into(), backup_file.display().to_string()),
        ("passphrase".into(), "wrong-passphrase-123".into()),
    ]);
    assert!(matches!(
        importer.submit_form(&import_key, &wrong_vals, &|| false),
        PluginActionOutcome::Error(ref msg) if msg.contains("Wrong passphrase")
    ));
    assert!(!dst_dir.join("aerocast.toml").exists());

    // Correct passphrase restores all files and returns ReloadConfig.
    let imported = importer.submit_form(&import_key, &export_vals, &|| false);
    assert!(matches!(imported, PluginActionOutcome::ReloadConfig));
    assert_eq!(
        std::fs::read_to_string(dst_dir.join("aerocast.toml")).unwrap(),
        src_cfg
    );
    assert_eq!(
        std::fs::read_to_string(dst_dir.join("snippets.toml")).unwrap(),
        src_snip
    );
    assert_eq!(
        std::fs::read_to_string(dst_dir.join("workspaces/coding.json")).unwrap(),
        src_ws
    );
    assert_eq!(
        cast_storage::Store::open(&dst_dir.join("store.db"))
            .unwrap()
            .load_favorites()
            .unwrap(),
        favorites
    );
}

#[cfg(unix)]
#[test]
fn backup_rejects_late_symlink_before_replacing_config() {
    let dir = tempfile::tempdir().unwrap();
    let paths = bundle::BundlePaths {
        config_path: dir.path().join("config"),
        snippets_path: dir.path().join("snippets"),
        workspaces_dir: dir.path().join("workspaces"),
        store_path: dir.path().join("store.db"),
    };
    std::fs::write(&paths.config_path, "[general]\ntheme='forest'\n").unwrap();
    std::fs::write(&paths.snippets_path, "snippets=[]").unwrap();
    let file = dir.path().join("backup");
    bundle::export_bundle(file.to_str().unwrap(), "correct-horse", &paths, &|| false).unwrap();
    std::fs::write(&paths.config_path, "# keep").unwrap();
    std::fs::remove_file(&paths.snippets_path).unwrap();
    std::os::unix::fs::symlink(&paths.config_path, &paths.snippets_path).unwrap();
    assert!(
        bundle::import_bundle(
            file.to_str().unwrap(),
            "correct-horse",
            OsProfile::current_default(),
            &paths,
            &|| false
        )
        .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(paths.config_path).unwrap(),
        "# keep"
    );
}

#[test]
fn import_bundle_rejects_invalid_config_before_overwriting_disk() {
    let dir = tempfile::tempdir().unwrap();
    let existing_cfg = dir.path().join("aerocast.toml");
    let existing_snip = dir.path().join("snippets.toml");
    std::fs::write(&existing_cfg, "[general]\ntheme = \"dark\"\n").unwrap();
    std::fs::write(
        &existing_snip,
        "[[snippets]]\nid = \"keep\"\nname = \"Keep\"\ntext = \"original\"\n",
    )
    .unwrap();

    // Craft an encrypted bundle containing an invalid config (out-of-bounds max-results).
    let bad_bundle = cast_storage::bundle::SettingsBundle {
        version: cast_storage::bundle::BUNDLE_VERSION,
        exported_epoch_secs: 1_750_000_000,
        config_toml: Some("[search]\nmax-results = 99999\n".into()),
        snippets_toml: Some(
            "[[snippets]]\nid = \"new\"\nname = \"New\"\ntext = \"overwritten\"\n".into(),
        ),
        favorites: vec![],
        workspaces: BTreeMap::new(),
    };
    let encrypted =
        cast_storage::bundle::encrypt_bundle(&bad_bundle, "strong-passphrase-99").unwrap();
    let bundle_path = dir.path().join("bad.aerocast-backup");
    std::fs::write(&bundle_path, encrypted).unwrap();

    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let sync = test_sync(
        None,
        backend,
        vec!["config".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: existing_cfg.clone(),
            snippets_path: existing_snip.clone(),
            workspaces_dir: dir.path().join("workspaces"),
            store_path: dir.path().join("store.db"),
        }),
    );

    let vals = BTreeMap::from([
        ("path".into(), bundle_path.display().to_string()),
        ("passphrase".into(), "strong-passphrase-99".into()),
    ]);
    let outcome = sync.submit_form(&StableCommandKey::new(ID, "import-bundle"), &vals, &|| {
        false
    });
    assert!(matches!(outcome, PluginActionOutcome::Error(_)));

    // Neither config nor snippets were overwritten.
    assert_eq!(
        std::fs::read_to_string(&existing_cfg).unwrap(),
        "[general]\ntheme = \"dark\"\n"
    );
    assert!(
        std::fs::read_to_string(&existing_snip)
            .unwrap()
            .contains("original")
    );
}

#[test]
fn sync_and_bundle_enforce_session_lock_and_forbid_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    *backend.locked.lock().unwrap() = true;

    let sync = test_sync(
        None,
        backend,
        vec!["config".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: dir.path().join("aerocast.toml"),
            snippets_path: dir.path().join("snippets.toml"),
            workspaces_dir: dir.path().join("workspaces"),
            store_path: dir.path().join("store.db"),
        }),
    );

    let export_key = StableCommandKey::new(ID, "export-bundle");
    let import_key = StableCommandKey::new(ID, "import-bundle");
    assert!(matches!(
        sync.execute(&export_key, "export-bundle", &BTreeMap::new(), None),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
    let vals = BTreeMap::from([
        (
            "path".into(),
            dir.path()
                .join("locked.aerocast-backup")
                .display()
                .to_string(),
        ),
        ("passphrase".into(), "correct-horse-battery".into()),
    ]);
    assert!(matches!(
        sync.submit_form(&export_key, &vals, &|| false),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
    assert!(matches!(
        sync.submit_form(&import_key, &vals, &|| false),
        PluginActionOutcome::Error(msg) if msg == "Session locked"
    ));
    assert_eq!(sync.run("export", &|| false).unwrap_err(), "Session locked");

    // Secret snippets and credentialed workspace URLs are forbidden in Git sync.
    assert!(
        validate_git_snippets(
            "[[snippets]]\nid = \"aws-api-key\"\nname = \"Key\"\ntext = \"secret\"\n"
        )
        .is_err()
    );
    let mut bad_ws = BTreeMap::new();
    bad_ws.insert(
        "work".into(),
        r#"{"urls":["https://user:pass@example.com/app"]}"#.into(),
    );
    assert!(validate_git_workspaces(&bad_ws).is_err());
}

#[test]
fn git_sync_respects_sync_include_for_snippets_and_workspaces() {
    let _serial = TEST_SYNC_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if Command::new("git").arg("--version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    let repo_a = dir.path().join("a.git");
    let repo_b = dir.path().join("b.git");
    for path in [&origin, &repo_a, &repo_b] {
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
        if path != &origin {
            assert!(
                Command::new("git")
                    .current_dir(path)
                    .args(["remote", "add", "origin"])
                    .arg(&origin)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }

    let a_dir = dir.path().join("dev-a");
    let b_dir = dir.path().join("dev-b");
    std::fs::create_dir_all(a_dir.join("workspaces")).unwrap();
    std::fs::create_dir_all(b_dir.join("workspaces")).unwrap();
    let snip_src = "[[snippets]]\nid = \"greet\"\nname = \"Greeting\"\ntext = \"Hello!\"\n";
    let ws_src = r#"{"apps":["org.example.Term"],"urls":["https://docs.rs"]}"#;
    std::fs::write(a_dir.join("snippets.toml"), snip_src).unwrap();
    std::fs::write(a_dir.join("workspaces/dev.json"), ws_src).unwrap();
    let keys = vec!["builtin.apps:editor".to_owned(), "builtin.sync:sync".into()];
    cast_storage::Store::open(&a_dir.join("store.db"))
        .unwrap()
        .save_favorites(&keys)
        .unwrap();

    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let sync_a = test_sync(
        Some(repo_a),
        backend.clone(),
        vec!["snippets".into(), "workspaces".into(), "favorites".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: a_dir.join("aerocast.toml"),
            snippets_path: a_dir.join("snippets.toml"),
            workspaces_dir: a_dir.join("workspaces"),
            store_path: a_dir.join("store.db"),
        }),
    );
    assert!(matches!(
        sync_a.run("export", &|| false).unwrap(),
        PluginActionOutcome::Done { .. }
    ));

    let sync_b = test_sync(
        Some(repo_b),
        backend,
        vec!["snippets".into(), "workspaces".into(), "favorites".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: b_dir.join("aerocast.toml"),
            snippets_path: b_dir.join("snippets.toml"),
            workspaces_dir: b_dir.join("workspaces"),
            store_path: b_dir.join("store.db"),
        }),
    );
    assert!(matches!(
        sync_b.run("import", &|| false).unwrap(),
        PluginActionOutcome::ReloadConfig
    ));
    assert_eq!(
        std::fs::read_to_string(b_dir.join("snippets.toml")).unwrap(),
        snip_src
    );
    assert_eq!(
        std::fs::read_to_string(b_dir.join("workspaces/dev.json")).unwrap(),
        ws_src
    );
    assert_eq!(
        cast_storage::Store::open(&b_dir.join("store.db"))
            .unwrap()
            .load_favorites()
            .unwrap(),
        keys
    );
    std::fs::write(
        b_dir.join("snippets.toml"),
        snip_src.replace("Hello!", "Different"),
    )
    .unwrap();
    assert!(
        sync_b
            .run("sync", &|| false)
            .unwrap_err()
            .contains("conflict in snippets")
    );
    std::fs::write(b_dir.join("snippets.toml"), snip_src).unwrap();
    std::fs::write(b_dir.join("workspaces/dev.json"), r#"{"apps":["other"]}"#).unwrap();
    assert!(
        sync_b
            .run("sync", &|| false)
            .unwrap_err()
            .contains("conflict in workspace")
    );
    std::fs::write(b_dir.join("workspaces/dev.json"), ws_src).unwrap();
    cast_storage::Store::open(&b_dir.join("store.db"))
        .unwrap()
        .save_favorites(&["builtin.apps:other".into()])
        .unwrap();
    assert!(
        sync_b
            .run("sync", &|| false)
            .unwrap_err()
            .contains("conflict in favorites")
    );
    assert!(matches!(
        sync_a.run("sync", &|| false),
        Ok(PluginActionOutcome::Done { .. })
    ));
    // Config was excluded from sync.include, so aerocast.toml was not created.
    assert!(!b_dir.join("aerocast.toml").exists());
}

#[test]
fn backup_keyword_validation_matches_snippets() {
    let one = "[[snippets]]\nid='a'\nname='A'\ntext='Hi'\nkeyword=';hi'\n";
    validate_git_snippets(one).unwrap();
    assert!(
        bundle::validate_snippets_toml(&format!(
            "{one}{}",
            one.replace("'a'", "'b'").replace(";hi", ";HI")
        ))
        .is_err()
    );
    assert!(bundle::validate_snippets_toml(&one.replace(";hi", ";")).is_err());
}

#[test]
fn backup_rolls_back_new_and_existing_files_on_database_failure() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("config");
    let new = dir.path().join("snippets");
    std::fs::write(&existing, "# keep").unwrap();
    let result = bundle::restore_files(
        vec![(existing.clone(), b"# new"), (new.clone(), b"snippets=[]")],
        &|| false,
        || {
            assert!(new.exists());
            assert_eq!(std::fs::read_to_string(&existing).unwrap(), "# new");
            Err("database failure".into())
        },
    );
    assert_eq!(result.unwrap_err(), "database failure");
    assert!(!new.exists());
    assert_eq!(std::fs::read_to_string(existing).unwrap(), "# keep");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn backup_validates_favorites_and_workspace_shapes() {
    assert!(bundle::validate_favorites(&["missing-command".into()]).is_err());
    assert!(bundle::validate_favorites(&["app:key".into(), "app:key".into()]).is_err());
    assert!(git_favorites(&["app:/home/private".into()]).is_err());
    for invalid in [
        r#"{"apps":true}"#,
        r#"{"urls":["file:///etc/hosts"]}"#,
        r#"{"desktop":{"x11":1},"windows":[{}]}"#,
        r#"{"unknown":[]}"#,
    ] {
        assert!(bundle::validate_workspace_json("work", invalid).is_err());
    }
    bundle::validate_workspace_json("work",r#"{"desktop":{"x11":1},"windows":[{"app":"Editor","id":2,"layout":{"rect":[0,0,800,600]}}]}"#).unwrap();
}

#[test]
fn bundle_form_returns_field_validation_errors_for_invalid_path_and_passphrase() {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(cast_platform::MockPlatformBackend::default());
    let sync = test_sync(
        None,
        backend,
        vec!["config".into()],
        Ok(settings("")),
        None,
        Some(bundle::BundlePaths {
            config_path: dir.path().join("aerocast.toml"),
            snippets_path: dir.path().join("snippets.toml"),
            workspaces_dir: dir.path().join("workspaces"),
            store_path: dir.path().join("store.db"),
        }),
    );

    let export_key = StableCommandKey::new(ID, "export-bundle");
    let import_key = StableCommandKey::new(ID, "import-bundle");

    // Export: empty path and short passphrase both fail with per-field errors.
    let bad_export = BTreeMap::from([
        ("path".into(), "   ".into()),
        ("passphrase".into(), "short".into()),
    ]);
    assert!(matches!(
        sync.submit_form(&export_key, &bad_export, &|| false),
        PluginActionOutcome::FormValidationErrors(ref errors)
            if errors.contains_key("path") && errors.contains_key("passphrase")
    ));

    // Export: relative path fails on "path" only when passphrase is >= 8 chars.
    let relative_export = BTreeMap::from([
        ("path".into(), "relative/backup.aerocast-backup".into()),
        ("passphrase".into(), "valid-passphrase-123".into()),
    ]);
    assert!(matches!(
        sync.submit_form(&export_key, &relative_export, &|| false),
        PluginActionOutcome::FormValidationErrors(ref errors)
            if errors.len() == 1 && errors.contains_key("path")
    ));

    // Export: control characters or oversized path fail on "path".
    for bad_path in [
        "/tmp/bad\nbackup".to_string(),
        format!("/{}", "a".repeat(4096)),
    ] {
        let vals = BTreeMap::from([
            ("path".into(), bad_path),
            ("passphrase".into(), "valid-passphrase-123".into()),
        ]);
        assert!(matches!(
            sync.submit_form(&export_key, &vals, &|| false),
            PluginActionOutcome::FormValidationErrors(ref errors)
                if errors.len() == 1 && errors.contains_key("path")
        ));
    }

    // Export: valid ~/ path with 7-char passphrase fails on "passphrase" only.
    let short_pass_export = BTreeMap::from([
        ("path".into(), "~/backup.aerocast-backup".into()),
        ("passphrase".into(), "1234567".into()),
    ]);
    assert!(matches!(
        sync.submit_form(&export_key, &short_pass_export, &|| false),
        PluginActionOutcome::FormValidationErrors(ref errors)
            if errors.len() == 1 && errors.contains_key("passphrase")
    ));

    // Import: relative path and empty passphrase return both field errors.
    let bad_import = BTreeMap::from([
        ("path".into(), "backup.aerocast-backup".into()),
        ("passphrase".into(), String::new()),
    ]);
    assert!(matches!(
        sync.submit_form(&import_key, &bad_import, &|| false),
        PluginActionOutcome::FormValidationErrors(ref errors)
            if errors.contains_key("path") && errors.contains_key("passphrase")
    ));

    // Import: non-empty short passphrase with valid missing absolute path reaches I/O and returns Error.
    let missing_import = BTreeMap::from([
        (
            "path".into(),
            dir.path()
                .join("does-not-exist.aerocast-backup")
                .display()
                .to_string(),
        ),
        ("passphrase".into(), "abc".into()),
    ]);
    assert!(matches!(
        sync.submit_form(&import_key, &missing_import, &|| false),
        PluginActionOutcome::Error(ref msg) if msg == "Backup file not found"
    ));
}
