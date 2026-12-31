use super::*;
use cast_platform::OsProfile;
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

fn config(dir: &tempfile::TempDir) -> AeroCastConfig {
    let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
    cfg.scripts.directories = vec![dir.path().join("scripts").display().to_string()];
    cfg.extensions.directories = vec![dir.path().join("plugins").display().to_string()];
    cfg
}

fn provider(cfg: &AeroCastConfig) -> Box<dyn BuiltinPlugin> {
    let root = Path::new(&cfg.extensions.directories[0]).parent().unwrap();
    plugin_with_database(cfg, root.join("data/store.db"))
}

#[test]
fn audit_catalog_id_must_match_manifest() {
    let files = sample_extension_files("1.0.0", "Hi");
    let package = Package {
        id: "different".into(),
        version: 1,
        kind: PackageKind::Extension,
        source: String::new(),
        blake3: extension_digest(&files),
        files,
    };
    assert!(package.validate_extension().is_err());
}

#[test]
fn audit_stdio_and_review() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let catalog = dir.path().join("catalog.json");
    let files = BTreeMap::from([
        (
            "plugin.toml".into(),
            r#"id = "ext.demo"
name = "Demo"
version = "1.0.0"
runtime = "stdio"
entrypoint = "bin/run"
[[commands]]
id = "hello"
title = "Hello"
mode = "view"
"#
            .to_owned(),
        ),
        ("bin/run".into(), "#!/bin/sh\necho hi\n".into()),
        ("notes.txt".into(), "```\n## fake".into()),
    ]);
    fs::write(
        &catalog,
        serde_json::json!([{"id":"demo","version":1,"kind":"extension",
        "blake3":extension_digest(&files),"files":files}])
        .to_string(),
    )
    .unwrap();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), catalog.display().to_string());
    let store = provider(&cfg);
    let item = store.search("demo", 1, &|| false).unwrap().remove(0);
    assert!(matches!(
        store.execute(&item.stable_key, "package-info", &item.payload, None),
        PluginActionOutcome::PushDetailWithActions { actions, .. } if actions[0].id.0 == "review"
    ));
    assert!(store.search("install demo", 1, &|| false).is_err());
    let PluginActionOutcome::PushDetail { markdown, .. } = activate(&*store, "demo") else {
        panic!()
    };
    assert!(matches!(
        activate(&*store, "install demo"),
        PluginActionOutcome::ReloadConfig
    ));
    let mode = |p: &str| {
        fs::metadata(dir.path().join("plugins/demo").join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert!(markdown.contains("````\n```\n## fake\n````"));
    assert_eq!(mode("bin/run"), 0o700);
    assert_eq!(mode("notes.txt"), 0o600);
}

fn activate(store: &dyn BuiltinPlugin, query: &str) -> PluginActionOutcome {
    let row = store.search(query, 1, &|| false).unwrap().remove(0);
    store.execute(&row.stable_key, &row.actions[0].id.0, &row.payload, None)
}

fn sample_extension_files(version: &str, greeting: &str) -> BTreeMap<String, String> {
    let pkg_json = format!(
        r#"{{
  "name": "hello-ext",
  "title": "Hello Extension",
  "description": "Sample Raycast-compatible extension",
  "version": "{version}",
  "commands": [
    {{ "name": "greet", "title": "Greet", "mode": "view" }}
  ]
}}"#
    );
    let src_tsx = format!(
        "import {{ Detail }} from '@raycast/api';\nexport default function Command() {{ return <Detail markdown=\"{greeting}\" />; }}\n"
    );
    BTreeMap::from([
        ("package.json".into(), pkg_json),
        ("src/greet.tsx".into(), src_tsx),
    ])
}

