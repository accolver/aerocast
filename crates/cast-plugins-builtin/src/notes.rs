//! Private, on-demand Markdown search. Only the launcher command enters root search.
use super::*;
use cast_platform::{MAX_SEARCH_QUERY_BYTES, valid_file_search_path};
use cast_plugin_api::{PreferenceKind, PreferenceSpec};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    path::{Component, Path},
    sync::Mutex,
};

const ID: &str = "builtin.notes";
const DEFAULT_DIR: &str = "~/Documents/AeroCast Notes";
const PLACEHOLDER: &str = "Search notes or enter a new title…";
const PREVIEW_BYTES: u64 = 256 * 1024;
const INVALID: &str = "Invalid note or action";

#[derive(Clone, PartialEq, Eq)]
struct FileStamp {
    modified: Option<std::time::SystemTime>,
    len: u64,
    ino: u64,
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    let ino = {
        use std::os::unix::fs::MetadataExt;
        meta.ino()
    };
    #[cfg(not(unix))]
    let ino = 0;
    FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        ino,
    }
}

struct CachedNote {
    stamp: FileStamp,
    lower_snippet: String,
}

struct Notes {
    directory: String,
    obsidian: bool,
    backend: Arc<dyn PlatformBackend>,
    cache: Mutex<HashMap<PathBuf, CachedNote>>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let pref = |key: &str| config.plugin_overrides.get(ID)?.preferences.get(key);
    Box::new(Notes {
        directory: pref("directory")
            .cloned()
            .unwrap_or_else(|| DEFAULT_DIR.into()),
        obsidian: pref("obsidian").is_some_and(|v| v == "true"),
        backend,
        cache: Mutex::default(),
    })
}

fn row(title: &str, subtitle: &str, actions: &[(&str, &str)]) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec![
            "markdown".into(),
            "quick capture".into(),
            "create note".into(),
        ],
        icon: IconSpec::Symbol("file-text".into()),
        category: "Command".into(),
        priority: 10,
        actions: actions
            .iter()
            .enumerate()
            .map(|(i, &(id, title))| ActionNode {
                id: ActionId(id.into()),
                title: title.into(),
                shortcut: ["Enter", "Mod+Enter"].get(i).map(|s| (*s).into()),
                destructive: false,
                section: None,
            })
            .collect(),
        payload: BTreeMap::new(),
    }
}

