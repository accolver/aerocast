//! Local working trees, discovered only while the repository view is open.
use super::*;
use cast_platform::{MAX_SEARCH_QUERY_BYTES, valid_file_search_path};
use std::collections::{BTreeSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path};
use std::process::Stdio;
use std::time::{Duration, Instant};

const ID: &str = "builtin.repositories";
const TITLE: &str = "Search Git Repositories";
const DEFAULT_ROOTS: &str = "~/Projects,~/Developer,~/Code,~/src,~/repos,~/work";
const MAX_DIRS: usize = 4096;
const MAX_ENTRIES: usize = 32_768;

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let prefs = config.plugin_overrides.get(ID).map(|p| &p.preferences);
    let get = |name: &str| prefs?.get(name).map(String::as_str);
    let home = dirs::home_dir();
    let roots = get("roots")
        .unwrap_or(DEFAULT_ROOTS)
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter_map(|s| match s.strip_prefix("~/") {
            Some(rel) if !rel.starts_with('/') => Some(home.as_ref()?.join(rel)),
            _ => Some(PathBuf::from(s)),
        })
        .filter(|p| p.to_str().is_some_and(valid_file_search_path))
        .take(32)
        .collect();
    Box::new(Repositories {
        roots,
        depth: get("max-depth")
            .and_then(|s| s.parse().ok())
            .unwrap_or(3usize)
            .min(8),
        launchers: Launchers::new(config),
        backend,
    })
}

struct Repositories {
    roots: Vec<PathBuf>,
    depth: usize,
    launchers: Launchers,
    backend: Arc<dyn PlatformBackend>,
}

pub(super) struct Launchers {
    editor: String,
    terminal: Option<String>,
}

const WINDOWS_TERMINAL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

fn default_editor() -> String {
    #[cfg(windows)]
    {
        // VS Code's PATH entry is typically a batch file. Prefer the actual
        // executable so shell metacharacters in a project path remain literal.
        let local = dirs::data_local_dir().map(|p| p.join(r"Programs\Microsoft VS Code\Code.exe"));
        for path in local.into_iter().chain([PathBuf::from(
            r"C:\Program Files\Microsoft VS Code\Code.exe",
        )]) {
            if path.is_file() {
                return path.display().to_string();
            }
        }
    }
    "code".into()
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
        subtitle: Some("Open a local project".into()),
        keywords: vec!["repo".into(), "project".into(), "git".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("git-branch".into()),
        actions: vec![action("search", TITLE, Some("Enter"))],
        payload: BTreeMap::new(),
    }
}

fn row(path: String) -> CatalogEntry {
    CatalogEntry {
        title: Path::new(&path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&path)
            .into(),
        subtitle: Some(path.clone()),
        icon: IconSpec::FilePath {
            path: path.clone(),
            is_dir: true,
        },
        payload: BTreeMap::from([("path".into(), path)]),
        actions: vec![
            action("editor", "Open in Editor", Some("Enter")),
            action("terminal", "Open in Terminal", Some("Mod+Enter")),
            action("open", "Open in File Manager", None),
            action("copy_path", "Copy Path", None),
            action("open-origin", "Open Origin in Browser", None),
            action("copy-origin", "Copy Origin Web URL", None),
            action("copy-branch", "Copy Current Branch", None),
            action("copy-status", "Copy Git Status Command", None),
            action("copy-log", "Copy Git Log Command", None),
            action("copy-diff", "Copy Git Diff Summary Command", None),
        ],
        ..command()
    }
}

fn repository(dir: &Path) -> bool {
    // Worktrees and submodules use a regular .git file. Never follow its contents.
    dir.join(".git")
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() || m.is_file())
}

fn included(name: &str) -> bool {
    !name.starts_with('.')
        && !matches!(
            name,
            "node_modules" | "target" | "vendor" | "build" | "dist"
        )
}

