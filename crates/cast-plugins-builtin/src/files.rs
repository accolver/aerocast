use super::*;
use cast_platform::{MAX_SEARCH_QUERY_BYTES, OsProfile, valid_file_search_path as valid};
use std::io::{ErrorKind, Read};
use std::path::Path;

const ID: &str = "builtin.files";
const TITLE: &str = "Search Files";
const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const MAX_COPY_ATTEMPTS: u32 = 1000;
const EMAIL: &str = "/usr/bin/xdg-email";
const WINDOWS_TAR: &str = r"C:\Windows\System32\tar.exe";
const COMPRESS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) struct FilesPlugin {
    backend: Arc<dyn PlatformBackend>,
    options: Result<cast_platform::FileSearchOptions, String>,
    root_contents: bool,
    launchers: repositories::Launchers,
}

impl FilesPlugin {
    pub(super) fn new(backend: Arc<dyn PlatformBackend>, config: &AeroCastConfig) -> Self {
        use settings::media::{paths, pref};
        let macos = backend.profile() == OsProfile::Macos;
        let options = (|| {
            Ok(cast_platform::FileSearchOptions {
                scopes: paths(pref(config, ID, "scopes"), false)?,
                ignores: paths(pref(config, ID, "ignores"), true)?
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                show_hidden: pref(config, ID, "show-hidden") == "true",
                search_contents: macos && pref(config, ID, "search-contents") == "true",
            })
        })();
        Self {
            backend,
            options,
            launchers: repositories::Launchers::new(config),
            root_contents: macos && pref(config, ID, "root-search-contents") == "true",
        }
    }

    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        options: &cast_platform::FileSearchOptions,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter name or path without control characters".into());
        }
        let backend = self
            .backend
            .file_search()
            .ok_or("Native search unavailable")?;
        let paths = backend
            .search_files_with_options(query, limit, cancelled, options)
            .map_err(|e| e.to_string())?;
        if cancelled() || self.backend.is_session_locked() {
            return Ok(vec![]);
        }
        let home = dirs::home_dir().filter(|h| h.is_absolute() && h.parent().is_some());
        Ok(paths
            .into_iter()
            .take_while(|_| !cancelled())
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
                            format!("~{}{}", std::path::MAIN_SEPARATOR, rel.display())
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
                    actions: file_actions(p, is_dir, self.backend.profile()),
                    payload: BTreeMap::from([("path".into(), path)]),
                    ..command()
                }
            })
            .collect())
    }
}

fn action(
    id: &str,
    title: &str,
    shortcut: Option<&str>,
    destructive: bool,
    section: Option<&str>,
) -> ActionNode {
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
        subtitle: Some("Find files by name or path".into()),
        keywords: vec!["find".into(), "path".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("folder".into()),
        actions: vec![action("search", TITLE, Some("Enter"), false, None)],
        payload: BTreeMap::new(),
    }
}

fn preview_actions() -> Vec<ActionNode> {
    vec![
        action("open", "Open", Some("Enter"), false, None),
        action("copy-path", "Copy Path", Some("Mod+Enter"), false, None),
        action(
            "reveal",
            if cfg!(windows) {
                "Open Containing Folder in File Explorer"
            } else {
                "Reveal in Finder / File Manager"
            },
            None,
            false,
            None,
        ),
    ]
}

fn preview_app_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "pdf" | "jpg" | "jpeg" | "png" | "tif" | "tiff" | "heic" | "gif" | "webp"
            )
        })
}