fn strip_md_suffix(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed
        .as_bytes()
        .last_chunk::<3>()
        .is_some_and(|tail| tail.eq_ignore_ascii_case(b".md"))
    {
        trimmed[..trimmed.len() - 3].trim()
    } else {
        trimmed
    }
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn note_path(root: &Path, name: &str) -> Option<PathBuf> {
    if name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.trim() != name
        || !name
            .as_bytes()
            .last_chunk::<3>()
            .is_some_and(|tail| tail.eq_ignore_ascii_case(b".md"))
        || is_windows_reserved(name)
    {
        return None;
    }
    let path = root.join(name);
    valid_file_search_path(path.to_str()?).then_some(path)
}

#[cfg(unix)]
struct NotesDir(std::os::fd::OwnedFd);

#[cfg(unix)]
impl NotesDir {
    fn open(root: &Path) -> std::io::Result<Self> {
        use rustix::fs::{Mode, OFlags, open};
        open(
            root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(Self)
        .map_err(std::io::Error::from)
    }

    fn open_read(&self, name: &str) -> Option<fs::File> {
        use rustix::fs::{Mode, OFlags, openat};
        let fd = openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?;
        let file = fs::File::from(fd);
        file.metadata().ok()?.is_file().then_some(file)
    }

    fn create_new(&self, name: &str) -> std::io::Result<fs::File> {
        use rustix::fs::{Mode, OFlags, openat};
        let fd = openat(
            &self.0,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(std::io::Error::from)?;
        Ok(fs::File::from(fd))
    }

    fn is_regular_file(&self, name: &str) -> bool {
        self.open_read(name).is_some()
    }
}

#[cfg(not(unix))]
struct NotesDir {
    root: PathBuf,
    #[cfg(windows)]
    _pin: fs::File,
}

#[cfg(not(unix))]
impl NotesDir {
    fn open(root: &Path) -> std::io::Result<Self> {
        let meta = root.symlink_metadata()?;
        if !meta.is_dir() {
            return Err(std::io::Error::other("not a directory"));
        }
        Ok(Self {
            root: root.to_path_buf(),
            #[cfg(windows)]
            _pin: super::win_files::pin_directory(root)?,
        })
    }

    fn open_read(&self, name: &str) -> Option<fs::File> {
        let path = self.root.join(name);
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
        }
        #[cfg(windows)]
        let file = super::win_files::read_file(&path).ok()?;
        #[cfg(not(windows))]
        let file = fs::OpenOptions::new().read(true).open(&path).ok()?;
        file.metadata().ok()?.is_file().then_some(file)
    }

    fn create_new(&self, name: &str) -> std::io::Result<fs::File> {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(self.root.join(name))
    }

    fn is_regular_file(&self, name: &str) -> bool {
        self.root
            .join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    }
}

fn ensure_root_dir(root: &Path) -> Result<(), &'static str> {
    match root.symlink_metadata() {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => return Err("Notes directory is inaccessible, a symlink or not a folder"),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err("Cannot create the notes directory"),
    }
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent).map_err(|_| "Cannot create the notes directory")?;
    }
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(root) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            if root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                Ok(())
            } else {
                Err("Notes directory is inaccessible, a symlink or not a folder")
            }
        }
        Err(_) => Err("Cannot create the notes directory"),
    }
}

fn read_file_bounded(file: fs::File, limit: u64) -> Option<String> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    let truncated = bytes.len() > limit as usize;
    bytes.truncate(limit as usize);
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if truncated && limit == PREVIEW_BYTES {
        text.push_str("\n\n… (truncated; open to read the full note)");
    }
    Some(text)
}