#[test]
fn lifecycle_requires_review_and_indexes_only_as_a_confirmed_script() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let store = provider(&cfg);
    let scripts = ScriptsPlugin {
        config: cfg.clone(),
    };
    assert!(store.search_on_empty());
    assert_eq!(store.search("", 50, &|| false).unwrap().len(), 2);
    assert!(store.search("install utc", 1, &|| false).is_err());
    let row = store.search("utc", 1, &|| false).unwrap().remove(0);
    assert!(
        matches!(activate(&*store,"utc"),PluginActionOutcome::PushDetail{markdown,..} if markdown.contains("date -u"))
    );
    assert!(matches!(
        store.execute(&row.stable_key, "install", &row.payload, None),
        PluginActionOutcome::Error(_)
    ));
    assert!(scripts.root_items().is_empty());
    activate(&*store, "utc");
    assert!(matches!(
        activate(&*store, "install utc"),
        PluginActionOutcome::ReloadConfig
    ));
    let installed = scripts.root_items().remove(0);
    assert!(installed.actions[0].destructive);
    assert_eq!(installed.plugin_id.as_str(), "builtin.scripts");
    assert!(store.search("install utc", 1, &|| false).is_err());

    let catalog = dir.path().join("catalog.json");
    let mut entries: serde_json::Value = serde_json::from_slice(EXAMPLES).unwrap();
    entries[0]["version"] = 2.into();
    let source = entries[0]["source"]
        .as_str()
        .unwrap()
        .replace("Show UTC", "Current UTC");
    entries[0]["blake3"] = digest(source.as_bytes()).into();
    entries[0]["source"] = source.into();
    fs::write(&catalog, entries.to_string()).unwrap();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), catalog.display().to_string());
    let store = provider(&cfg);
    activate(&*store, "utc");
    entries[0]["version"] = 3.into();
    fs::write(&catalog, entries.to_string()).unwrap();
    assert!(matches!(
        activate(&*store, "update utc"),
        PluginActionOutcome::Error(_)
    ));
    assert_eq!(scripts.root_items()[0].title, installed.title);
    activate(&*store, "utc");
    assert!(matches!(
        activate(&*store, "update utc"),
        PluginActionOutcome::ReloadConfig
    ));
    assert_eq!(scripts.root_items()[0].title, "Current UTC Timestamp");
    fs::remove_file(catalog).unwrap();
    activate(&*store, "installed");
    assert!(matches!(
        activate(&*store, "remove utc"),
        PluginActionOutcome::ReloadConfig
    ));
    assert!(scripts.root_items().is_empty());
}