fn file_actions(path: &Path, is_dir: bool, profile: OsProfile) -> Vec<ActionNode> {
    let mut actions = preview_actions();
    let text = !is_dir && is_text_preview_path(path);
    if is_dir || text {
        actions.push(action(
            "editor",
            "Open in Editor",
            None,
            false,
            Some("Open"),
        ));
    }
    if !is_dir && profile == OsProfile::Macos && preview_app_file(path) {
        actions.push(action(
            "open-preview",
            "Open in Preview",
            None,
            false,
            Some("Open"),
        ));
    }
    actions.push(action(
        "terminal",
        if is_dir {
            "Open in Terminal"
        } else {
            "Open Containing Folder in Terminal"
        },
        None,
        false,
        Some("Open"),
    ));
    actions.push(action(
        "quicklook",
        if is_dir {
            "Show Folder Info"
        } else {
            "Preview File"
        },
        None,
        false,
        Some("Preview"),
    ));
    actions.push(action(
        "copy-name",
        if is_dir {
            "Copy Folder Name"
        } else {
            "Copy File Name"
        },
        None,
        false,
        Some("Copy"),
    ));
    actions.push(action(
        "copy-parent",
        "Copy Parent Path",
        None,
        false,
        Some("Copy"),
    ));
    if !is_dir && path.extension().is_some() {
        actions.push(action(
            "copy-stem",
            "Copy Name Without Extension",
            None,
            false,
            Some("Copy"),
        ));
    }
    if text {
        actions.push(action(
            "copy-text",
            "Copy File Contents",
            None,
            false,
            Some("Copy"),
        ));
    }
    actions.extend([
        action("copy-url", "Copy File URL", None, false, Some("Share")),
        action(
            "copy-link",
            "Copy Markdown Link",
            None,
            false,
            Some("Share"),
        ),
    ]);
    if !is_dir {
        if !matches!(profile, OsProfile::Macos | OsProfile::Windows) && Path::new(EMAIL).is_file() {
            actions.push(action(
                "email",
                "Attach to New Email",
                None,
                false,
                Some("Share"),
            ));
        }
        actions.push(action("duplicate", "Duplicate", None, false, Some("File")));
    }
    if profile != OsProfile::Windows || Path::new(WINDOWS_TAR).is_file() {
        actions.push(action(
            "compress",
            "Compress to ZIP",
            None,
            false,
            Some("File"),
        ));
    }
    if profile != OsProfile::Windows
        || dirs::home_dir().is_some_and(|home| path != home && path.starts_with(home))
    {
        let title = if profile == OsProfile::Windows {
            "Move to Recycle Bin"
        } else {
            "Move to Trash"
        };
        actions.push(action("trash", title, None, true, Some("Danger")));
    }
    actions
}

fn allowed_action(options: &cast_platform::FileSearchOptions, path: &str) -> bool {
    #[cfg(windows)]
    {
        // Match the index and directory walk even if a typed drive, scope
        // or exclusion uses different casing from the returned path.
        let mut folded = options.clone();
        for root in &mut folded.scopes {
            *root = root.to_string_lossy().to_lowercase().into();
        }
        for rule in &mut folded.ignores {
            *rule = rule.to_lowercase();
        }
        folded.allows(Path::new(&path.to_lowercase()), true)
    }
    #[cfg(not(windows))]
    options.allows(Path::new(path), true)
}

#[cfg(windows)]
fn local_target(path: &str) -> bool {
    use std::path::{Component, Prefix};
    let p = Path::new(path);
    matches!(p.components().next(), Some(Component::Prefix(d)) if matches!(d.kind(), Prefix::Disk(_)))
        && !path[2..].contains(':')
        && !path.split(['\\', '/']).any(|s| s.ends_with(['.', ' ']))
        && p.symlink_metadata()
            .is_ok_and(|m| m.is_file() || m.is_dir())
}

