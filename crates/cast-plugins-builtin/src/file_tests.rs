use super::*;
use cast_platform::{MockPlatformBackend, OsProfile};

fn provider() -> Box<dyn BuiltinPlugin> {
    let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    default_builtin_plugins(Arc::new(MockPlatformBackend::default()), config)
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.files")
        .expect("files provider")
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
    let payload = BTreeMap::from([("path".into(), "/tmp/notes ' $".into())]);
    assert!(
        matches!(files.execute(&key, "copy_path", &payload, None), PluginActionOutcome::CopyToClipboard{text,..} if text=="/tmp/notes ' $")
    );
    assert!(matches!(
        files.execute(&key, "delete", &payload, None),
        PluginActionOutcome::Error(_)
    ));
}