#[test]
fn extension_package_review_install_update_and_remove_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let db = cast_storage::Store::open(&dir.path().join("data/store.db")).unwrap();
    let id = "ext.hello-ext";
    let grant = || {
        db.upsert_ext_grant(id, &[1; 32], 1).unwrap();
        db.ext_storage_set(id, "theme", "dark", false, 1).unwrap();
    };
    let assert_state = |exists: bool| {
        assert_eq!(db.load_ext_grants().unwrap().contains_key(id), exists);
        assert_eq!(db.ext_storage_get(id, "theme").unwrap().is_some(), exists);
    };
    grant();
    let mut cfg = config(&dir);
    let catalog_path = dir.path().join("ext-catalog.json");

    let files_v1 = sample_extension_files("1.0.0", "Hello v1");
    let hash_v1 = extension_digest(&files_v1);
    let catalog_v1 = serde_json::json!([
        {
            "id": "hello-ext",
            "version": 1,
            "kind": "extension",
            "blake3": hash_v1,
            "files": files_v1
        }
    ]);
    fs::write(&catalog_path, catalog_v1.to_string()).unwrap();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), catalog_path.display().to_string());

    let store = provider(&cfg);
    let rows = store.search("hello", 10, &|| false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Hello Extension");
    assert!(rows[0].subtitle.as_ref().unwrap().contains("Extension"));

    // Cannot install before review.
    assert!(store.search("install hello-ext", 1, &|| false).is_err());

    // Review screen displays manifest summary, capabilities, and file listing/source.
    let review = activate(&*store, "hello");
    let PluginActionOutcome::PushDetail {
        title,
        markdown,
        metadata,
    } = review
    else {
        panic!("expected PushDetail review screen");
    };
    assert!(title.contains("hello-ext"));
    assert!(markdown.contains("ext.hello-ext"));
    assert!(markdown.contains("Requested Capabilities"));
    assert!(markdown.contains("None (default-deny)"));
    assert!(markdown.contains("package.json"));
    assert!(markdown.contains("src/greet.tsx"));
    assert!(markdown.contains("Hello v1"));
    assert!(markdown.contains("\n\n### package.json\n"));
    assert!(
        metadata
            .iter()
            .any(|(k, v)| k == "Kind" && v == "Extension")
    );

    // Confirmed install writes atomically into plugins/<id> with 0o700 dir and 0o600 files.
    assert_state(true);
    assert!(matches!(
        activate(&*store, "install hello-ext"),
        PluginActionOutcome::ReloadConfig
    ));
    let installed_dir = dir.path().join("plugins/hello-ext");
    assert_state(false);
    grant();
    assert!(installed_dir.is_dir());
    assert_eq!(
        fs::metadata(&installed_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let installed_tsx = installed_dir.join("src/greet.tsx");
    assert_eq!(
        fs::metadata(&installed_tsx).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        fs::read_to_string(&installed_tsx)
            .unwrap()
            .contains("Hello v1")
    );

    // Update to v2 atomically replaces files.
    let files_v2 = sample_extension_files("2.0.0", "Hello v2");
    let hash_v2 = extension_digest(&files_v2);
    let catalog_v2 = serde_json::json!([
        {
            "id": "hello-ext",
            "version": 2,
            "kind": "extension",
            "blake3": hash_v2,
            "files": files_v2
        }
    ]);
    fs::write(&catalog_path, catalog_v2.to_string()).unwrap();
    let store_v2 = provider(&cfg);
    assert!(matches!(
        activate(&*store_v2, "hello"),
        PluginActionOutcome::PushDetail { .. }
    ));
    assert!(matches!(
        activate(&*store_v2, "update hello-ext"),
        PluginActionOutcome::ReloadConfig
    ));
    assert!(
        fs::read_to_string(&installed_tsx)
            .unwrap()
            .contains("Hello v2")
    );

    // Remove works offline via `installed` and returns ReloadConfig.
    assert_state(true);
    fs::remove_file(&catalog_path).unwrap();
    assert!(matches!(
        activate(&*store_v2, "installed"),
        PluginActionOutcome::PushDetail { .. }
    ));
    assert!(matches!(
        activate(&*store_v2, "remove hello-ext"),
        PluginActionOutcome::ReloadConfig
    ));
    assert!(!installed_dir.exists());
    assert_state(false);
}

#[test]
fn extension_database_error_blocks_install_and_removal() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let catalog = dir.path().join("catalog.json");
    let files = sample_extension_files("1.0.0", "Hello");
    fs::write(
        &catalog,
        serde_json::json!([{
            "id":"hello-ext", "version":1, "kind":"extension",
            "blake3":extension_digest(&files), "files":files
        }])
        .to_string(),
    )
    .unwrap();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), catalog.display().to_string());
    let store = provider(&cfg);
    let db = dir.path().join("data/store.db");
    let installed = dir.path().join("plugins/hello-ext");
    fs::create_dir_all(&db).unwrap();
    activate(&*store, "hello");
    assert!(matches!(
        activate(&*store, "install hello-ext"),
        PluginActionOutcome::Error(_)
    ));
    assert!(!installed.exists());
    fs::remove_dir(&db).unwrap();
    activate(&*store, "hello");
    assert!(matches!(
        activate(&*store, "install hello-ext"),
        PluginActionOutcome::ReloadConfig
    ));
    assert!(!db.exists());
    fs::create_dir(&db).unwrap();
    activate(&*store, "installed");
    assert!(matches!(
        activate(&*store, "remove hello-ext"),
        PluginActionOutcome::Error(_)
    ));
    assert!(installed.join("package.json").is_file());
}