fn copy_file_value(path: &Path, action: &str) -> Option<String> {
    match action {
        "copy-parent" => Some(path.parent()?.to_str()?.into()),
        "copy-stem" => Some(path.file_stem()?.to_str()?.into()),
        "copy-url" | "copy-link" => {
            let url = url::Url::from_file_path(path).ok()?;
            if action == "copy-url" {
                return Some(url.to_string());
            }
            let name = path
                .file_name()?
                .to_str()?
                .replace('\\', "\\\\")
                .replace('[', "\\[")
                .replace(']', "\\]");
            Some(format!("[{name}](<{url}>)"))
        }
        "copy-text" if is_text_preview_path(path) => {
            let file = open_nofollow_readonly(path).ok()?;
            if !file.metadata().ok()?.is_file() {
                return None;
            }
            let mut text = String::new();
            file.take(MAX_PREVIEW_BYTES as u64 + 1)
                .read_to_string(&mut text)
                .ok()?;
            (text.len() <= MAX_PREVIEW_BYTES && !text.contains('\0')).then_some(text)
        }
        _ => None,
    }
}

fn is_text_preview_path(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if ext.eq_ignore_ascii_case("svg") {
            return !cfg!(target_os = "macos");
        }
        return matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "markdown"
                | "rst"
                | "adoc"
                | "json"
                | "jsonc"
                | "jsonl"
                | "toml"
                | "yaml"
                | "yml"
                | "xml"
                | "html"
                | "htm"
                | "css"
                | "scss"
                | "less"
                | "csv"
                | "tsv"
                | "ini"
                | "cfg"
                | "conf"
                | "env"
                | "log"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "rs"
                | "py"
                | "js"
                | "jsx"
                | "ts"
                | "tsx"
                | "mjs"
                | "cjs"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "cs"
                | "fs"
                | "ex"
                | "exs"
                | "dart"
                | "scala"
                | "r"
                | "pl"
                | "ps1"
                | "m"
                | "mm"
                | "diff"
                | "patch"
                | "hpp"
                | "java"
                | "kt"
                | "kts"
                | "swift"
                | "go"
                | "rb"
                | "php"
                | "lua"
                | "zig"
                | "sql"
                | "graphql"
                | "gql"
                | "nix"
                | "vue"
                | "svelte"
                | "astro"
                | "proto"
                | "tf"
                | "hcl"
                | "lock"
                | "gitignore"
                | "editorconfig"
        );
    }
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "README"
                    | "LICENSE"
                    | "Makefile"
                    | "Dockerfile"
                    | "Justfile"
                    | ".gitignore"
                    | ".env"
                    | ".editorconfig"
            )
        })
}

fn file_type_label(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "Folder".into();
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("md" | "markdown") => "Markdown (.md)".into(),
        Some("json" | "jsonc" | "jsonl") => "JSON".into(),
        Some("toml") => "TOML (.toml)".into(),
        Some("yaml" | "yml") => "YAML".into(),
        Some("rs") => "Rust (.rs)".into(),
        Some("py") => "Python (.py)".into(),
        Some("ts" | "tsx") => "TypeScript".into(),
        Some("js" | "jsx" | "mjs" | "cjs") => "JavaScript".into(),
        Some("txt") => "Plain Text (.txt)".into(),
        Some(ext) if !ext.is_empty() => format!("File (.{ext})"),
        _ => "File".into(),
    }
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

pub(super) fn code_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut run = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(max_run.max(2) + 1)
}

#[cfg(unix)]
fn open_nofollow_readonly(path: &Path) -> Result<std::fs::File, String> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| format!("Cannot open file: {e}"))?;
    Ok(std::fs::File::from(fd))
}

#[cfg(windows)]
fn open_nofollow_readonly(path: &Path) -> Result<std::fs::File, String> {
    win_files::read_file(path).map_err(|e| format!("Cannot open file: {e}"))
}

#[cfg(not(any(windows, unix)))]
fn open_nofollow_readonly(path: &Path) -> Result<std::fs::File, String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("Cannot inspect file: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err("Refusing to follow symlink".into());
    }
    std::fs::File::open(path).map_err(|e| format!("Cannot open file: {e}"))
}

