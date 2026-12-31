//! Inspect installed applications and safely move apps plus user leftovers to Trash.
use super::*;
use cast_platform::{MAX_SEARCH_QUERY_BYTES, OsProfile, valid_file_search_path};
use std::path::Path;

const ID: &str = "builtin.uninstaller";
const TITLE: &str = "Uninstall Applications";
const PLACEHOLDER: &str = "Choose an application to uninstall…";
const MAX_TRAVERSAL_ENTRIES: usize = 4096;

pub(super) fn plugin(
    _config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(UninstallerPlugin {
        backend,
        home_override: None,
    })
}

struct UninstallerPlugin {
    backend: Arc<dyn PlatformBackend>,
    home_override: Option<PathBuf>,
}

impl UninstallerPlugin {
    fn home_dir(&self) -> Option<PathBuf> {
        self.home_override
            .clone()
            .or_else(dirs::home_dir)
            .filter(|h| h.is_absolute() && h.parent().is_some())
    }

    fn resolve_app(&self, payload: &BTreeMap<String, String>) -> Result<InstalledApp, String> {
        let app_id = payload
            .get("app_id")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Missing application identifier".to_string())?;
        let path_str = payload
            .get("path")
            .filter(|p| valid_file_search_path(p))
            .ok_or_else(|| "Invalid application path".to_string())?;
        let apps = self.backend.discover_apps().map_err(|e| e.to_string())?;
        apps.into_iter()
            .find(|app| app.app_id == *app_id && app.path.to_string_lossy() == *path_str)
            .ok_or_else(|| "Application is no longer available".to_string())
    }
}

fn valid_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && id != "."
        && !id.starts_with('.')
        && !id.contains("..")
        && !id.contains('/')
        && !id.contains('\\')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn check_non_symlink_segments(home: &Path, segments: &[&str]) -> Option<PathBuf> {
    if segments.is_empty() {
        return None;
    }
    let mut cur = home.to_path_buf();
    for (idx, segment) in segments.iter().enumerate() {
        if segment.is_empty()
            || *segment == "."
            || *segment == ".."
            || segment.contains('/')
            || segment.contains('\\')
        {
            return None;
        }
        cur.push(segment);
        let meta = cur.symlink_metadata().ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if idx + 1 < segments.len() && !meta.file_type().is_dir() {
            return None;
        }
    }
    Some(cur)
}

/// Discover explicit user-owned leftover paths under `home` for `app`,
/// strictly validating `app.app_id` and skipping any symlinks.
pub(crate) fn discover_leftovers(home: &Path, app: &InstalledApp) -> Vec<PathBuf> {
    discover_leftovers_for_profile(home, app, OsProfile::current_default())
}

fn discover_leftovers_for_profile(
    home: &Path,
    app: &InstalledApp,
    profile: OsProfile,
) -> Vec<PathBuf> {
    if !home.is_absolute() || home.parent().is_none() || !valid_app_id(&app.app_id) {
        return Vec::new();
    }
    let id = app.app_id.as_str();
    let mut results = Vec::new();
    match profile {
        OsProfile::Macos => {
            let plist = format!("{id}.plist");
            let saved_state = format!("{id}.savedState");
            let candidates: [&[&str]; 6] = [
                &["Library", "Application Support", id],
                &["Library", "Caches", id],
                &["Library", "Preferences", &plist],
                &["Library", "Saved Application State", &saved_state],
                &["Library", "Logs", id],
                &["Library", "Containers", id],
            ];
            for segments in candidates {
                if let Some(found) = check_non_symlink_segments(home, segments) {
                    results.push(found);
                }
            }
        }
        OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome | OsProfile::LinuxX11 => {
            let candidates: [&[&str]; 3] = [
                &[".config", id],
                &[".cache", id],
                &[".local", "share", id],
            ];
            for segments in candidates {
                if let Some(found) = check_non_symlink_segments(home, segments) {
                    results.push(found);
                }
            }
        }
        OsProfile::Windows => {}
    }
    results
}