#[test]
fn extension_rejects_bad_blake3_path_traversal_and_spoofed_manifests() {
    // Path traversal, absolute paths, leading dash, dotfiles, backslashes.
    for bad_path in [
        "../escape.ts",
        "src/../../escape.ts",
        "/etc/passwd",
        "-rf.ts",
        "src/-bad.ts",
        ".aerocast-store.json",
        "src/.hidden.ts",
        "src\\windows.ts",
        "src/bad\u{202e}.ts",
    ] {
        let mut files = sample_extension_files("1.0.0", "Hi");
        files.insert(bad_path.into(), "export {};\n".into());
        let p = Package {
            id: "hello-ext".into(),
            version: 1,
            blake3: extension_digest(&files),
            kind: PackageKind::Extension,
            source: String::new(),
            files,
        };
        assert!(
            p.title().is_err(),
            "expected unsafe path '{bad_path}' to be rejected"
        );
    }

    // Wrong BLAKE3 digest rejected.
    let files = sample_extension_files("1.0.0", "Hi");
    let bad_hash = Package {
        id: "hello-ext".into(),
        version: 1,
        blake3: "0".repeat(64),
        kind: PackageKind::Extension,
        source: String::new(),
        files,
    };
    assert!(bad_hash.title().is_err());

    // Spoofed `builtin.*` plugin.toml rejected by validate_external().
    let spoof_files = BTreeMap::from([(
        "plugin.toml".into(),
        "id = \"builtin.spoof\"\nname = \"Spoof\"\nversion = \"1.0.0\"\nruntime = \"stdio\"\n"
            .into(),
    )]);
    let spoof_pkg = Package {
        id: "spoof-ext".into(),
        version: 1,
        blake3: extension_digest(&spoof_files),
        kind: PackageKind::Extension,
        source: String::new(),
        files: spoof_files,
    };
    assert!(spoof_pkg.title().is_err());

    // Missing manifest rejected.
    let no_manifest_files = BTreeMap::from([("src/index.ts".into(), "export {};\n".into())]);
    let no_manifest = Package {
        id: "no-manifest".into(),
        version: 1,
        blake3: extension_digest(&no_manifest_files),
        kind: PackageKind::Extension,
        source: String::new(),
        files: no_manifest_files,
    };
    assert!(no_manifest.title().is_err());

    // Tampered installed extension refuses removal.
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let catalog_path = dir.path().join("ext-catalog.json");
    let files = sample_extension_files("1.0.0", "Hello");
    let catalog = serde_json::json!([
        {
            "id": "hello-ext",
            "version": 1,
            "kind": "extension",
            "blake3": extension_digest(&files),
            "files": files
        }
    ]);
    fs::write(&catalog_path, catalog.to_string()).unwrap();
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), catalog_path.display().to_string());
    let store = provider(&cfg);
    activate(&*store, "hello-ext");
    assert!(matches!(
        activate(&*store, "install hello-ext"),
        PluginActionOutcome::ReloadConfig
    ));
    activate(&*store, "installed");
    // Modify file after review; removal must fail closed.
    let installed_tsx = dir.path().join("plugins/hello-ext/src/greet.tsx");
    fs::write(&installed_tsx, "tampered").unwrap();
    assert!(matches!(
        activate(&*store, "remove hello-ext"),
        PluginActionOutcome::Error(_)
    ));
    assert_eq!(fs::read_to_string(&installed_tsx).unwrap(), "tampered");
}

#[test]
fn digest_cannot_authorize_unconfirmed_or_inline_scripts() {
    let examples: Vec<Package> = serde_json::from_slice(EXAMPLES).unwrap();
    let mut p = examples.into_iter().next().unwrap();
    p.source = p
        .source
        .replace("needsConfirmation true", "needsConfirmation false");
    p.blake3 = digest(p.source.as_bytes());
    assert!(p.title().is_err());
    p.source = p.source.replace("mode compact", "mode inline");
    p.blake3 = digest(p.source.as_bytes());
    assert!(p.title().is_err());
}

#[test]
fn malformed_unverified_and_oversized_catalogs_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let path = dir.path().join("catalog.json");
    cfg.plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences
        .insert("catalog".into(), path.display().to_string());
    let store = provider(&cfg);
    for (key, value) in [
        ("id", "../utc"),
        ("blake3", "bad"),
        ("source", "#!/bin/sh\nexit 0\n"),
    ] {
        let mut entries: serde_json::Value = serde_json::from_slice(EXAMPLES).unwrap();
        entries[0][key] = value.into();
        fs::write(&path, entries.to_string()).unwrap();
        assert!(store.search("", 50, &|| false).is_err());
    }
    fs::write(&path, vec![b' '; 512 * 1024 + 1]).unwrap();
    assert!(store.search("", 50, &|| false).is_err());
    cfg.plugin_overrides
        .get_mut(ID)
        .unwrap()
        .preferences
        .insert(
            "catalog".into(),
            "https://example.invalid/catalog.json".into(),
        );
    assert!(
        provider(&cfg)
            .search("", 50, &|| false)
            .unwrap_err()
            .contains("blake3")
    );
}

