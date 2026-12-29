use cast_config::AeroCastConfig;
use cast_platform::{MockPlatformBackend, OsProfile};
use cast_plugins_builtin::default_builtin_plugins;

#[test]
fn clipboard_is_a_real_searchable_command_without_preview_payloads() {
    let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
    cfg.clipboard.enabled = true;
    let plugins = default_builtin_plugins(std::sync::Arc::new(MockPlatformBackend::default()), cfg);
    let plugin = plugins
        .iter()
        .find(|p| p.manifest().id.as_str() == "builtin.clipboard")
        .expect("missing clipboard provider");
    let rows = plugin.root_items();
    assert_eq!(rows.len(), 3);
    for row in &rows[1..] {
        assert_eq!(
            row.stable_key.command_id(),
            Some(row.actions[0].id.0.as_str())
        );
        assert!(row.payload.is_empty());
    }
    assert_eq!(rows[0].stable_key.as_str(), "builtin.clipboard:history");
    assert!(rows[0].payload.is_empty());
    assert!(!rows[0].actions.is_empty());
}
