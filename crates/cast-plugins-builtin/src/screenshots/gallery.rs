use super::*;
use std::path::{Path, PathBuf};

pub(super) struct Gallery {
    pub(super) scopes: Result<Vec<PathBuf>, String>,
    explicit_scopes: bool,
    columns: u8,
    all_media: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_png_copy_returns_pixels_and_rejects_renamed_or_malformed_images() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Screenshot.PNG");
        std::fs::write(&path, &png).unwrap();
        let text = copy_png(&path).unwrap();
        assert!(cast_platform::clipboard::png_bytes(&text).is_some());
        let other = dir.path().join("Screenshot.jpg");
        std::fs::write(&other, png).unwrap();
        assert!(copy_png(&other).is_none());
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nbroken").unwrap();
        assert!(copy_png(&path).is_none());
    }

    #[test]
    fn configured_grid_and_keyboard_filter_share_scopes_without_reading_media() {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "Screen Shot 1.png",
            "Screenshot_2.JPG",
            "Portrait.heic",
            "Clip.MOV",
            "notes.txt",
        ] {
            std::fs::write(dir.path().join(file), "").unwrap();
        }
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let settings = &mut config
            .plugin_overrides
            .entry(ID.into())
            .or_default()
            .preferences;
        settings.insert("scopes".into(), dir.path().display().to_string());
        settings.insert("grid-columns".into(), "6".into());
        settings.insert("all-media".into(), "true".into());
        let plugin = plugin(
            &config,
            Arc::new(cast_platform::MockPlatformBackend::default()),
        );
        let root = root();
        assert!(matches!(
            plugin.execute(&root.stable_key, &root.actions[0].id.0, &root.payload, None),
            PluginActionOutcome::PushGrid { columns: 6, .. }
        ));
        assert_eq!(plugin.search_filter().unwrap().selected, "all");
        let all = plugin.search("", 10, &|| false).unwrap();
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|r| matches!(r.icon, IconSpec::Symbol(_))));
        assert_eq!(
            plugin
                .search_with_filter("", Some("screenshots"), 10, &|| false)
                .unwrap()
                .len(),
            2
        );
        let rows = plugin
            .search_with_filter("clip", Some("all"), 10, &|| false)
            .unwrap();
        let row = &rows[0];
        assert!(
            matches!(plugin.execute(&row.stable_key, &row.actions[1].id.0, &row.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text.ends_with("Clip.MOV"))
        );
        config
            .plugin_overrides
            .get_mut(ID)
            .unwrap()
            .preferences
            .insert("grid-columns".into(), "7".into());
        assert_eq!(Gallery::new(&config).columns, 3);
    }

    #[cfg(unix)]
    #[test]
    fn redirected_pictures_requires_an_explicit_scope() {
        let home = tempfile::tempdir().unwrap();
        let redirected = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(redirected.path(), home.path().join("Pictures")).unwrap();
        std::fs::create_dir(redirected.path().join("Screenshots")).unwrap();
        let path = home.path().join("Pictures/Screenshots");
        let mut gallery = Gallery::new(&AeroCastConfig::default_for_profile(OsProfile::Macos));
        assert!(!gallery.allowed_root(&path));
        gallery.explicit_scopes = true;
        assert!(gallery.allowed_root(&path));
    }

    #[test]
    fn only_regular_images_from_selected_directories_can_be_opened() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Shot.PNG", "Shot.txt", ".Shot.jpg"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            dir.path().join("Shot.PNG"),
            dir.path().join("Shot-link.png"),
        )
        .unwrap();
        let gallery = Gallery {
            scopes: Ok(vec![dir.path().into()]),
            explicit_scopes: true,
            columns: 3,
            all_media: true,
        };
        let rows = gallery.search("shot", None, 5, &|| false).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(gallery.search("", None, 5, &|| true).unwrap().is_empty());
        assert!(matches!(
            gallery.execute("open", &rows[0].payload),
            PluginActionOutcome::OpenTarget { .. }
        ));
        let forged = BTreeMap::from([("path".into(), "/tmp/fake.png".into())]);
        assert!(matches!(
            gallery.execute("open", &forged),
            PluginActionOutcome::Error(_)
        ));
        std::fs::remove_file(dir.path().join("Shot.PNG")).unwrap();
        assert!(matches!(
            gallery.execute("open", &rows[0].payload),
            PluginActionOutcome::Error(_)
        ));
    }
}

