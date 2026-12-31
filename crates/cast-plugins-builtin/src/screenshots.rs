//! Explicit, worker-only captures. The daemon dismisses the launcher before dispatch.
use super::*;
use cast_platform::OsProfile;

mod gallery;
#[cfg(unix)]
mod native;
#[cfg(any(windows, test))]
mod windows;
#[cfg(windows)]
use windows as native;

const ID: &str = "builtin.screenshots";
const MAX_PNG: usize = 64 * 1024 * 1024;
const MAX_TEXT: usize = 256 * 1024;
type Capture = (&'static str, &'static str, &'static str);
const COMMANDS: &[Capture] = &[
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

fn capture_actions(commands: &[Capture], primary: &str) -> Vec<ActionNode> {
    commands
        .iter()
        .filter(|cmd| cmd.0 != primary)
        .map(|&(id, title, _)| ActionNode {
            id: ActionId(id.into()),
            title: title.into(),
            shortcut: None,
            destructive: false,
            section: Some("Capture".into()),
        })
        .collect()
}

fn capture_id<'a>(
    commands: &[Capture],
    key: &'a StableCommandKey,
    action: &'a str,
) -> Option<&'a str> {
    let id = key.command_id()?;
    let known = |id: &str| commands.iter().any(|cmd| cmd.0 == id);
    if key.plugin_id() != Some(ID) || !(known(id) || id == "gallery") {
        return None;
    }
    match action {
        "run" if known(id) => Some(id),
        other if other != id && known(other) => Some(other),
        _ => None,
    }
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let commands = if backend.profile() == OsProfile::Windows {
        #[cfg(windows)]
        {
            windows::commands(|path| std::path::Path::new(path).is_file())
        }
        #[cfg(not(windows))]
        {
            Vec::new()
        }
    } else {
        COMMANDS.to_vec()
    };
    Box::new(Screenshots {
        backend,
        gallery: gallery::Gallery::new(config),
        commands,
    })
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
    #[cfg(any(unix, windows))]
    {
        native::ocr_png_bytes(backend, png_bytes, cancelled)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = png_bytes;
        Err("Local OCR unavailable")
    }
}

struct Screenshots {
    backend: Arc<dyn PlatformBackend>,
    gallery: gallery::Gallery,
    commands: Vec<Capture>,
}

impl BuiltinPlugin for Screenshots {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Screenshots",
            "Browse screenshots and use available local capture tools",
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
        manifest.preferences = settings::media::specs(ID);
        manifest.commands.push(gallery::command());
        manifest.capabilities.filesystem_read = self
            .gallery
            .scopes
            .iter()
            .flatten()
            .map(|p| p.display().to_string())
            .collect();
        if !self.commands.is_empty() {
            manifest.capabilities.filesystem_write = vec!["Pictures/AeroCast".into()];
        }
        let tools: &[&str] = match self.backend.profile() {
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
            OsProfile::Windows => {
                for &(id, _, _) in &self.commands {
                    let binary = match id {
                        "screen" => "powershell.exe",
                        "annotate" => "mspaint.exe",
                        "ocr" => "tesseract.exe",
                        _ => continue,
                    };
                    manifest.capabilities.exec_binaries.push(binary.into());
                }
                return manifest;
            }
        };
        manifest.capabilities.exec_binaries = tools.iter().map(|s| (*s).into()).collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut gallery = gallery::root();
        gallery
            .actions
            .extend(capture_actions(&self.commands, "gallery"));
        self.commands
            .iter()
            .map(|&(id, title, subtitle)| CatalogEntry {
                stable_key: StableCommandKey::new(ID, id),
                plugin_id: PluginId::new(ID),
                title: title.into(),
                subtitle: Some(subtitle.into()),
                keywords: vec!["screenshot".into(), "capture".into(), id.into()],
                icon: IconSpec::Symbol("scan".into()),
                category: "Screenshots".into(),
                priority: 8,
                actions: std::iter::once(ActionNode {
                    id: ActionId("run".into()),
                    title: title.into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                })
                .chain(capture_actions(&self.commands, id))
                .chain([ActionNode {
                    id: ActionId("gallery".into()),
                    title: "Browse Screenshots".into(),
                    shortcut: None,
                    destructive: false,
                    section: None,
                }])
                .collect(),
                payload: BTreeMap::new(),
            })
            .chain([gallery])
            .collect()
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_filter(&self) -> Option<cast_protocol::ListFilter> {
        Some(self.gallery.filter())
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.search_with_filter(query, None, limit, cancelled)
    }

    fn search_with_filter(
        &self,
        query: &str,
        filter: Option<&str>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.gallery.search(query, filter, limit, &|| {
            cancelled() || self.backend.is_session_locked()
        })
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
    ) -> bool {
        payload.is_empty() && capture_id(&self.commands, key, action).is_some()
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
        if cancelled() || self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Screenshot cancelled".into());
        }
        if action == "gallery"
            && payload.is_empty()
            && capture_id(&self.commands, key, "run").is_some()
        {
            return self.gallery.execute(action, payload);
        }
        let capture = capture_id(&self.commands, key, action);
        if key == &StableCommandKey::new(ID, "gallery") && capture.is_none() {
            let outcome = self.gallery.execute(action, payload);
            if cancelled() || self.backend.is_session_locked() {
                return PluginActionOutcome::Error("Screenshot cancelled".into());
            }
            return outcome;
        }
        let Some(id) = capture else {
            return PluginActionOutcome::Error("Unknown screenshot command".into());
        };
        if !payload.is_empty() {
            return PluginActionOutcome::Error("Screenshot cancelled".into());
        }
        #[cfg(any(unix, windows))]
        {
            native::execute(self.backend.as_ref(), id, cancelled)
                .unwrap_or_else(|message| PluginActionOutcome::Error(message.into()))
        }
        #[cfg(not(any(unix, windows)))]
        PluginActionOutcome::Error(format!("Screenshot {id} unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn rejects_untrusted_or_stale_capture_requests() {
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        });
        let plugin = plugin(
            &AeroCastConfig::default_for_profile(OsProfile::Macos),
            backend.clone(),
        );
        let key = StableCommandKey::new(ID, "screen");
        let empty = BTreeMap::new();
        let forged = BTreeMap::from([("path".into(), "/tmp/injected".into())]);
        assert!(plugin.dismiss_before_execute(&key, "annotate", &empty));
        assert!(!plugin.dismiss_before_execute(&key, "gallery", &empty));
        assert!(matches!(
            plugin.execute(&key, "gallery", &empty, None),
            PluginActionOutcome::PushGrid { .. }
        ));
        assert_eq!(
            capture_id(COMMANDS, &StableCommandKey::new(ID, "gallery"), "ocr"),
            Some("ocr")
        );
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