impl Repositories {
    fn roots(&self, stop: impl Fn() -> bool) -> impl Iterator<Item = PathBuf> {
        self.roots
            .iter()
            .take_while(move |_| !stop())
            .filter_map(|p| p.canonicalize().ok())
            .filter(|p| p.parent().is_some() && p.to_str().is_some_and(valid_file_search_path))
    }

    fn allowed(&self, path: &Path, cancelled: &dyn Fn() -> bool) -> bool {
        path.canonicalize().is_ok_and(|p| p == path)
            && self.roots(cancelled).any(|root| {
                path.strip_prefix(root).is_ok_and(|rel| {
                    rel.components().count() <= self.depth
                        && rel.iter().all(|s| s.to_str().is_some_and(included))
                })
            })
            && repository(path)
    }
}

impl Launchers {
    pub(super) fn new(config: &AeroCastConfig) -> Self {
        let prefs = config.plugin_overrides.get(ID).map(|p| &p.preferences);
        let get = |name: &str| prefs?.get(name).map(String::as_str);
        Self {
            editor: get("editor")
                .map(str::to_owned)
                .unwrap_or_else(default_editor),
            terminal: get("terminal").map(str::to_owned),
        }
    }

    pub(super) fn programs(&self) -> [String; 2] {
        let terminal = if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else if cfg!(windows) {
            WINDOWS_TERMINAL
        } else {
            "x-terminal-emulator"
        };
        [
            self.editor.clone(),
            self.terminal.as_deref().unwrap_or(terminal).into(),
        ]
    }

    pub(super) fn open(&self, action: &str, path: &str) -> PluginActionOutcome {
        launch(self.launcher(action, path))
    }

    fn launcher(&self, action: &str, path: &str) -> Command {
        #[cfg(windows)]
        let path = local_display_path(path);
        if action == "editor" {
            let mut cmd = Command::new(&self.editor);
            cmd.arg(path);
            return cmd;
        }
        if cfg!(target_os = "macos") && self.terminal.is_none() {
            let mut cmd = Command::new("/usr/bin/open");
            cmd.args(["-a", "Terminal", "--", path]);
            return cmd;
        }
        if cfg!(windows) && self.terminal.is_none() {
            let mut cmd = Command::new(WINDOWS_TERMINAL);
            cmd.args(["-NoLogo", "-NoProfile"]).current_dir(path);
            return cmd;
        }
        let mut cmd = Command::new(self.terminal.as_deref().unwrap_or("x-terminal-emulator"));
        cmd.current_dir(path);
        cmd
    }
}

