//! Explicit, worker-only captures. The daemon dismisses the launcher before dispatch.
use super::*;
use cast_platform::OsProfile;

#[cfg(unix)]
mod native;

const ID: &str = "builtin.screenshots";
const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "region",
        "Capture Screenshot of Region",
        "Select an area to save in Pictures/AeroCast",
    ),
    (
        "screen",
        "Capture Screen",
        "Save a full screenshot in Pictures/AeroCast",
    ),
    (
        "annotate",
        "Annotate Screenshot",
        "Save a region in Pictures/AeroCast and open the editor",
    ),
    (
        "ocr",
        "Copy Text from Screen (OCR)",
        "Select a region to copy recognized text to the system clipboard",
    ),
];

pub(super) fn plugin(
    _config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Screenshots(backend))
}

/// Run local OCR directly on raw PNG image bytes (used by Clipboard History image OCR).
pub fn ocr_png_bytes(
    backend: &dyn PlatformBackend,
    png_bytes: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<String, &'static str> {
    if cancelled() || backend.is_session_locked() {
        return Err("OCR cancelled");
    }
    #[cfg(unix)]
    {
        native::ocr_png_bytes(backend, png_bytes, cancelled)
    }
    #[cfg(not(unix))]
    {
        let _ = png_bytes;
        Err("Local OCR requires macOS or Linux with tesseract")
    }
}

struct Screenshots(Arc<dyn PlatformBackend>);

impl BuiltinPlugin for Screenshots {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Screenshots",
            "Capture, annotate and recognize on-screen text locally",
            vec![CommandContribution {
                id: "commands".into(),
                title: "Screenshots".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["screenshot".into(), "ocr".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        );
        manifest.capabilities.clipboard_write = true;
        manifest.capabilities.filesystem_write = vec!["Pictures/AeroCast".into()];
        let tools: &[&str] = match self.0.profile() {
            OsProfile::Macos => &["screencapture", "open", "osascript"],
            OsProfile::LinuxX11 => &["maim", "gnome-screenshot", "ksnip", "tesseract"],
            OsProfile::LinuxWaylandGnome | OsProfile::LinuxWaylandLayerShell => &[
                "grim",
                "slurp",
                "gnome-screenshot",
                "swappy",
                "ksnip",
                "tesseract",
            ],
            OsProfile::Windows => &[],
        };
        manifest.capabilities.exec_binaries = tools.iter().map(|s| (*s).into()).collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if self.0.profile() == OsProfile::Windows {
            return Vec::new();
        }
        COMMANDS
            .iter()
            .map(|&(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new(ID, id),
                plugin_id: PluginId::new(ID),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec!["screenshot".into(), "capture".into(), id.into()],
                icon: IconSpec::Badge {
                    text: "SC".into(),
                    accent: "#0D9488".into(),
                },
                category: "Screenshots".into(),
                priority: 8,
                actions: vec![ActionNode {
                    id: ActionId("run".into()),
                    title: title.into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect()
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
    ) -> bool {
        key.plugin_id() == Some(ID) && action == "run"
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _text: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let Some(id) = key
            .command_id()
            .filter(|&id| key.plugin_id() == Some(ID) && COMMANDS.iter().any(|cmd| cmd.0 == id))
        else {
            return PluginActionOutcome::Error("Unknown screenshot command".into());
        };
        if action != "run" || !payload.is_empty() || cancelled() || self.0.is_session_locked() {
            return PluginActionOutcome::Error("Screenshot cancelled".into());
        }
        #[cfg(unix)]
        {
            native::execute(self.0.as_ref(), id, cancelled)
                .unwrap_or_else(|message| PluginActionOutcome::Error(message.into()))
        }
        #[cfg(not(unix))]
        PluginActionOutcome::Error(format!("Screenshot {id} unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn rejects_untrusted_or_stale_capture_requests() {
        let backend = Arc::new(MockPlatformBackend::default());
        let plugin = Screenshots(backend.clone());
        let key = StableCommandKey::new(ID, "screen");
        let empty = BTreeMap::new();
        let forged = BTreeMap::from([("path".into(), "/tmp/injected".into())]);
        for outcome in [
            plugin.execute(
                &StableCommandKey::new("other", "screen"),
                "run",
                &empty,
                None,
            ),
            plugin.execute(&key, "open", &empty, None),
            plugin.execute(&key, "run", &forged, None),
            plugin.execute_cancellable(&key, "run", &empty, None, &|| true),
        ] {
            assert!(matches!(outcome, PluginActionOutcome::Error(_)));
        }
        *backend.locked.lock().unwrap() = true;
        assert!(matches!(
            plugin.execute(&key, "run", &empty, None),
            PluginActionOutcome::Error(_)
        ));
    }
}
