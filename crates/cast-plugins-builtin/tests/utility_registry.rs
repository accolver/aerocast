use cast_config::AeroCastConfig;
use cast_core::LauncherState;
use cast_platform::{MockPlatformBackend, PlatformBackend};
use cast_plugin_api::PluginId;
use cast_plugins_builtin::default_builtin_plugins;
use std::sync::Arc;

#[test]
fn utility_providers_can_be_disabled_independently() {
    let backend = Arc::new(MockPlatformBackend::default());
    let utilities = [
        "clipboard",
        "emoji",
        "files",
        "scripts",
        "snippets",
        "system",
    ]
    .map(|name| PluginId::new(format!("builtin.{name}")));
    for disabled in &utilities {
        let mut config = AeroCastConfig::default_for_profile(backend.profile());
        config.scripts.directories.clear();
        config
            .plugin_overrides
            .entry(disabled.as_str().into())
            .or_default()
            .enabled = false;
        let mut state = LauncherState::new(config.clone(), backend.capabilities());
        let manifests: Vec<_> = default_builtin_plugins(backend.clone(), config)
            .into_iter()
            .map(|plugin| plugin.manifest())
            .collect();
        state
            .configure_plugins(manifests, &Default::default())
            .unwrap();
        for id in &utilities {
            assert!(state.plugins().get(id).is_some(), "missing {id:?}");
            assert_eq!(
                state.plugins().is_active(id),
                id != disabled,
                "{id:?} with {disabled:?} disabled"
            );
        }
    }
}