impl BuiltinPlugin for Repositories {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            TITLE,
            "Browse local Git working trees",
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
        manifest
            .capabilities
            .exec_binaries
            .extend(self.launchers.programs());
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![command()]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.repositories:search" && action == "search")
            .then_some("Search repositories by name or path…")
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        if query.len() > MAX_SEARCH_QUERY_BYTES || query.chars().any(char::is_control) {
            return Err("Enter a shorter name or path without control characters".into());
        }
        let query = query.trim().to_lowercase();
        #[cfg(windows)]
        let query = query.replace('/', "\\");
        let deadline = Instant::now() + Duration::from_millis(400);
        let mut queue = VecDeque::new();
        let mut seen = BTreeSet::new();
        let mut hits = BTreeSet::new();
        let mut remaining = MAX_ENTRIES;
        for root in self.roots(|| cancelled() || Instant::now() >= deadline) {
            if cancelled() {
                return Ok(vec![]);
            }
            if seen.insert(root.clone()) {
                queue.push_back((root, 0));
            }
        }
        while let Some((dir, depth)) = queue.pop_front() {
            if cancelled() {
                return Ok(vec![]);
            }
            if Instant::now() >= deadline {
                break;
            }
            if repository(&dir) {
                let path = dir.to_string_lossy();
                let name = dir
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                let rank = if name == query {
                    0
                } else if name.starts_with(&query) {
                    1
                } else if name.contains(&query) {
                    2
                } else if path.to_lowercase().contains(&query) {
                    3
                } else {
                    continue;
                };
                hits.insert((rank, name, path.into_owned()));
                if hits.len() > limit.min(100) {
                    hits.pop_last();
                }
                continue;
            }
            if depth >= self.depth || remaining == 0 || seen.len() >= MAX_DIRS {
                continue;
            }
            let Ok(entries) = dir.read_dir() else {
                continue;
            };
            for entry in entries.take(remaining) {
                remaining -= 1;
                if cancelled() {
                    return Ok(vec![]);
                }
                if Instant::now() >= deadline || seen.len() >= MAX_DIRS {
                    break;
                }
                let Ok(entry) = entry else { continue };
                if !entry.file_name().to_str().is_some_and(included)
                    || !entry.file_type().is_ok_and(|t| t.is_dir())
                {
                    continue;
                }
                let path = entry.path();
                if path.to_str().is_some_and(valid_file_search_path) && seen.insert(path.clone()) {
                    queue.push_back((path, depth + 1));
                }
            }
        }
        Ok(hits.into_iter().map(|(_, _, path)| row(path)).collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, None, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled()
            || self.backend.is_session_locked()
            || key.as_str() != "builtin.repositories:search"
        {
            return PluginActionOutcome::Error("Repository action unavailable".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        let Some(path) = payload
            .get("path")
            .filter(|s| valid_file_search_path(s) && self.allowed(Path::new(s), cancelled))
        else {
            return PluginActionOutcome::Error("Repository no longer available".into());
        };
        if cancelled() || self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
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
            "editor" | "terminal" => self.launchers.open(action, path),
            "copy-status" | "copy-log" | "copy-diff" => {
                let args = match action {
                    "copy-status" => "status --short --branch",
                    "copy-log" => "log --oneline -10",
                    _ => "diff --stat",
                };
                #[cfg(windows)]
                let escaped = local_display_path(path).replace('\'', "''");
                #[cfg(not(windows))]
                let escaped = path.replace('\'', "'\\''");
                copied(format!("git -C '{escaped}' {args}"), "Git command")
            }
            "copy-branch" => match git_file(Path::new(path), "HEAD")
                .as_deref()
                .and_then(|s| s.trim_end().strip_prefix("ref: refs/heads/"))
                .filter(|s| {
                    !s.is_empty() && !s.chars().any(|c| c.is_control() || c.is_whitespace())
                }) {
                Some(branch) => copied(branch.into(), "Branch"),
                None => PluginActionOutcome::Error("No local branch found in .git/HEAD".into()),
            },
            "open-origin" | "copy-origin" => {
                let Some(target) = git_file(Path::new(path), "config").and_then(|s| origin_url(&s))
                else {
                    return PluginActionOutcome::Error(
                        "No supported HTTPS or SSH origin found".into(),
                    );
                };
                if action == "open-origin" {
                    PluginActionOutcome::OpenTarget {
                        target,
                        hide_overlay: true,
                    }
                } else {
                    copied(target, "Origin URL")
                }
            }
            _ => PluginActionOutcome::Error("Unknown repository action".into()),
        }
    }
}

fn copied(text: String, label: &str) -> PluginActionOutcome {
    PluginActionOutcome::CopyToClipboard {
        text,
        concealed: false,
        hud: Some(format!("{label} copied")),
        hide_overlay: true,
    }
}

// Never dereference a worktree pointer, follow an include, or run Git against
// repository-controlled configuration just to inspect the current checkout.
#[cfg(unix)]
fn git_file(repo: &Path, name: &str) -> Option<String> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::io::Read;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let dir = open(repo.join(".git"), flags | OFlags::DIRECTORY, Mode::empty()).ok()?;
    let file = std::fs::File::from(openat(dir, name, flags, Mode::empty()).ok()?);
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text).ok()?;
    (text.len() <= 65536).then_some(text)
}

#[cfg(windows)]
fn local_display_path(path: &str) -> &str {
    path.strip_prefix(r"\\?\")
        .filter(|p| matches!(p.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]))
        .unwrap_or(path)
}

