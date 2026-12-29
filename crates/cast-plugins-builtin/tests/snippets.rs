use cast_config::AeroCastConfig;
use cast_platform::{MockPlatformBackend, OsProfile};
use cast_plugin_api::{BuiltinPlugin, PluginActionOutcome};
use cast_plugins_builtin::default_builtin_plugins;
use std::sync::Arc;

fn provider(file: &std::path::Path) -> Box<dyn BuiltinPlugin> {
    let cfg = AeroCastConfig::parse_for_profile(
        &format!("[snippets]\nfile='{}'", file.display()),
        OsProfile::LinuxX11,
    )
    .unwrap();
    default_builtin_plugins(Arc::new(MockPlatformBackend::default()), cfg)
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.snippets")
        .unwrap()
}

#[test]
fn snippets_catalog_indexes_only_names_and_reloads_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.toml");
    assert!(provider(&file).root_items().is_empty());
    std::fs::write(
        &file,
        "[[snippets]]\nid='hi'\nname='你好'\ntext='PRIVATE'\n",
    )
    .unwrap();
    let plugin = provider(&file);
    let rows = plugin.root_items();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.title, "你好");
    assert_eq!(row.stable_key.as_str(), "builtin.snippets:hi");
    assert!(row.payload.is_empty());
    assert!(!format!("{row:?}").contains("PRIVATE"));
    assert_eq!(row.actions[0].shortcut.as_deref(), Some("Enter"));
    assert!(matches!(
        plugin.execute(&row.stable_key, "forged", &row.payload, None),
        PluginActionOutcome::Error(_)
    ));
    std::fs::write(&file, "").unwrap();
    assert!(provider(&file).root_items().is_empty());
    assert_eq!(plugin.root_items().len(), 1);
}

#[test]
fn snippet_choices_use_only_validated_options_and_keep_body_private() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("choices.toml");
    let snippet = "[[snippets]]\nid='reply'\nname='Reply'\ntext='PRIVATE {choice} {cursor}'\n";
    std::fs::write(&file, format!("{snippet}choices=['Yes','No']")).unwrap();
    let plugin = provider(&file);
    let row = plugin.root_items().remove(0);
    assert!(!format!("{row:?}").contains("PRIVATE"));
    for (action, expected) in [("paste", "Yes"), ("choice:1", "No")] {
        assert!(matches!(
            plugin.execute(&row.stable_key, action, &row.payload, None),
            PluginActionOutcome::InsertTemplate { template } if template == format!("PRIVATE {expected} {{cursor}}")
        ));
    }
    assert!(matches!(
        plugin.execute(&row.stable_key, "choice:2", &row.payload, None),
        PluginActionOutcome::Error(_)
    ));
    std::fs::write(&file, format!("{snippet}choices=['Yes','{{clipboard}}']")).unwrap();
    assert!(provider(&file).root_items().is_empty());
}

#[test]
fn snippets_delete_preserves_unrelated_changes_and_refuses_stale_targets() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.toml");
    let first = "[[snippets]]\nid='reply'\nname='Reply'\ntext='private'\n";
    let second = "# keep\n[[snippets]]\nid='other'\nname='Other'\ntext='also private'\n";
    std::fs::write(&file, first).unwrap();
    let plugin = provider(&file);
    let row = plugin.root_items().remove(0);
    let delete = || plugin.execute(&row.stable_key, "delete-snippet", &row.payload, None);
    let changed = first.replace("private", "edited");
    std::fs::write(&file, &changed).unwrap();
    assert!(matches!(delete(), PluginActionOutcome::Error(_)));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), changed);
    std::fs::write(&file, format!("{first}{second}")).unwrap();
    assert!(matches!(delete(), PluginActionOutcome::ReloadConfig));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), second);
    let plugin = provider(&file);
    let row = plugin.root_items().remove(0);
    assert!(matches!(
        plugin.execute(&row.stable_key, "delete-snippet", &row.payload, None),
        PluginActionOutcome::ReloadConfig
    ));
    assert!(provider(&file).root_items().is_empty());
}

#[test]
fn snippets_reject_invalid_files_without_staging_partial_entries() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snippets.toml");
    let good = "[[snippets]]\nid='valid'\nname='One'\ntext='text'\n";
    for bad in [
        good,
        "[",
        "[[snippets]]\nid='a:b'\nname='Two'\ntext='x'",
        "[[snippets]]\nid='x'\nname='  '\ntext='x'",
        "[[snippets]]\nid='x'\nname='Two'\ntext='{cursor}{cursor}'",
        "[[snippets]]\nid='x'\nname='Two'\ntext='x'\nunknown=true",
    ] {
        std::fs::write(&file, format!("{good}{bad}")).unwrap();
        assert!(provider(&file).root_items().is_empty(), "{bad}");
    }
    for bytes in [vec![255], vec![b' '; 1_048_577]] {
        std::fs::write(&file, bytes).unwrap();
        assert!(provider(&file).root_items().is_empty());
    }
}

#[test]
fn snippets_config_layering_disable_and_bounds() {
    for bad in ["file=123", "file='  '", "file=[]"] {
        assert!(
            AeroCastConfig::parse_for_profile(&format!("[snippets]\n{bad}"), OsProfile::Macos)
                .is_err()
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x");
    std::fs::write(&file, "[[snippets]]\nid='a'\nname='Example'\ntext='ok'").unwrap();
    for enabled in [true, false] {
        let cfg = AeroCastConfig::parse_for_profile(
            &format!("[snippets]\nfile='absent'\n[os.linux.snippets]\nfile='{}'\n[plugins.\"builtin.snippets\"]\nenabled={enabled}",file.display()),
            OsProfile::LinuxX11,
        ).unwrap();
        let plugin = default_builtin_plugins(Arc::new(MockPlatformBackend::default()), cfg)
            .into_iter()
            .find(|p| p.manifest().id.as_str() == "builtin.snippets")
            .unwrap();
        assert_eq!(plugin.root_items().len(), usize::from(enabled));
        let caps = plugin.manifest().capabilities;
        assert!(caps.clipboard_read && caps.clipboard_write && caps.clipboard_paste);
    }
    let oversized: String = (0..1025)
        .map(|i| format!("[[snippets]]\nid='x{i}'\nname='Example{i}'\ntext='ok'\n"))
        .collect();
    std::fs::write(&file, oversized).unwrap();
    assert!(provider(&file).root_items().is_empty());
}

#[test]
fn snippets_never_trust_payload_or_foreign_stable_keys() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x");
    std::fs::write(
        &file,
        "[[snippets]]\nid='hi'\nname='Greeting'\ntext='private'",
    )
    .unwrap();
    let provider = provider(&file);
    let payload = std::collections::BTreeMap::from([("body".into(), "injected".into())]);
    for (plugin, id) in [("builtin.other", "hi"), ("builtin.snippets", "unknown")] {
        let key = cast_protocol::StableCommandKey::new(plugin, id);
        assert!(matches!(
            provider.execute(&key, "paste", &payload, None),
            PluginActionOutcome::Error(_)
        ));
    }
}