pub(super) fn command() -> CommandContribution {
    CommandContribution {
        id: "gallery".into(),
        title: "Search Screenshots".into(),
        subtitle: Some("Browse recent screenshots by filename".into()),
        mode: CommandMode::View,
        keywords: vec!["gallery".into(), "captures".into(), "pictures".into()],
        prefix: None,
        interval_secs: None,
        arguments: vec![],
        preferences: vec![],
    }
}

fn action(id: &str, title: &str, shortcut: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some(shortcut.into()),
        destructive: false,
        section: None,
    }
}

pub(super) fn root() -> CatalogEntry {
    let cmd = command();
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, &cmd.id),
        plugin_id: PluginId::new(ID),
        title: cmd.title,
        subtitle: cmd.subtitle,
        keywords: cmd.keywords,
        icon: IconSpec::Symbol("scan".into()),
        category: "Screenshots".into(),
        priority: 8,
        actions: vec![action("gallery", "Browse Screenshots", "Enter")],
        payload: BTreeMap::new(),
    }
}

fn media_type(path: &Path, all_media: bool) -> Option<String> {
    if !cast_platform::valid_file_search_path(path.to_str()?) {
        return None;
    }
    let name = path.file_name()?.to_str()?.to_lowercase();
    // A colon in the final component can select an NTFS alternate data stream.
    if name.starts_with('.') || (cfg!(windows) && name.contains(':')) {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "heic" | "heif" | "gif" | "avif" | "bmp" | "tif"
        | "tiff" => {
            if !all_media
                && ![
                    "screenshot",
                    "screen shot",
                    "screen_shot",
                    "screen-shot",
                    "screen capture",
                    "screencapture",
                ]
                .iter()
                .any(|prefix| name.contains(prefix))
            {
                return None;
            }
        }
        "mov" | "mp4" | "m4v" | "webm" | "mkv" | "avi" if all_media => {}
        _ => return None,
    }
    Some(ext.to_ascii_uppercase())
}

fn visible(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Hidden, system and reparse point (including junctions and cloud placeholders).
        meta.file_attributes() & (0x2 | 0x4 | 0x400) == 0
    }
    #[cfg(not(windows))]
    {
        !meta.is_symlink()
    }
}