fn quicklook_preview(path_str: &str) -> PluginActionOutcome {
    let path = Path::new(path_str);
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return PluginActionOutcome::Error(format!("Cannot inspect path: {e}")),
    };
    if meta.file_type().is_symlink() {
        return PluginActionOutcome::Error("Refusing to preview symlink".into());
    }
    let title = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path_str)
        .to_string();

    if meta.file_type().is_dir() {
        let metadata = vec![
            ("Path".into(), path_str.to_string()),
            ("Size".into(), "—".into()),
            ("Type".into(), file_type_label(path, true)),
        ];
        return PluginActionOutcome::PushDetail {
            title,
            markdown: format!("Directory `{path_str}`"),
            metadata,
        };
    }

    if !meta.file_type().is_file() {
        return PluginActionOutcome::Error("Unsupported file type for preview".into());
    }

    let size = meta.len();
    let file_type = file_type_label(path, false);
    let metadata = vec![
        ("Path".into(), path_str.to_string()),
        ("Size".into(), format_bytes(size)),
        ("Type".into(), file_type),
    ];

    if is_text_preview_path(path) {
        let file = match open_nofollow_readonly(path) {
            Ok(f) => f,
            Err(e) => return PluginActionOutcome::Error(e),
        };
        let stat = match file.metadata() {
            Ok(s) if s.is_file() => s,
            _ => return PluginActionOutcome::Error("Target is not a regular file".into()),
        };
        if stat.len() > MAX_PREVIEW_BYTES as u64 {
            return PluginActionOutcome::PushDetail {
                title,
                markdown: format!(
                    "Preview omitted: file size ({}) exceeds the 64 KiB text preview limit.",
                    format_bytes(stat.len())
                ),
                metadata,
            };
        }
        let mut buf = Vec::with_capacity((stat.len() as usize).min(MAX_PREVIEW_BYTES));
        if let Err(e) = file
            .take((MAX_PREVIEW_BYTES + 1) as u64)
            .read_to_end(&mut buf)
        {
            return PluginActionOutcome::Error(format!("Failed to read file: {e}"));
        }
        if buf.len() > MAX_PREVIEW_BYTES {
            return PluginActionOutcome::PushDetail {
                title,
                markdown: "Preview omitted: file exceeds the 64 KiB text preview limit.".into(),
                metadata,
            };
        }
        if buf.contains(&0) {
            return PluginActionOutcome::PushDetail {
                title,
                markdown: "Binary content detected — text preview unavailable.".into(),
                metadata,
            };
        }
        let Ok(text) = String::from_utf8(buf) else {
            return PluginActionOutcome::PushDetail {
                title,
                markdown: "Non-UTF-8 content — text preview unavailable.".into(),
                metadata,
            };
        };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let markdown = if matches!(ext.as_str(), "md" | "markdown") {
            text
        } else {
            let fence = code_fence(&text);
            format!("{fence}{ext}\n{text}\n{fence}")
        };
        return PluginActionOutcome::PushDetail {
            title,
            markdown,
            metadata,
        };
    }

    PluginActionOutcome::PushDetailWithActions {
        title,
        markdown: String::new(),
        metadata,
        actions: preview_actions(),
        payload: BTreeMap::from([("path".into(), path_str.to_owned())]),
    }
}