fn is_safe_app_trash_path(path: &Path, home: Option<&Path>) -> bool {
    let Some(path_str) = path.to_str() else {
        return false;
    };
    if !valid_file_search_path(path_str) || path.parent().is_none() {
        return false;
    }
    if let Some(h) = home
        && (path == h || h.starts_with(path))
    {
        return false;
    }
    const PROTECTED: &[&str] = &[
        "/",
        "/Applications",
        "/System",
        "/Library",
        "/Users",
        "/home",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/var",
        "/lib",
        "/opt",
    ];
    if PROTECTED.iter().any(|p| Path::new(p) == path) {
        return false;
    }
    !path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
}

fn bounded_size(path: &Path, remaining: &mut usize) -> (u64, bool) {
    if *remaining == 0 {
        return (0, true);
    }
    *remaining -= 1;
    let Ok(meta) = path.symlink_metadata() else {
        return (0, false);
    };
    if meta.file_type().is_symlink() {
        return (0, false);
    }
    if meta.file_type().is_file() {
        return (meta.len(), false);
    }
    if !meta.file_type().is_dir() {
        return (0, false);
    }

    let mut total: u64 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if *remaining == 0 {
                return (total, true);
            }
            *remaining -= 1;
            let entry_path = entry.path();
            let Ok(m) = entry_path.symlink_metadata() else {
                continue;
            };
            if m.file_type().is_symlink() {
                continue;
            }
            if m.file_type().is_file() {
                total = total.saturating_add(m.len());
            } else if m.file_type().is_dir() {
                stack.push(entry_path);
            }
        }
    }
    (total, false)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn action(id: &str, title: &str, shortcut: Option<&str>, destructive: bool, section: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: shortcut.map(str::to_owned),
        destructive,
        section: section.map(str::to_owned),
    }
}