#[cfg(any(windows, test))]
fn copy_png(path: &Path) -> Option<String> {
    use std::io::Read;
    if !path.extension()?.eq_ignore_ascii_case("png") {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || !visible(&meta) || meta.len() > MAX_PNG as u64 {
        return None;
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(MAX_PNG as u64 + 1).read_to_end(&mut bytes).ok()?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    // Share Clipboard History's decoder, image limits and binary envelope.
    cast_platform::clipboard::decode("image/png", &bytes, MAX_PNG)
}

impl Gallery {
    pub(super) fn new(config: &AeroCastConfig) -> Self {
        use settings::media::{paths, pref};
        let raw = pref(config, ID, "scopes");
        let mut scopes = paths(raw, false);
        // Redirected Pictures folders (including cloud/network paths) require explicit scopes.
        if raw.is_empty()
            && let Some(home) = dirs::home_dir()
        {
            scopes = Ok(vec![
                home.join("Pictures/AeroCast"),
                home.join("Pictures/Screenshots"),
            ]);
        }
        Self {
            scopes,
            explicit_scopes: !raw.is_empty(),
            columns: pref(config, ID, "grid-columns")
                .parse()
                .ok()
                .filter(|v| (3..=6).contains(v))
                .unwrap_or(3),
            all_media: pref(config, ID, "all-media") == "true",
        }
    }

    fn allowed_root(&self, root: &Path) -> bool {
        if self.explicit_scopes {
            return true;
        }
        let Some(pictures) = root.parent() else {
            return false;
        };
        let Some(home) = pictures.parent() else {
            return false;
        };
        let Ok(home_meta) = home.symlink_metadata() else {
            return false;
        };
        if !home_meta.is_dir() || !visible(&home_meta) {
            return false;
        }
        [pictures, root].iter().all(|p| {
            let Ok(meta) = p.symlink_metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.dev() != home_meta.dev() {
                    return false;
                }
            }
            meta.is_dir() && visible(&meta)
        })
    }

    pub(super) fn filter(&self) -> cast_protocol::ListFilter {
        cast_protocol::ListFilter {
            selected: if self.all_media { "all" } else { "screenshots" }.into(),
            options: [("screenshots", "Screenshots"), ("all", "All Media")]
                .into_iter()
                .map(|(id, label)| cast_protocol::FilterOption {
                    id: id.into(),
                    label: label.into(),
                })
                .collect(),
        }
    }

    pub(super) fn search(
        &self,
        query: &str,
        filter: Option<&str>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() || query.len() > cast_platform::MAX_SEARCH_QUERY_BYTES {
            return Ok(vec![]);
        }
        let query = query.trim().to_lowercase();
        let all_media = filter.map_or(self.all_media, |id| id == "all");
        let mut hits = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for root in self.scopes.as_ref().map_err(Clone::clone)? {
            if cancelled() {
                return Ok(vec![]);
            }
            if !self.allowed_root(root) {
                continue;
            }
            let Ok(entries) = root.read_dir() else {
                continue;
            };
            for (i, entry) in entries.take(2048).enumerate() {
                if i % 32 == 0 && cancelled() {
                    return Ok(vec![]);
                }
                let Ok(entry) = entry else { continue };
                let path = entry.path();
                let Some(kind) = media_type(&path, all_media) else {
                    continue;
                };
                if !entry
                    .file_name()
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query)
                {
                    continue;
                }
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                    && visible(&meta)
                    && seen.insert(path.clone())
                {
                    hits.push((meta.modified().ok(), path, kind));
                }
            }
        }
        if cancelled() {
            return Ok(vec![]);
        }
        hits.sort_unstable_by(|a, b| b.cmp(a));
        Ok(hits
            .into_iter()
            .take(limit)
            .map(|(_, p, kind)| {
                let path = p.display().to_string();
                let mut actions = vec![
                    action("open", "Open File", "Enter"),
                    action("copy-path", "Copy Path", "Mod+Enter"),
                    action("open-folder", "Open Containing Folder", "Mod+Shift+Enter"),
                    action("copy-name", "Copy File Name", "Mod+Shift+C"),
                ];
                if cfg!(windows) && kind == "PNG" {
                    actions.push(action("copy-image", "Copy Image", "Mod+C"));
                }
                CatalogEntry {
                    title: p.file_name().unwrap().to_string_lossy().into_owned(),
                    subtitle: Some(path.clone()),
                    // Avoid file icons, previews and thumbnails that may hydrate cloud files.
                    icon: IconSpec::Symbol(if kind == "VID" { "play" } else { "image" }.into()),
                    actions,
                    payload: BTreeMap::from([("path".into(), path)]),
                    ..root()
                }
            })
            .collect())
    }

    pub(super) fn execute(
        &self,
        action: &str,
        payload: &BTreeMap<String, String>,
    ) -> PluginActionOutcome {
        if action == "gallery" && payload.is_empty() {
            return PluginActionOutcome::PushGrid {
                placeholder: "Search by filename…".into(),
                columns: self.columns,
            };
        }
        let Some(path) = payload.get("path").filter(|path| {
            let path = Path::new(path);
            self.scopes.as_ref().is_ok_and(|dirs| {
                dirs.iter()
                    .any(|dir| path.parent() == Some(dir) && self.allowed_root(dir))
            }) && media_type(path, true).is_some()
                && path
                    .symlink_metadata()
                    .is_ok_and(|meta| meta.is_file() && visible(&meta))
        }) else {
            return PluginActionOutcome::Error("Screenshot unavailable".into());
        };
        match action {
            #[cfg(windows)]
            "copy-image" => match copy_png(Path::new(path)) {
                Some(text) => PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: true,
                    hide_overlay: true,
                    hud: Some("Image sent to clipboard".into()),
                },
                None => PluginActionOutcome::Error("Cannot copy this PNG image".into()),
            },
            "open" => PluginActionOutcome::OpenTarget {
                target: path.clone(),
                hide_overlay: true,
            },
            "open-folder" => PluginActionOutcome::OpenTarget {
                target: Path::new(path).parent().unwrap().display().to_string(),
                hide_overlay: true,
            },
            "copy-name" => PluginActionOutcome::CopyToClipboard {
                text: Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                concealed: false,
                hud: Some("Copied file name".into()),
                hide_overlay: true,
            },
            "copy-path" => PluginActionOutcome::CopyToClipboard {
                text: path.clone(),
                concealed: false,
                hud: Some("Copied screenshot path".into()),
                hide_overlay: true,
            },
            _ => PluginActionOutcome::Error("Unknown gallery action".into()),
        }
    }
}