fn duplicate_file(src: &Path) -> PluginActionOutcome {
    let meta = match std::fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => return PluginActionOutcome::Error(format!("Cannot inspect file: {e}")),
    };
    if meta.file_type().is_symlink() {
        return PluginActionOutcome::Error("Refusing to duplicate symlink".into());
    }
    if !meta.file_type().is_file() {
        return PluginActionOutcome::Error("Only regular files can be duplicated".into());
    }
    let mut reader = match open_nofollow_readonly(src) {
        Ok(f) => f,
        Err(e) => return PluginActionOutcome::Error(e),
    };
    if !reader.metadata().is_ok_and(|m| m.is_file()) {
        return PluginActionOutcome::Error("Target is not a regular file".into());
    }
    let Some(parent) = src.parent() else {
        return PluginActionOutcome::Error("Cannot determine parent directory".into());
    };
    let Some(stem) = src
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
    else {
        return PluginActionOutcome::Error("Invalid file name".into());
    };
    let ext = src.extension().and_then(|e| e.to_str());

    for n in 1..=MAX_COPY_ATTEMPTS {
        let candidate_name = match (n, ext) {
            (1, Some(ext)) => format!("{stem} copy.{ext}"),
            (1, None) => format!("{stem} copy"),
            (_, Some(ext)) => format!("{stem} copy {n}.{ext}"),
            (_, None) => format!("{stem} copy {n}"),
        };
        let dst = parent.join(&candidate_name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dst)
        {
            Ok(mut writer) => {
                if let Err(e) = std::io::copy(&mut reader, &mut writer) {
                    drop(writer);
                    let _ = std::fs::remove_file(&dst);
                    return PluginActionOutcome::Error(format!("Failed to copy file: {e}"));
                }
                return PluginActionOutcome::Done {
                    hide_overlay: false,
                    hud: Some(format!("Duplicated as {candidate_name}")),
                    toast: None,
                };
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return PluginActionOutcome::Error(format!("Failed to create duplicate: {e}"));
            }
        }
    }
    PluginActionOutcome::Error("Too many duplicate copies already exist".into())
}

fn next_zip_destination(parent: &Path, name: &str) -> Result<(PathBuf, String), String> {
    for n in 1..=MAX_COPY_ATTEMPTS {
        let zip_name = if n == 1 {
            format!("{name}.zip")
        } else {
            format!("{name} {n}.zip")
        };
        let dst = parent.join(&zip_name);
        match dst.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok((dst, zip_name)),
            Err(e) => return Err(format!("Cannot inspect archive destination: {e}")),
            Ok(_) => {}
        }
    }
    Err("Too many ZIP archives with this name already exist".into())
}

fn compress_to_zip(
    src: &Path,
    cancelled: &dyn Fn() -> bool,
    is_locked: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    compress_with(src, cancelled, is_locked, Command::new::<&'static str>)
}

#[cfg(all(test, unix))]
#[test]
fn audit_archive_destination_claimed_during_compression() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("report");
    let dst = dir.path().join("report.zip");
    std::fs::write(&src, "report").unwrap();
    let result = compress_with(&src, &|| false, &|| false, |_| {
        std::fs::write(&dst, "other").unwrap();
        Command::new("/bin/false")
    });
    assert!(matches!(result, PluginActionOutcome::Error(_)));
    assert_eq!(std::fs::read_to_string(dst).unwrap(), "other");
}

