//! Search and invoke menu bar items from the currently frontmost application.
use super::*;
use cast_platform::{AppMenuItem, MAX_SEARCH_QUERY_BYTES};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ID: &str = "builtin.menu-items";
const TITLE: &str = "Search Menu Items";
const PLACEHOLDER: &str = "Search active app menu items…";
const CACHE_TTL: Duration = Duration::from_millis(1500);
const MAX_PATH_SEGMENTS: usize = 32;
const MAX_SEGMENT_BYTES: usize = 512;

pub(super) fn plugin(
    _config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(MenuItemsPlugin {
        backend,
        cache: Mutex::new(None),
    })
}

struct MenuItemsPlugin {
    backend: Arc<dyn PlatformBackend>,
    cache: Mutex<Option<(Instant, Vec<AppMenuItem>)>>,
}

impl MenuItemsPlugin {
    fn invalidate(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            *guard = None;
        }
    }
}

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
        subtitle: Some("Search and trigger menu bar items in the active app".into()),
        keywords: vec![
            "menu".into(),
            "navigation".into(),
            "menubar".into(),
            "app".into(),
        ],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("menu".into()),
        actions: vec![action("search", TITLE, Some("Enter"))],
        payload: BTreeMap::new(),
    }
}

fn valid_menu_path(path: &[String]) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_SEGMENTS
        && path.iter().all(|seg| {
            !seg.trim().is_empty()
                && seg.len() <= MAX_SEGMENT_BYTES
                && !seg.chars().any(char::is_control)
        })
}

fn filter_items(items: &[AppMenuItem], query: &str, limit: usize) -> Vec<CatalogEntry> {
    let needle = query.trim().to_lowercase();
    items
        .iter()
        .filter(|item| item.enabled && valid_menu_path(&item.path) && !item.title.trim().is_empty())
        .filter_map(|item| {
            if !needle.is_empty() {
                let title_lower = item.title.to_lowercase();
                let joined_lower = item.path.join(" > ").to_lowercase();
                if !title_lower.contains(&needle) && !joined_lower.contains(&needle) {
                    return None;
                }
            }
            let path_json = serde_json::to_string(&item.path).ok()?;
            let shortcut = item
                .shortcut
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_default();
            let mut actions = vec![
                action("invoke", &format!("Choose {}", item.title), Some("Enter")),
                action("copy-path", "Copy Menu Path", Some("Mod+C")),
                action("copy-title", "Copy Menu Item Name", None),
            ];
            let mut payload = BTreeMap::from([("path_json".into(), path_json)]);
            if !shortcut.is_empty() {
                actions.push(action("copy-shortcut", "Copy Keyboard Shortcut", None));
                payload.insert("shortcut".into(), shortcut.into());
            }
            Some(CatalogEntry {
                title: item.title.clone(),
                subtitle: Some(item.path.join(" › ")),
                category: shortcut.into(),
                actions,
                payload,
                ..command()
            })
        })
        .take(limit)
        .collect()
}