impl Notes {
    fn root(&self) -> Result<PathBuf, &'static str> {
        let invalid = "Choose an absolute notes directory or a path starting with ~/";
        let root = match self.directory.strip_prefix("~/") {
            Some(relative) if !relative.starts_with('/') => {
                dirs::home_dir().ok_or(invalid)?.join(relative)
            }
            _ => PathBuf::from(&self.directory),
        };
        if !valid_file_search_path(root.to_str().ok_or(invalid)?)
            || root.parent().is_none()
            || root.components().any(|c| c == Component::ParentDir)
        {
            return Err(invalid);
        }
        // Strip trailing separators and `/.` before checking for a symlink.
        let root: PathBuf = root.components().collect();
        match root.symlink_metadata() {
            Ok(m) if m.is_dir() => Ok(root),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(root),
            _ => Err("Notes directory is inaccessible, a symlink or not a folder"),
        }
    }

    fn save(
        &self,
        root: &Path,
        text: &str,
        capture: bool,
    ) -> Result<PluginActionOutcome, &'static str> {
        if text.trim().is_empty()
            || text.len() > MAX_SEARCH_QUERY_BYTES
            || text.chars().any(char::is_control)
        {
            return Err(INVALID);
        }
        let (name, content) = if capture {
            let stamp = jiff::Zoned::now()
                .strftime("%Y-%m-%d %H-%M-%S-%9f")
                .to_string();
            (format!("Capture {stamp}.md"), format!("{text}\n"))
        } else {
            let title = strip_md_suffix(text);
            if title.is_empty() || title.len() > 240 {
                return Err("Choose a title between 1 and 240 bytes");
            }
            (format!("{title}.md"), format!("# {title}\n\n"))
        };
        let path = note_path(root, &name)
            .ok_or("Choose a visible filename without path separators or colons")?;
        ensure_root_dir(root)?;
        let dir = NotesDir::open(root)
            .map_err(|_| "Notes directory is inaccessible, a symlink or not a folder")?;
        let mut file = dir.create_new(&name).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => "Note already exists; open it or choose a different title",
            _ => "Cannot create note",
        })?;
        file.write_all(content.as_bytes())
            .map_err(|_| "Cannot finish writing note")?;
        if capture {
            Ok(PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some("Note saved".into()),
                toast: None,
            })
        } else {
            Ok(PluginActionOutcome::OpenTarget {
                target: path.display().to_string(),
                hide_overlay: true,
            })
        }
    }

    fn snippet_contains(
        &self,
        dir: &NotesDir,
        root: &Path,
        name: &str,
        stamp: &FileStamp,
        needle: &str,
    ) -> bool {
        let key = root.join(name);
        if let Some(cached) = self.cache.lock().unwrap().get(&key)
            && cached.stamp == *stamp
        {
            return cached.lower_snippet.contains(needle);
        }
        let Some(file) = dir.open_read(name) else {
            return false;
        };
        let actual_stamp = file
            .metadata()
            .ok()
            .map(|m| file_stamp(&m))
            .unwrap_or_else(|| stamp.clone());
        let Some(text) = read_file_bounded(file, 32 * 1024) else {
            return false;
        };
        let lower_snippet = text.to_lowercase();
        let matched = lower_snippet.contains(needle);
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= 1024 {
            cache.clear();
        }
        cache.insert(
            key,
            CachedNote {
                stamp: actual_stamp,
                lower_snippet,
            },
        );
        matched
    }

    fn open_actions(&self) -> Vec<(&'static str, &'static str)> {
        let mut actions = vec![("open", "Edit in Default App")];
        if self.obsidian {
            actions.push(("obsidian", "Open in Obsidian"));
        }
        actions.push(("folder", "Open Notes Folder"));
        actions
    }

    fn run(
        &self,
        action: &str,
        payload: &BTreeMap<String, String>,
    ) -> Result<PluginActionOutcome, &'static str> {
        let root = self.root()?;
        if matches!(action, "capture" | "create") {
            return self.save(
                &root,
                payload.get("text").ok_or(INVALID)?,
                action == "capture",
            );
        }
        let name = payload.get("name").ok_or(INVALID)?;
        let path = note_path(&root, name).ok_or(INVALID)?;
        let dir = NotesDir::open(&root)
            .map_err(|_| "Notes directory is inaccessible, a symlink or not a folder")?;
        let target = path.to_str().ok_or(INVALID)?;
        match action {
            "preview" => {
                let file = dir.open_read(name).ok_or("Note no longer available")?;
                // The detail frame handles "copy" locally, including the truncation marker.
                let mut actions = self.open_actions();
                actions.insert(1, ("copy", "Copy Note Preview"));
                Ok(PluginActionOutcome::PushDetailWithActions {
                    actions: row(name, name, &actions).actions,
                    payload: payload.clone(),
                    title: name.clone(),
                    markdown: read_file_bounded(file, PREVIEW_BYTES).ok_or("Cannot read note")?,
                    metadata: vec![("Path".into(), target.into())],
                })
            }
            "open" | "folder" => {
                if !dir.is_regular_file(name) {
                    return Err("Note no longer available");
                }
                Ok(PluginActionOutcome::OpenTarget {
                    target: if action == "folder" {
                        root.to_str().ok_or(INVALID)?.into()
                    } else {
                        target.into()
                    },
                    hide_overlay: true,
                })
            }
            "obsidian" if self.obsidian => {
                if !dir.is_regular_file(name) {
                    return Err("Note no longer available");
                }
                Ok(PluginActionOutcome::OpenTarget {
                    target: format!(
                        "obsidian://open?path={}",
                        cast_script::percent_encode_rfc3986(target)
                    ),
                    hide_overlay: true,
                })
            }
            _ => Err(INVALID),
        }
    }
}

