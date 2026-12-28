//! The registry controls availability; core owns the cross-provider action panel.
use super::*;

pub(super) fn plugin(
    _config: &AeroCastConfig,
    _backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Favorites)
}

struct Favorites;

impl BuiltinPlugin for Favorites {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            "builtin.favorites",
            "Favorites",
            "Pin and reorder apps and commands in the launcher",
            Vec::new(),
        )
    }
}