fn compress_with(
    src: &Path,
    cancelled: &dyn Fn() -> bool,
    is_locked: &dyn Fn() -> bool,
    archiver: impl FnOnce(&'static str) -> Command,
) -> PluginActionOutcome {
    let meta = match std::fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => return PluginActionOutcome::Error(format!("Cannot inspect target: {e}")),
    };
    if meta.file_type().is_symlink() {
        return PluginActionOutcome::Error("Refusing to compress symlink".into());
    }
    let Some(parent) = src.parent() else {
        return PluginActionOutcome::Error("Cannot determine parent directory".into());
    };
    let Some(name) = src
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
    else {
        return PluginActionOutcome::Error("Invalid target name".into());
    };
    let (dst, zip_name) = match next_zip_destination(parent, name) {
        Ok(v) => v,
        Err(e) => return PluginActionOutcome::Error(e),
    };

    #[cfg(any(unix, windows))]
    {
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
        use std::process::Stdio;
        use std::time::{Duration, Instant};

        // Never give the archiver a path that another creator can claim.
        let mut staging = tempfile::Builder::new();
        #[cfg(unix)]
        staging.permissions(std::fs::Permissions::from_mode(0o700));
        #[cfg(windows)]
        staging.prefix("aerocast-zip-");
        let staging = match staging.tempdir_in(parent) {
            Ok(dir) => dir,
            Err(e) => return PluginActionOutcome::Error(format!("Cannot stage ZIP: {e}")),
        };
        let archive = staging.path().join("archive.zip");

        let mut cmd = {
            #[cfg(target_os = "macos")]
            {
                let mut c = archiver("/usr/bin/ditto");
                c.args(["-c", "-k", "--sequesterRsrc", "--keepParent", "--"])
                    .arg(src)
                    .arg(&archive);
                c
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let mut c = archiver(WINDOWS_TAR);
                c.creation_flags(0x0800_0000)
                    .current_dir(parent)
                    .args(["-a", "-cf"])
                    .arg(&archive)
                    .arg(format!("./{name}"));
                c
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let mut c = archiver("/usr/bin/zip");
                c.current_dir(parent)
                    .env_remove("ZIPOPT")
                    .env_remove("ZIP")
                    .arg("-r")
                    .arg(&archive)
                    .arg(format!("./{name}"));
                c
            }
        };

        let mut child = match cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => return PluginActionOutcome::Error(format!("Failed to start archiver: {e}")),
        };
        let start = Instant::now();
        loop {
            if cancelled() || is_locked() {
                let _ = child.kill();
                let _ = child.wait();
                return PluginActionOutcome::Error("Compression cancelled".into());
            }
            if start.elapsed() > COMPRESS_TIMEOUT {
                let _ = child.kill();
                let _ = child.wait();
                return PluginActionOutcome::Error("Compression timed out".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        // A hard link publishes atomically without overwriting
                        // a file or symlink created since the name was chosen.
                        if let Err(e) = std::fs::hard_link(&archive, &dst) {
                            return PluginActionOutcome::Error(format!("Cannot publish ZIP: {e}"));
                        }
                        return PluginActionOutcome::Done {
                            hide_overlay: false,
                            hud: Some(format!("Compressed to {zip_name}")),
                            toast: None,
                        };
                    }
                    return PluginActionOutcome::Error("Failed to compress to ZIP".into());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return PluginActionOutcome::Error(format!("Archiver wait failed: {e}"));
                }
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (cancelled, is_locked, dst, zip_name, archiver);
        PluginActionOutcome::Error("Compress to ZIP is unavailable on this platform".into())
    }
}

#[test]
fn audit_file_manifest() {
    let backend = cast_platform::MockPlatformBackend {
        profile: Some(OsProfile::Macos),
        ..Default::default()
    };
    let caps = FilesPlugin::new(
        Arc::new(backend),
        &AeroCastConfig::default_for_profile(OsProfile::Macos),
    )
    .manifest()
    .capabilities;
    assert!(caps.exec_binaries.contains(&"ditto".into()));
}

#[test]
fn audit_trash_dot_components() {
    for path in ["/tmp/foo/..", "/tmp/./foo", "/tmp/foo/."] {
        assert!(!is_safe_trash_target(Path::new(path)));
    }
}

#[cfg(windows)]
#[test]
fn windows_zip_keeps_literal_names_and_existing_archives() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("-report & notes.txt");
    std::fs::write(&source, "only the named file").unwrap();
    let existing = dir.path().join("-report & notes.txt.zip");
    std::fs::write(&existing, "unchanged").unwrap();
    let result = compress_to_zip(&source, &|| false, &|| false);
    assert!(matches!(result, PluginActionOutcome::Done { .. }));
    assert_eq!(std::fs::read(existing).unwrap(), b"unchanged");
    let archive = dir.path().join("-report & notes.txt 2.zip");
    assert!(std::fs::read(&archive).unwrap().starts_with(b"PK\x03\x04"));
    let unpack = Command::new(WINDOWS_TAR)
        .arg("-xOf")
        .arg(archive)
        .output()
        .unwrap();
    assert!(unpack.status.success());
    assert_eq!(unpack.stdout, b"only the named file");
}