impl BuiltinPlugin for Notes {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Notes",
            "Search and capture local Markdown notes",
            vec![CommandContribution {
                id: "search".into(),
                title: "Search Notes".into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: vec!["markdown".into(), "capture".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.preferences = vec![
            PreferenceSpec {
                name: "directory".into(),
                title: "Notes directory".into(),
                description: "Folder containing Markdown notes".into(),
                kind: PreferenceKind::Directory,
                required: false,
                default_value: Some(DEFAULT_DIR.into()),
            },
            PreferenceSpec {
                name: "obsidian".into(),
                title: "Open in Obsidian".into(),
                description: "Add an action for notes inside a registered vault".into(),
                kind: PreferenceKind::Checkbox,
                required: false,
                default_value: Some("false".into()),
            },
        ];
        manifest
            .capabilities
            .filesystem_read
            .push(self.directory.clone());
        manifest
            .capabilities
            .filesystem_write
            .push(self.directory.clone());
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![row(
            "Search Notes",
            "Quick capture, create or edit Markdown notes",
            &[("search", "Search Notes")],
        )]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.notes:search" && action == "search").then_some(PLACEHOLDER)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.cache.lock().unwrap().clear();
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if self.backend.is_session_locked() {
            self.clear_session();
            return Ok(vec![]);
        }
        if limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter single line of text".into());
        }
        let root = self.root()?;
        let query = query.trim();
        let capture = query.strip_prefix("+ ");
        let text = capture.unwrap_or(query).trim();
        let mut drafts = Vec::new();
        if !text.is_empty() {
            let mut draft = row(
                "Quick Capture",
                text,
                &[("capture", "Save as Timestamped Note")],
            );
            draft.payload.insert("text".into(), text.into());
            if capture.is_some() {
                return Ok(vec![draft]);
            }
            drafts.push(draft);
            let title = strip_md_suffix(text);
            if !title.is_empty()
                && title.len() <= 240
                && note_path(&root, &format!("{title}.md")).is_some()
            {
                let mut create = row(
                    "Create and Edit Note",
                    text,
                    &[("create", "Create and Open")],
                );
                create.payload.insert("text".into(), text.into());
                drafts.push(create);
            }
        }
        let dir = match NotesDir::open(&root) {
            Ok(dir) => dir,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                drafts.truncate(limit);
                return Ok(drafts);
            }
            Err(_) => return Err("Cannot list the notes directory".into()),
        };
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                drafts.truncate(limit);
                return Ok(drafts);
            }
            Err(_) => return Err("Cannot list the notes directory".into()),
        };
        let mut files = Vec::new();
        for entry in entries.take(4096).flatten() {
            if cancelled() {
                return Ok(vec![]);
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if note_path(&root, &name).is_some()
                && let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                files.push((meta.modified().ok(), file_stamp(&meta), name));
            }
        }
        files.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.cmp(&a.2)));
        let needle = query.to_lowercase();
        let mut actions = vec![("preview", "Preview Note")];
        actions.extend(self.open_actions());
        let mut rows = Vec::new();
        for (i, (_, stamp, name)) in files.into_iter().enumerate() {
            if self.backend.is_session_locked() {
                self.clear_session();
                return Ok(vec![]);
            }
            if cancelled() {
                return Ok(vec![]);
            }
            if !name.to_lowercase().contains(&needle)
                && (i >= 256 || !self.snippet_contains(&dir, &root, &name, &stamp, &needle))
            {
                continue;
            }
            let mut item = row(&name[..name.len() - 3], &name, &actions);
            item.payload.insert("name".into(), name);
            rows.push(item);
            if rows.len() >= limit.saturating_sub(drafts.len()).max(1) {
                break;
            }
        }
        rows.extend(drafts);
        rows.truncate(limit);
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if self.backend.is_session_locked() {
            self.clear_session();
            return PluginActionOutcome::Error("Session locked".into());
        }
        if key.as_str() != "builtin.notes:search" {
            return PluginActionOutcome::Error(INVALID.into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        self.run(action, payload)
            .unwrap_or_else(|e| PluginActionOutcome::Error(e.into()))
    }
}

#[cfg(test)]
mod tests;