fn command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Inspect and move applications and leftover files to Trash".into()),
        keywords: vec![
            "uninstall".into(),
            "remove".into(),
            "trash".into(),
            "app".into(),
            "cleanup".into(),
        ],
        category: "Command".into(),
        priority: 8,
        icon: IconSpec::Symbol("trash-2".into()),
        actions: vec![action("search", TITLE, Some("Enter"), false, None)],
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for UninstallerPlugin {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "App Uninstaller",
            "Inspect installed applications and safely move apps and user leftovers to Trash",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: Some("Choose an application to inspect or uninstall".into()),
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
        let mut root = command();
        if self.backend.profile() == OsProfile::Windows {
            root.subtitle = Some("Manage installed apps in Windows Settings".into());
            root.actions = vec![action("installed-apps", "Open Installed Apps", Some("Enter"), false, None)];
        }
        vec![root]
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (self.backend.profile() != OsProfile::Windows
            && key.as_str() == "builtin.uninstaller:search"
            && action == "search").then_some(PLACEHOLDER)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.profile() == OsProfile::Windows
            || limit == 0 || cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter application name without control characters".into());
        }
        let apps = self.backend.discover_apps().map_err(|e| e.to_string())?;
        if cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        let needle = query.trim().to_lowercase();
        Ok(apps
            .into_iter()
            .filter(|app| {
                if needle.is_empty() {
                    return true;
                }
                app.name.to_lowercase().contains(&needle)
                    || app.app_id.to_lowercase().contains(&needle)
                    || app.path.to_string_lossy().to_lowercase().contains(&needle)
                    || app
                        .keywords
                        .iter()
                        .any(|k| k.to_lowercase().contains(&needle))
            })
            .take(limit)
            .map(|app| {
                let path_str = app.path.to_string_lossy().to_string();
                let mut payload = BTreeMap::new();
                payload.insert("app_id".into(), app.app_id);
                payload.insert("name".into(), app.name.clone());
                payload.insert("path".into(), path_str.clone());
                CatalogEntry {
                    title: app.name,
                    subtitle: None,
                    icon: IconSpec::AppPath(path_str),
                    category: "Application".into(),
                    actions: vec![
                        action("preview", "Inspect Files & Size", Some("Enter"), false, None),
                        action(
                            "uninstall",
                            "Move App & Leftovers to Trash",
                            None,
                            true,
                            Some("Danger"),
                        ),
                    ],
                    payload,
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
        if key.as_str() != "builtin.uninstaller:search" {
            return PluginActionOutcome::Error("Unknown uninstaller command".into());
        }
        if self.backend.profile() == OsProfile::Windows {
            // The Windows catalogue contains Start Menu shortcuts. Removing a
            // shortcut does not uninstall its target; let Windows own removal.
            return if action == "installed-apps" && payload.is_empty() {
                PluginActionOutcome::OpenTarget {
                    target: cast_platform::settings::INSTALLED_APPS.into(),
                    hide_overlay: true,
                }
            } else {
                PluginActionOutcome::Error("Use Installed Apps in Windows Settings".into())
            };
        }
        let app = match self.resolve_app(payload) {
            Ok(app) => app,
            Err(e) => return PluginActionOutcome::Error(e),
        };
        let home = self.home_dir();
        let leftovers = home
            .as_deref()
            .map(|h| {
                if self.backend.profile() == OsProfile::current_default() {
                    discover_leftovers(h, &app)
                } else {
                    discover_leftovers_for_profile(h, &app, self.backend.profile())
                }
            })
            .unwrap_or_default();

        match action {
            "preview" => {
                let mut remaining = MAX_TRAVERSAL_ENTRIES;
                let (app_size, mut truncated) = bounded_size(&app.path, &mut remaining);
                let mut total_size = app_size;
                let mut leftover_lines = Vec::with_capacity(leftovers.len());
                for leftover in &leftovers {
                    let (size, t) = bounded_size(leftover, &mut remaining);
                    truncated |= t;
                    total_size = total_size.saturating_add(size);
                    leftover_lines.push(format!(
                        "- `{}` — {}",
                        leftover.display(),
                        format_bytes(size)
                    ));
                }
                let size_summary = if truncated {
                    format!(
                        "{} (partial; >{MAX_TRAVERSAL_ENTRIES} entries)",
                        format_bytes(total_size)
                    )
                } else {
                    format_bytes(total_size)
                };
                let summary = if leftovers.is_empty() {
                    format!(
                        "Moving **{}** to Trash will free **{size_summary}**. No user leftover files were found; you can restore the app from Trash if needed.",
                        app.name
                    )
                } else {
                    let count = leftovers.len();
                    let noun = if count == 1 {
                        "leftover item"
                    } else {
                        "leftover items"
                    };
                    format!(
                        "Moving **{}** and {count} {noun} to Trash will free **{size_summary}**. You can restore items from Trash if needed.",
                        app.name
                    )
                };
                let mut lines = vec![
                    summary,
                    String::new(),
                    "## Application".into(),
                    format!("- `{}` — {}", app.path.display(), format_bytes(app_size)),
                    String::new(),
                    "## User Leftovers".into(),
                ];
                if leftover_lines.is_empty() {
                    lines.push("No user leftover files found.".into());
                } else {
                    lines.extend(leftover_lines);
                }
                let mut actions = vec![self::action(
                    "uninstall",
                    "Move to Trash",
                    Some("Enter"),
                    true,
                    Some("Danger"),
                )];
                if !leftovers.is_empty() {
                    actions.push(self::action(
                        "uninstall_app_only",
                        "Move App Only to Trash",
                        None,
                        true,
                        Some("Danger"),
                    ));
                }
                actions.push(self::action("copy", "Copy Details", Some("Mod+Enter"), false, None));
                PluginActionOutcome::PushDetailWithActions {
                    title: format!("Uninstall {}", app.name),
                    markdown: lines.join("\n"),
                    metadata: vec![
                        ("Application".into(), app.name),
                        ("App ID".into(), app.app_id),
                        ("Items".into(), (1 + leftovers.len()).to_string()),
                        ("Total Size".into(), size_summary),
                    ],
                    actions,
                    payload: payload.clone(),
                }
            }
            "uninstall" => {
                let mut paths = Vec::new();
                if is_safe_app_trash_path(&app.path, home.as_deref()) {
                    paths.push(app.path.clone());
                }
                for leftover in leftovers {
                    if !paths.contains(&leftover) {
                        paths.push(leftover);
                    }
                }
                if paths.is_empty() {
                    return PluginActionOutcome::Error(
                        "No safe removable application files found".into(),
                    );
                }
                if cancelled() || self.backend.is_session_locked() {
                    return PluginActionOutcome::Error("Cancelled".into());
                }
                let count = paths.len();
                match self.backend.trash_paths(&paths) {
                    Ok(()) => PluginActionOutcome::Done {
                        hide_overlay: false,
                        hud: Some(format!(
                            "Moved {} ({count} {}) to Trash",
                            app.name,
                            if count == 1 { "item" } else { "items" }
                        )),
                        toast: None,
                    },
                    Err(e) => PluginActionOutcome::Error(e.to_string()),
                }
            }
            "uninstall_app_only" => {
                if !is_safe_app_trash_path(&app.path, home.as_deref()) {
                    return PluginActionOutcome::Error(
                        "No safe removable application files found".into(),
                    );
                }
                if cancelled() || self.backend.is_session_locked() {
                    return PluginActionOutcome::Error("Cancelled".into());
                }
                match self.backend.trash_paths(std::slice::from_ref(&app.path)) {
                    Ok(()) => PluginActionOutcome::Done {
                        hide_overlay: false,
                        hud: Some(format!("Moved {} to Trash (kept leftovers)", app.name)),
                        toast: None,
                    },
                    Err(e) => PluginActionOutcome::Error(e.to_string()),
                }
            }
            _ => PluginActionOutcome::Error("Unknown uninstaller action".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn windows_hands_off_removal_without_trashing_shortcuts() {
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Windows),
            ..Default::default()
        });
        let plugin = UninstallerPlugin { backend, home_override: None };
        let row = plugin.root_items().pop().unwrap();
        assert!(matches!(
            plugin.execute(&row.stable_key, &row.actions[0].id.0, &row.payload, None),
            PluginActionOutcome::OpenTarget { target, .. } if target == "ms-settings:appsfeatures"
        ));
        assert!(matches!(
            plugin.execute(&row.stable_key, "uninstall", &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
    }

    fn make_app(id: &str, name: &str, path: PathBuf) -> InstalledApp {
        InstalledApp {
            app_id: id.into(),
            name: name.into(),
            path,
            keywords: vec!["demo".into()],
        }
    }

    #[test]
    fn discovers_leftovers_and_skips_symlinks_and_unsafe_ids() {
        let home = tempfile::tempdir().unwrap();
        let app = make_app(
            "com.example.Demo",
            "Demo",
            home.path().join("Applications/Demo.app"),
        );

        // Create macOS leftover paths + symlink trap.
        let mac_support = home.path().join("Library/Application Support/com.example.Demo");
        let mac_cache = home.path().join("Library/Caches/com.example.Demo");
        let mac_prefs = home.path().join("Library/Preferences/com.example.Demo.plist");
        let mac_logs_parent = home.path().join("Library/Logs");
        #[cfg(unix)]
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(&mac_support).unwrap();
        std::fs::write(mac_support.join("state.db"), vec![b'a'; 128]).unwrap();
        std::fs::create_dir_all(&mac_cache).unwrap();
        std::fs::create_dir_all(mac_prefs.parent().unwrap()).unwrap();
        std::fs::write(&mac_prefs, b"plist").unwrap();
        std::fs::create_dir_all(&mac_logs_parent).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), mac_logs_parent.join("com.example.Demo"))
            .unwrap();

        let mac_found =
            discover_leftovers_for_profile(home.path(), &app, OsProfile::Macos);
        assert!(mac_found.contains(&mac_support));
        assert!(mac_found.contains(&mac_cache));
        assert!(mac_found.contains(&mac_prefs));
        assert!(!mac_found.contains(&mac_logs_parent.join("com.example.Demo")));

        // Create Linux leftover paths + symlink trap.
        let linux_cfg = home.path().join(".config/com.example.Demo");
        let linux_cache = home.path().join(".cache/com.example.Demo");
        let linux_share_parent = home.path().join(".local/share");
        std::fs::create_dir_all(&linux_cfg).unwrap();
        std::fs::create_dir_all(&linux_cache).unwrap();
        std::fs::create_dir_all(&linux_share_parent).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            outside.path(),
            linux_share_parent.join("com.example.Demo"),
        )
        .unwrap();

        let linux_found = discover_leftovers_for_profile(
            home.path(),
            &app,
            OsProfile::LinuxWaylandLayerShell,
        );
        assert_eq!(linux_found, vec![linux_cfg.clone(), linux_cache.clone()]);

        // Verify public discover_leftovers matches the host OS profile.
        let host_found = discover_leftovers(home.path(), &app);
        #[cfg(target_os = "macos")]
        assert_eq!(host_found, mac_found);
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        assert_eq!(host_found, linux_found);
        #[cfg(target_os = "windows")]
        assert!(host_found.is_empty());

        // Unsafe app_ids must always return empty.
        for bad_id in ["", ".", "..", "../etc", "a/b", "a\\b", ".hidden", "bad..id", "a b"] {
            let bad = make_app(bad_id, "Bad", home.path().join("Bad.app"));
            assert!(discover_leftovers(home.path(), &bad).is_empty());
            assert!(
                discover_leftovers_for_profile(home.path(), &bad, OsProfile::Macos).is_empty()
            );
            assert!(
                discover_leftovers_for_profile(
                    home.path(),
                    &bad,
                    OsProfile::LinuxWaylandLayerShell
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn preview_detail_and_safe_uninstall_trash_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("apps").join("Demo.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("binary"), vec![0u8; 2048]).unwrap();

        let home = tmp.path().join("home");
        let leftover = home.join(".config").join("com.example.Demo");
        std::fs::create_dir_all(&leftover).unwrap();
        std::fs::write(leftover.join("prefs.toml"), vec![b'x'; 512]).unwrap();

        let app = make_app("com.example.Demo", "Demo", app_dir.clone());
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::LinuxWaylandLayerShell),
            apps: std::sync::Mutex::new(vec![app]),
            ..Default::default()
        });
        let plugin = UninstallerPlugin {
            backend: backend.clone(),
            home_override: Some(home),
        };

        assert!(plugin.manifest().validate().is_ok());
        assert!(plugin.search_on_empty());
        let root = plugin.root_items().pop().unwrap();
        assert_eq!(root.stable_key.as_str(), "builtin.uninstaller:search");
        assert_eq!(
            plugin.execute(&root.stable_key, "search", &root.payload, None),
            PluginActionOutcome::PushSearch {
                placeholder: PLACEHOLDER.into(),
            }
        );

        let rows = plugin.search("demo", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].subtitle, None);
        assert_eq!(rows[0].actions[0].id.0, "preview");
        assert_eq!(rows[0].actions[1].id.0, "uninstall");
        assert!(rows[0].actions[1].destructive);
        assert_eq!(rows[0].actions[1].shortcut, None);
        assert_eq!(cast_protocol::LocalEnter::Mod.resolve(&rows[0].actions), None);

        // Preview returns PushDetailWithActions listing app path, leftover path, size, and uninstall actions.
        match plugin.execute(&rows[0].stable_key, "preview", &rows[0].payload, None) {
            PluginActionOutcome::PushDetailWithActions {
                title,
                markdown,
                metadata,
                actions,
                payload,
            } => {
                assert!(title.contains("Demo"));
                assert!(markdown.contains(&app_dir.display().to_string()));
                assert!(markdown.contains(&leftover.display().to_string()));
                assert!(markdown.contains("2.5 KB"));
                assert!(metadata.iter().any(|(k, v)| k == "Total Size" && v == "2.5 KB"));
                assert_eq!(actions[0].id.0, "uninstall");
                assert!(actions[0].destructive);
                assert_eq!(actions[1].id.0, "uninstall_app_only");
                assert!(actions[1].destructive);
                assert_eq!(actions[1].shortcut, None);
                assert_eq!(actions[2].id.0, "copy");
                assert!(!actions[2].destructive);
                assert_eq!(
                    cast_protocol::LocalEnter::Mod.resolve(&actions),
                    Some((2, &actions[2]))
                );
                assert_eq!(payload, rows[0].payload);
            }
            other => panic!("expected PushDetailWithActions, got {other:?}"),
        }

        // App-only uninstall moves only the application bundle and keeps leftovers.
        match plugin.execute(
            &rows[0].stable_key,
            "uninstall_app_only",
            &rows[0].payload,
            None,
        ) {
            PluginActionOutcome::Done {
                hide_overlay: false,
                hud: Some(hud),
                toast: None,
            } => assert!(hud.contains("Demo") && hud.contains("kept leftovers")),
            other => panic!("expected Done, got {other:?}"),
        }
        assert_eq!(*backend.trashed_paths.lock().unwrap(), vec![app_dir.clone()]);
        backend.trashed_paths.lock().unwrap().clear();

        // Uninstall moves app + leftover to Trash via backend.trash_paths.
        match plugin.execute(&rows[0].stable_key, "uninstall", &rows[0].payload, None) {
            PluginActionOutcome::Done {
                hide_overlay: false,
                hud: Some(hud),
                toast: None,
            } => assert!(hud.contains("Demo") && hud.contains("2 items")),
            other => panic!("expected Done, got {other:?}"),
        }
        assert_eq!(
            *backend.trashed_paths.lock().unwrap(),
            vec![app_dir, leftover]
        );
    }

    #[test]
    fn refuses_unsafe_root_or_home_paths_and_session_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let root_app = make_app("com.example.Root", "Root", PathBuf::from("/"));
        let home_app = make_app("com.example.Home", "Home", home.clone());
        let valid_dir = tmp.path().join("Valid.app");
        std::fs::create_dir_all(&valid_dir).unwrap();
        let valid_app = make_app("com.example.Valid", "Valid", valid_dir);

        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::LinuxWaylandLayerShell),
            apps: std::sync::Mutex::new(vec![root_app, home_app, valid_app]),
            ..Default::default()
        });
        let plugin = UninstallerPlugin {
            backend: backend.clone(),
            home_override: Some(home),
        };

        let rows = plugin.search("", 10, &|| false).unwrap();
        assert_eq!(rows.len(), 3);
        // Root and Home apps have no safe removable paths -> Error and nothing trashed.
        assert!(matches!(
            plugin.execute(&rows[0].stable_key, "uninstall", &rows[0].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            plugin.execute(&rows[1].stable_key, "uninstall", &rows[1].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(backend.trashed_paths.lock().unwrap().is_empty());

        // Session lock rejects search and execution.
        *backend.locked.lock().unwrap() = true;
        assert!(plugin.search("", 10, &|| false).unwrap().is_empty());
        assert!(matches!(
            plugin.execute(&rows[2].stable_key, "preview", &rows[2].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            plugin.execute(&rows[2].stable_key, "uninstall", &rows[2].payload, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(backend.trashed_paths.lock().unwrap().is_empty());
    }
}