#[cfg(windows)]
#[test]
fn windows_file_results_open_literal_existing_paths_within_settings() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("Work");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("Sales & costs (final).txt");
    std::fs::write(&file, "").unwrap();
    let backend = Arc::new(cast_platform::MockPlatformBackend {
        profile: Some(OsProfile::Windows),
        ..Default::default()
    });
    *backend.files.lock().unwrap() = vec![file.display().to_string()];
    let mut plugin = FilesPlugin::new(
        backend,
        &AeroCastConfig::default_for_profile(OsProfile::Windows),
    );
    plugin
        .options
        .as_mut()
        .unwrap()
        .scopes
        .push(temp.path().to_owned());
    let row = plugin
        .search_root("Sales", 12, &|| false)
        .unwrap()
        .remove(0);
    plugin.options = Ok(cast_platform::FileSearchOptions {
        scopes: vec![temp.path().join("WORK")],
        ignores: vec!["*.TMP".into()],
        ..Default::default()
    });
    let open = |path: &str| {
        plugin.execute(
            &row.stable_key,
            "open",
            &BTreeMap::from([("path".into(), path.into())]),
            None,
        )
    };
    let path = row.payload.get("path").unwrap();
    assert!(
        matches!(open(path), PluginActionOutcome::OpenTarget { target, .. } if target == *path)
    );
    let ignored = folder.join("ignored.tmp");
    std::fs::write(&ignored, "").unwrap();
    for invalid in [
        ignored.to_str().unwrap(),
        temp.path().to_str().unwrap(),
        r"\\server\share\file",
        r"\\.\NUL",
        &format!("{path}:stream"),
    ] {
        assert!(matches!(open(invalid), PluginActionOutcome::Error(_)));
    }
    std::fs::remove_file(file).unwrap();
    assert!(matches!(open(path), PluginActionOutcome::Error(_)));
}

fn is_safe_trash_target(path: &Path) -> bool {
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .as_os_str()
            .as_encoded_bytes()
            .split(|b| std::path::is_separator(*b as char))
            .any(|part| matches!(part, b"." | b".."))
    {
        return false;
    }
    if let Some(home) = dirs::home_dir()
        && (path == home || home.starts_with(path))
    {
        return false;
    }
    true
}