impl BuiltinPlugin for MenuItemsPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Menu Bar Items",
            "Search and invoke menu bar items of the frontmost application",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: Some("Search active app menu items".into()),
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

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.invalidate();
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.menu-items:search" && action == "search").then_some(PLACEHOLDER)
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _payload: &BTreeMap<String, String>,
    ) -> bool {
        key.plugin_id() == Some(ID) && action == "invoke"
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter menu query without control characters".into());
        }
        if query.trim().is_empty() {
            self.invalidate();
        } else if let Ok(guard) = self.cache.lock()
            && let Some((at, items)) = guard.as_ref()
            && at.elapsed() < CACHE_TTL
        {
            return Ok(filter_items(items, query, limit));
        }

        let items = self.backend.app_menu_items().map_err(|e| e.to_string())?;
        if cancelled() || self.backend.is_session_locked() {
            self.invalidate();
            return Ok(vec![]);
        }
        let rows = filter_items(&items, query, limit);
        if let Ok(mut guard) = self.cache.lock() {
            *guard = Some((Instant::now(), items));
        }
        Ok(rows)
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
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session is locked".into());
        }
        if key.as_str() != "builtin.menu-items:search" {
            return PluginActionOutcome::Error("Unknown menu item action".into());
        }
        let Some(path_json) = payload.get("path_json") else {
            return PluginActionOutcome::Error("Missing menu item path".into());
        };
        let Ok(path) = serde_json::from_str::<Vec<String>>(path_json) else {
            return PluginActionOutcome::Error("Invalid menu item path".into());
        };
        if !valid_menu_path(&path) {
            return PluginActionOutcome::Error("Invalid menu item path segments".into());
        }
        if cancelled() || self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if action != "invoke" {
            let text = match action {
                "copy-path" => Some(path.join(" › ")),
                "copy-title" => path.last().cloned(),
                "copy-shortcut" => payload
                    .get("shortcut")
                    .filter(|s| {
                        !s.trim().is_empty()
                            && s.len() <= MAX_SEGMENT_BYTES
                            && !s.chars().any(char::is_control)
                    })
                    .cloned(),
                _ => None,
            };
            return match text {
                Some(text) => PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: false,
                    hud: Some("Copied".into()),
                    hide_overlay: true,
                },
                None => PluginActionOutcome::Error("Unknown menu item action".into()),
            };
        }
        self.invalidate();
        match self.backend.invoke_app_menu_item(&path) {
            Ok(()) => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some("Ran menu item".into()),
                toast: None,
            },
            Err(e) => PluginActionOutcome::Error(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    fn sample_items() -> Vec<AppMenuItem> {
        vec![
            AppMenuItem {
                path: vec!["File".into(), "Save As…".into()],
                title: "Save As…".into(),
                shortcut: Some("⇧⌘S".into()),
                enabled: true,
            },
            AppMenuItem {
                path: vec!["Edit".into(), "Find".into(), "Find in Files…".into()],
                title: "Find in Files…".into(),
                shortcut: Some("⇧⌘F".into()),
                enabled: true,
            },
            AppMenuItem {
                path: vec!["File".into(), "Revert".into()],
                title: "Revert".into(),
                shortcut: None,
                enabled: false,
            },
        ]
    }

    fn setup() -> (Arc<MockPlatformBackend>, Box<dyn BuiltinPlugin>) {
        let backend = Arc::new(MockPlatformBackend::default());
        *backend.menu_items.lock().unwrap() = sample_items();
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let p = plugin(&cfg, backend.clone());
        (backend, p)
    }

    #[test]
    fn root_command_opens_search_and_dismisses_only_for_invoke() {
        let (_backend, p) = setup();
        assert!(p.manifest().validate().is_ok());
        assert!(p.search_on_empty());
        let root = p.root_items().pop().unwrap();
        assert_eq!(root.stable_key.as_str(), "builtin.menu-items:search");
        assert_eq!(root.title, "Search Menu Items");
        assert!(!p.dismiss_before_execute(&root.stable_key, "search", &root.payload));
        assert!(p.dismiss_before_execute(&root.stable_key, "invoke", &root.payload));
        assert_eq!(
            p.execute(&root.stable_key, "search", &root.payload, None),
            PluginActionOutcome::PushSearch {
                placeholder: PLACEHOLDER.into(),
            }
        );
    }

    #[test]
    fn search_filters_enabled_items_formats_rows_and_invokes() {
        let (backend, p) = setup();
        let all = p.search("", 10, &|| false).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].title, "Save As…");
        assert_eq!(all[0].subtitle.as_deref(), Some("File › Save As…"));
        assert_eq!(all[0].category, "⇧⌘S");
        assert_eq!(all[0].actions[0].id.0, "invoke");
        for (action, expected) in [
            ("copy-path", "File › Save As…"),
            ("copy-title", "Save As…"),
            ("copy-shortcut", "⇧⌘S"),
        ] {
            assert!(
                matches!(p.execute(&all[0].stable_key, action, &all[0].payload, None),
                PluginActionOutcome::CopyToClipboard { text, .. } if text == expected)
            );
        }
        assert!(backend.invoked_menu_items.lock().unwrap().is_empty());

        let by_path = p.search("edit > find", 10, &|| false).unwrap();
        assert_eq!(by_path.len(), 1);
        assert_eq!(by_path[0].title, "Find in Files…");
        assert_eq!(
            by_path[0].subtitle.as_deref(),
            Some("Edit › Find › Find in Files…")
        );

        let outcome = p.execute(&by_path[0].stable_key, "invoke", &by_path[0].payload, None);
        assert_eq!(
            outcome,
            PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some("Ran menu item".into()),
                toast: None,
            }
        );
        assert_eq!(
            *backend.invoked_menu_items.lock().unwrap(),
            vec![vec![
                "Edit".to_string(),
                "Find".to_string(),
                "Find in Files…".to_string()
            ]]
        );
    }

    #[test]
    fn cache_clears_on_empty_query_and_clear_session() {
        let (backend, p) = setup();
        assert_eq!(p.search("", 10, &|| false).unwrap().len(), 2);
        // Replace underlying menu items while cache is hot.
        backend.menu_items.lock().unwrap().clear();
        assert_eq!(p.search("save", 10, &|| false).unwrap().len(), 1);
        p.clear_session();
        assert!(p.search("save", 10, &|| false).unwrap().is_empty());
        *backend.menu_items.lock().unwrap() = sample_items();
        assert_eq!(p.search("", 10, &|| false).unwrap().len(), 2);
    }

    #[test]
    fn rejects_invalid_payloads_cancellation_and_session_lock() {
        let (backend, p) = setup();
        let key = StableCommandKey::new(ID, "search");
        for bad in [
            BTreeMap::new(),
            BTreeMap::from([("path_json".into(), "not-json".into())]),
            BTreeMap::from([("path_json".into(), "[]".into())]),
            BTreeMap::from([("path_json".into(), r#"["File",""]"#.into())]),
            BTreeMap::from([("path_json".into(), r#"["File","Bad\nItem"]"#.into())]),
        ] {
            assert!(matches!(
                p.execute(&key, "invoke", &bad, None),
                PluginActionOutcome::Error(_)
            ));
        }

        let valid_payload = BTreeMap::from([("path_json".into(), r#"["File","Save As…"]"#.into())]);
        assert!(p.search("", 10, &|| true).unwrap().is_empty());
        assert!(matches!(
            p.execute_cancellable(&key, "invoke", &valid_payload, None, &|| true),
            PluginActionOutcome::Error(_)
        ));

        *backend.locked.lock().unwrap() = true;
        assert!(p.search("", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            p.execute(&key, "invoke", &valid_payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(backend.invoked_menu_items.lock().unwrap().is_empty());
    }
}