#[cfg(windows)]
fn git_file(repo: &Path, name: &str) -> Option<String> {
    use std::io::Read;
    if !matches!(name, "HEAD" | "config") {
        return None;
    }
    let dir = repo.join(".git");
    let _pinned = win_files::pin_directory(&dir).ok()?;
    let file = win_files::read_file(&dir.join(name)).ok()?;
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text).ok()?;
    (text.len() <= 65536).then_some(text)
}

#[cfg(not(any(unix, windows)))]
fn git_file(_: &Path, _: &str) -> Option<String> {
    None
}

fn origin_url(config: &str) -> Option<String> {
    let mut origin = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            origin = line == "[remote \"origin\"]";
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !origin || !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let value = value.trim();
        let remote = if let Some(s) = value.strip_prefix("git@") {
            let (host, path) = s.split_once(':')?;
            format!("{host}/{path}")
        } else {
            value
                .strip_prefix("https://")
                .or_else(|| value.strip_prefix("ssh://git@"))?
                .to_owned()
        };
        let (host, path) = remote.split_once('/')?;
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        if !host.contains('.')
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || !path.contains('/')
            || path.split('/').any(|part| {
                matches!(part, "" | "." | "..")
                    || !part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
        {
            return None;
        }
        let url = url::Url::parse(&format!("https://{host}/{path}")).ok()?;
        return Some(url.to_string());
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn resolve_program(program: &str, safe_path: &OsStr) -> Result<PathBuf, String> {
    if program.is_empty() {
        return Err("Use an executable name or absolute path".into());
    }
    let path = Path::new(program);
    #[cfg(windows)]
    if path
        .extension()
        .is_some_and(|ext| !ext.eq_ignore_ascii_case("exe"))
    {
        return Err("Choose an .exe program rather than a shell script".into());
    }
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let mut components = path.components();
    let single_normal =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    if program.contains(['/', '\\']) || !single_normal {
        return Err("Use an executable name or absolute path".into());
    }
    for dir in std::env::split_paths(safe_path).filter(|p| p.is_absolute()) {
        let candidate = dir.join(program);
        #[cfg(windows)]
        let candidate = if path.extension().is_none() {
            candidate.with_extension("exe")
        } else {
            candidate
        };
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(format!(
        "Could not launch {program}: executable not found in PATH"
    ))
}

pub(super) fn launch(cmd: Command) -> PluginActionOutcome {
    // A terminal may stay alive for hours. Bound outstanding waiters and keep
    // the action worker free after handoff.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
    let Ok(slot) = SLOTS.try_acquire() else {
        return PluginActionOutcome::Error("Too many running launchers".into());
    };
    let program = cmd.get_program().to_string_lossy().into_owned();
    // Never resolve a launcher relative to a repository's working directory.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path).filter(|p| p.is_absolute());
    let safe_path = std::env::join_paths(dirs).unwrap_or_default();
    let safe_path = if safe_path.is_empty() && cfg!(unix) {
        OsString::from("/usr/bin:/bin")
    } else {
        safe_path
    };
    let resolved = match resolve_program(&program, &safe_path) {
        Ok(path) => path,
        Err(msg) => return PluginActionOutcome::Error(msg),
    };
    let mut spawn_cmd = Command::new(&resolved);
    spawn_cmd.args(cmd.get_args());
    if let Some(dir) = cmd.get_current_dir() {
        spawn_cmd.current_dir(dir);
    }
    let interactive = cfg!(windows) && program == WINDOWS_TERMINAL;
    if interactive {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            spawn_cmd.creation_flags(0x10); // CREATE_NEW_CONSOLE
        }
    } else {
        spawn_cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    match spawn_cmd.env("PATH", safe_path).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _slot = slot;
                let _ = child.wait();
            });
            PluginActionOutcome::Done {
                hide_overlay: true,
                hud: None,
                toast: None,
            }
        }
        Err(e) => PluginActionOutcome::Error(format!("Could not launch {program}: {e}")),
    }
}

#[cfg(test)]
mod tests;