impl BuiltinPlugin for FilesPlugin {
    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.files:search" && action == "search").then_some(
            if self.options.as_ref().is_ok_and(|o| o.search_contents) {
                "Search files and contents…"
            } else {
                "Search files…"
            },
        )
    }

    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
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
        );
        manifest.capabilities.clipboard_write = true;
        manifest.preferences =
            settings::media::specs_for(ID, self.backend.profile() == OsProfile::Macos);
        let tools: &[&str] = match self.backend.profile() {
            OsProfile::Macos => &["mdfind", "ditto", "/usr/bin/open"],
            OsProfile::Windows => &[WINDOWS_TAR],
            _ => &["fd", "fdfind", "find", "zip", EMAIL],
        };
        manifest.capabilities.exec_binaries = tools.iter().map(|s| (*s).into()).collect();
        manifest
            .capabilities
            .exec_binaries
            .extend(self.launchers.programs());
        manifest.capabilities.exec_binaries.sort();
        manifest.capabilities.exec_binaries.dedup();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut entry = command();
        if self.options.as_ref().is_ok_and(|o| o.search_contents) {
            entry.subtitle = Some("Find files by name, path or contents".into());
        }
        vec![entry]
    }

    fn search_root(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let mut options = self.options.clone()?;
        options.search_contents = self.root_contents;
        self.search_files(query, limit, cancelled, &options)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        self.search_files(
            query,
            limit,
            cancelled,
            self.options.as_ref().map_err(Clone::clone)?,
        )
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
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session is locked".into());
        }
        if key.as_str() != "builtin.files:search" {
            return PluginActionOutcome::Error("Unknown command".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let Some(path) = payload.get("path").filter(|p| valid(p)) else {
            return PluginActionOutcome::Error("Invalid path".into());
        };
        let check_scope = cfg!(windows)
            || matches!(
                action,
                "editor" | "terminal" | "email" | "open-preview" | "copy-text"
            );
        if check_scope
            && !self
                .options
                .as_ref()
                .is_ok_and(|options| allowed_action(options, path))
        {
            return PluginActionOutcome::Error("Path outside file search settings".into());
        }
        #[cfg(windows)]
        if !local_target(path) {
            return PluginActionOutcome::Error("Choose an existing local file or folder".into());
        }
        match action {
            "open" => PluginActionOutcome::OpenTarget {
                target: path.clone(),
                hide_overlay: true,
            },
            "copy-path" | "copy_path" => PluginActionOutcome::CopyToClipboard {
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
            "copy-name" | "copy_name" => {
                let name = Path::new(path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(path);
                PluginActionOutcome::CopyToClipboard {
                    text: name.to_string(),
                    concealed: false,
                    hud: Some("File name copied".into()),
                    hide_overlay: true,
                }
            }
            "quicklook" => quicklook_preview(path),
            "open-preview" | "email" => {
                let target = Path::new(path);
                if !target.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
                    return PluginActionOutcome::Error("Choose a regular file".into());
                }
                let mut cmd = match (action, self.backend.profile()) {
                    ("open-preview", OsProfile::Macos) if preview_app_file(target) => {
                        let mut cmd = Command::new("/usr/bin/open");
                        cmd.args(["-a", "Preview", "--"]);
                        cmd
                    }
                    ("email", profile)
                        if !matches!(profile, OsProfile::Macos | OsProfile::Windows) =>
                    {
                        let mut cmd = Command::new(EMAIL);
                        cmd.arg("--attach");
                        cmd
                    }
                    _ => return PluginActionOutcome::Error("Action unavailable".into()),
                };
                cmd.arg(path);
                repositories::launch(cmd)
            }
            "terminal" | "editor" => {
                let target = Path::new(path);
                let Ok(meta) = target.symlink_metadata() else {
                    return PluginActionOutcome::Error("Path unavailable".into());
                };
                if !meta.is_dir()
                    && (!meta.is_file() || (action == "editor" && !is_text_preview_path(target)))
                {
                    return PluginActionOutcome::Error("Unsupported file type".into());
                }
                let dir = if action == "terminal" && meta.is_file() {
                    target.parent().and_then(Path::to_str).unwrap_or(path)
                } else {
                    path
                };
                self.launchers.open(action, dir)
            }
            "copy-parent" | "copy-stem" | "copy-url" | "copy-link" | "copy-text" => {
                let Some(text) = copy_file_value(Path::new(path), action) else {
                    return PluginActionOutcome::Error(if action == "copy-text" {
                        "Choose a regular UTF-8 text file up to 64 KiB".into()
                    } else {
                        "File information unavailable".into()
                    });
                };
                if cancelled() || self.backend.is_session_locked() {
                    return PluginActionOutcome::Error("Cancelled".into());
                }
                PluginActionOutcome::CopyToClipboard {
                    text,
                    concealed: action == "copy-text",
                    hud: Some("Copied".into()),
                    hide_overlay: true,
                }
            }
            "duplicate" => duplicate_file(Path::new(path)),
            "compress" => compress_to_zip(Path::new(path), cancelled, &|| {
                self.backend.is_session_locked()
            }),
            "trash" => {
                let target = PathBuf::from(path);
                if !is_safe_trash_target(&target) {
                    return PluginActionOutcome::Error("Refusing to trash protected path".into());
                }
                match self.backend.trash_paths(&[target]) {
                    Ok(()) => PluginActionOutcome::Done {
                        hide_overlay: false,
                        hud: Some(if self.backend.profile() == OsProfile::Windows {
                            "Moved to Recycle Bin".into()
                        } else {
                            "Moved to Trash".into()
                        }),
                        toast: None,
                    },
                    Err(e) => PluginActionOutcome::Error(e.to_string()),
                }
            }
            _ => PluginActionOutcome::Error("Unknown file action".into()),
        }
    }
}