#[test]
fn refuses_symlink_collisions_and_changed_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(&dir);
    let store = provider(&cfg);
    let path = dir.path().join("scripts/aerocast-store-utc");
    let other = dir.path().join("user-file");
    fs::write(&other, "mine").unwrap();
    activate(&*store, "utc");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path.parent().unwrap())
        .unwrap();
    symlink(&other, &path).unwrap();
    assert!(matches!(
        activate(&*store, "install utc"),
        PluginActionOutcome::Error(_)
    ));
    assert_eq!(fs::read_to_string(other).unwrap(), "mine");
    fs::remove_file(&path).unwrap();
    activate(&*store, "utc");
    assert!(matches!(
        activate(&*store, "install utc"),
        PluginActionOutcome::ReloadConfig
    ));
    activate(&*store, "installed");
    fs::write(&path, "edited").unwrap();
    assert!(matches!(
        activate(&*store, "remove utc"),
        PluginActionOutcome::Error(_)
    ));
    assert_eq!(fs::read_to_string(path).unwrap(), "edited");
}

#[test]
fn uppercase_blake3_pin_matches_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir);
    let path = dir.path().join("catalog.json");
    fs::write(&path, EXAMPLES).unwrap();
    let prefs = &mut cfg
        .plugin_overrides
        .entry(ID.into())
        .or_default()
        .preferences;
    prefs.insert("catalog".into(), path.display().to_string());
    prefs.insert("blake3".into(), digest(EXAMPLES).to_uppercase());
    let store = provider(&cfg);
    assert_eq!(store.search("", 50, &|| false).unwrap().len(), 2);

    let mut wrong = digest(EXAMPLES).to_uppercase();
    let replacement = if wrong.starts_with('A') { 'B' } else { 'A' };
    wrong.replace_range(..1, &replacement.to_string());
    cfg.plugin_overrides
        .get_mut(ID)
        .unwrap()
        .preferences
        .insert("blake3".into(), wrong);
    assert!(provider(&cfg).search("", 50, &|| false).is_err());
}

#[test]
fn rejects_bidi_and_invisible_characters_in_script_source() {
    let examples: Vec<Package> = serde_json::from_slice(EXAMPLES).unwrap();
    let base = examples.into_iter().next().unwrap();
    for ch in ['\u{200f}', '\u{061c}', '\u{200b}', '\u{2028}', '\u{feff}'] {
        let mut p = Package {
            id: base.id.clone(),
            version: base.version,
            blake3: String::new(),
            kind: PackageKind::Script,
            source: base.source.replace("date -u", &format!("date {ch}-u")),
            files: BTreeMap::new(),
        };
        p.blake3 = digest(p.source.as_bytes());
        assert!(
            p.title().is_err(),
            "expected U+{:04X} to be rejected",
            ch as u32
        );
    }
}

#[test]
fn clear_session_is_non_blocking_and_invalidates_inflight_review() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(&dir);
    let store = provider(&cfg);
    let row = store.search("utc", 1, &|| false).unwrap().remove(0);

    // Calling clear_session() from inside the cancelled callback during act("review")
    // (after execute_cancellable's initial pre-check) proves self.review is not held
    // across I/O and that session_gen invalidates the in-flight review.
    let calls = std::cell::Cell::new(0u32);
    let cleared = std::cell::Cell::new(false);
    let outcome = store.execute_cancellable(&row.stable_key, "review", &row.payload, None, &|| {
        let n = calls.get() + 1;
        calls.set(n);
        if n == 2 && !cleared.replace(true) {
            store.clear_session();
        }
        false
    });
    assert!(cleared.get());
    assert!(matches!(outcome, PluginActionOutcome::Error(_)));
    assert!(store.search("install utc", 1, &|| false).is_err());
}
