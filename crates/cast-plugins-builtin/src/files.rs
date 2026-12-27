use super::*;
use cast_platform::{MAX_SEARCH_QUERY_BYTES, valid_file_search_path as valid};
use std::path::Path;

const ID: &str = "builtin.files";
const TITLE: &str = "Search Files";

pub(super) struct FilesPlugin(pub Arc<dyn PlatformBackend>);

fn action(id: &str, title: &str, shortcut: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: shortcut.map(str::to_owned),
        destructive: false,
        section: None,
    }
}

fn command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Find files by name or path".into()),
        keywords: vec!["find".into(), "path".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("folder".into()),
        actions: vec![action("search", TITLE, Some("Enter"))],
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for FilesPlugin {
    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.files:search" && action == "search")
            .then_some("Search files by name or path…")
    }

    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            TITLE,
            "Native file search",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: command().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![command()]
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter name or path without control characters".into());
        }
        let backend = self.0.file_search().ok_or("Native search unavailable")?;
        let paths = backend
            .search_files(query, limit, cancelled)
            .map_err(|e| e.to_string())?;
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|h| h.is_absolute() && h.parent().is_some());
        Ok(paths
            .into_iter()
            .filter(|p| valid(p))
            .take(limit)
            .map(|path| {
                let p = Path::new(&path);
                let is_dir = p.is_dir();
                let subtitle = home
                    .as_deref()
                    .and_then(|h| p.strip_prefix(h).ok())
                    .map(|rel| {
                        if rel.as_os_str().is_empty() {
                            "~".into()
                        } else {
                            format!("~/{}", rel.display())
                        }
                    })
                    .unwrap_or_else(|| path.clone());
                CatalogEntry {
                    title: p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&path)
                        .into(),
                    subtitle: Some(subtitle),
                    icon: IconSpec::FilePath {
                        path: path.clone(),
                        is_dir,
                    },
                    payload: BTreeMap::from([("path".into(), path)]),
                    actions: vec![
                        action("open", "Open", Some("Enter")),
                        action("copy_path", "Copy Path", Some("Mod+Enter")),
                        action("reveal", "Show in Finder / File Manager", None),
                        action("copy_name", "Copy Name", None),
                    ],
                    ..command()
                }
            })
            .collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if key.as_str() != "builtin.files:search" {
            return PluginActionOutcome::Error("Unknown command".into());
        }
        if payload.is_empty() && let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let Some(path) = payload.get("path").filter(|p| valid(p)) else {
            return PluginActionOutcome::Error("Invalid path".into());
        };
        match action {
            "open" => PluginActionOutcome::OpenTarget {
                target: path.clone(),
                hide_overlay: true,
            },
            "copy_path" => PluginActionOutcome::CopyToClipboard {
                text: path.clone(),
                concealed: false,
                hud: Some("Path copied".into()),
                hide_overlay: true,
            },
            "reveal" => {
                let parent = Path::new(path)
                    .parent()
                    .and_then(|p| p.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(path);
                PluginActionOutcome::OpenTarget {
                    target: parent.to_string(),
                    hide_overlay: true,
                }
            }
            "copy_name" => {
                let name = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(path);
                PluginActionOutcome::CopyToClipboard {
                    text: name.to_string(),
                    concealed: false,
                    hud: Some("Name copied".into()),
                    hide_overlay: true,
                }
            }
            _ => PluginActionOutcome::Error("Unknown file action".into()),
        }
    }
}
