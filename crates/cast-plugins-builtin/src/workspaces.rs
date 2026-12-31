//! Named launch sets and restorable, adapter-specific desktop snapshots.
use super::*;
use cast_platform::{
    OsProfile,
    system::{Runner, check_cancelled},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{ErrorKind, Read, Write},
};

mod desktop;
#[cfg(unix)]
use super::system_runner as native;
#[cfg(test)]
mod tests;
use desktop::{Desktop, Window};

const ID: &str = "builtin.workspaces";
const TITLE: &str = "Workspaces";
const MAX_BYTES: u64 = 128 * 1024;
const INVALID: &str = "Invalid workspace. Check its name, applications, URLs and layout.";

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Workspaces {
        backend,
        directory: dirs::config_dir().map(|p| p.join("aerocast/workspaces")),
        grid: config.aerogrid.clone(),
        client: aerogrid_client(),
        schemes: config.security.allowed_url_schemes.clone(),
    })
}

struct Workspaces {
    backend: Arc<dyn PlatformBackend>,
    directory: Option<PathBuf>,
    grid: cast_config::AeroGridConfig,
    client: Option<PathBuf>,
    schemes: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Workspace {
    apps: Vec<String>,
    urls: Vec<String>,
    desktop: Option<Desktop>,
    windows: Vec<Window>,
}

fn is_windows_reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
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

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name.trim() == name
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " _-".contains(c))
        && !is_windows_reserved(name)
}

fn entry(title: &str, subtitle: &str, actions: &[(&str, &str)]) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec!["desktop".into(), "capture layout".into(), "restore".into()],
        icon: IconSpec::Symbol("layout-grid".into()),
        category: "Command".into(),
        priority: 10,
        actions: actions
            .iter()
            .enumerate()
            .map(|(i, &(id, label))| ActionNode {
                id: ActionId(id.into()),
                title: label.into(),
                shortcut: ["Enter", "Mod+Enter"].get(i).map(|s| (*s).into()),
                destructive: false,
                section: None,
            })
            .collect(),
        payload: BTreeMap::new(),
    }
}

fn root() -> CatalogEntry {
    entry(
        TITLE,
        "Save or restore desktops, applications and URLs",
        &[("search", "Browse Workspaces")],
    )
}

fn resolve<'a>(apps: &'a [InstalledApp], name: &str) -> Option<&'a InstalledApp> {
    if let Some(app) = apps.iter().find(|a| a.app_id == name) {
        return Some(app);
    }
    let match_needle = |needle: &str| {
        let mut matches = apps.iter().filter(|a| {
            a.app_id
                .trim_end_matches(".desktop")
                .eq_ignore_ascii_case(needle)
                || a.name.eq_ignore_ascii_case(needle)
        });
        match (matches.next(), matches.next()) {
            (Some(app), None) => Ok(Some(app)),
            (Some(_), Some(_)) => Err(()),
            (None, _) => Ok(None),
        }
    };
    match match_needle(name) {
        Ok(Some(app)) => Some(app),
        Err(()) => None,
        Ok(None) if name.starts_with("uwp/") || name.to_ascii_lowercase().ends_with(".lnk") => None,
        Ok(None) => {
            let (_, tail) = name.rsplit_once('.')?;
            if tail.is_empty() {
                return None;
            }
            if let Some(app) = apps.iter().find(|a| a.app_id == tail) {
                return Some(app);
            }
            match_needle(tail).ok().flatten()
        }
    }
}

// Match the actual image rather than a shortcut label (e.g. "Code.exe" vs
// "Visual Studio Code"). Ambiguous shortcuts require an explicit launch set.
#[cfg(any(windows, test))]
fn shortcut_index<'a>(
    apps: &'a [InstalledApp],
    identify: impl Fn(&InstalledApp) -> Option<String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<BTreeMap<String, Option<&'a InstalledApp>>, String> {
    let mut shortcuts = BTreeMap::new();
    for app in apps {
        check_cancelled(cancelled)?;
        if let Some(image) = identify(app) {
            shortcuts
                .entry(image)
                .and_modify(|matched| *matched = None)
                .or_insert(Some(app));
        }
    }
    Ok(shortcuts)
}

impl Workspaces {
    fn validate(&self, ws: &Workspace) -> Result<(), String> {
        if ws.apps.len() + ws.urls.len() > 32
            || ws.windows.len() > 32
            || ws
                .apps
                .iter()
                .any(|a| a.trim().is_empty() || a.len() > 256 || a.chars().any(char::is_control))
            || ws.desktop.is_none()
                && (!ws.windows.is_empty() || ws.apps.is_empty() && ws.urls.is_empty())
        {
            return Err(INVALID.into());
        }
        for raw in &ws.urls {
            let url = url::Url::parse(raw).map_err(|_| INVALID)?;
            if raw.len() > 4096
                || !raw.split_once("://").is_some_and(|(scheme, rest)| {
                    scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
                })
                || raw.contains('\\')
                || raw.chars().any(char::is_whitespace)
                || raw.chars().any(char::is_control)
                || !matches!(url.scheme(), "https" | "http")
                || !url.has_host()
                || !url.username().is_empty()
                || url.password().is_some()
                || !self
                    .schemes
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(url.scheme()))
            {
                return Err("Use allowed HTTP(S) URLs without credentials".into());
            }
        }
        if let Some(desktop) = &ws.desktop {
            desktop.validate(&ws.windows)?;
        }
        Ok(())
    }

    fn draft(&self, query: &str) -> Result<(String, Workspace), String> {
        if query.len() > cast_platform::MAX_SEARCH_QUERY_BYTES
            || query.chars().any(char::is_control)
        {
            return Err(INVALID.into());
        }
        let mut fields = query.split('|').map(str::trim);
        let name = fields.next().unwrap_or_default();
        if !valid_name(name) {
            return Err("Use letters, numbers, spaces, hyphens or underscores for the name".into());
        }
        let mut ws = Workspace::default();
        for field in fields {
            if field.contains(':') {
                ws.urls.push(field.into());
            } else {
                ws.apps.push(field.into());
            }
        }
        if query.contains('|') {
            self.validate(&ws)?;
        }
        Ok((name.into(), ws))
    }

    fn path(&self, name: &str) -> Result<PathBuf, String> {
        if !valid_name(name) {
            return Err(INVALID.into());
        }
        Ok(self
            .directory
            .as_ref()
            .ok_or("No configuration directory")?
            .join(format!("{name}.json")))
    }

    fn load(&self, name: &str) -> Result<(Workspace, String), String> {
        let path = self.path(name)?;
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
        {
            return Err(INVALID.into());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
        }
        let file = options.open(&path).map_err(|_| INVALID)?;
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
        {
            return Err(INVALID.into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(INVALID.into());
        }
        let ws = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        self.validate(&ws)?;
        Ok((ws, blake3::hash(&bytes).to_string()))
    }

    fn save(&self, name: &str, ws: &Workspace) -> Result<(), String> {
        self.validate(ws)?;
        let path = self.path(name)?;
        let bytes = serde_json::to_vec_pretty(ws).map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err("Workspace too large".into());
        }
        let parent = path.parent().ok_or(INVALID)?;
        let mut dir_builder = fs::DirBuilder::new();
        dir_builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir_builder.mode(0o700);
        }
        dir_builder.create(parent).map_err(|e| e.to_string())?;
        let mut rand = [0u8; 8];
        getrandom::fill(&mut rand).map_err(|e| format!("Cannot create workspace: {e}"))?;
        let mut suffix = String::with_capacity(16);
        for b in rand {
            let _ = write!(&mut suffix, "{b:02x}");
        }
        let tmp = parent.join(format!(".{name}.{suffix}.tmp"));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&tmp)
            .map_err(|e| format!("Cannot create workspace: {e}"))?;
        if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        drop(file);
        match fs::hard_link(&tmp, &path) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
                Ok(())
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Unsupported
                        | ErrorKind::CrossesDevices
                        | ErrorKind::PermissionDenied
                ) =>
            {
                let mut dst_opts = fs::OpenOptions::new();
                dst_opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    dst_opts.mode(0o600);
                }
                let res = dst_opts
                    .open(&path)
                    .and_then(|mut f| f.write_all(&bytes).and_then(|_| f.sync_all()));
                let _ = fs::remove_file(&tmp);
                if let Err(err) = res {
                    if err.kind() != ErrorKind::AlreadyExists {
                        let _ = fs::remove_file(&path);
                    }
                    return Err(format!("Cannot create workspace: {err}"));
                }
                Ok(())
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(format!("Cannot create workspace: {e}"))
            }
        }
    }

    fn run(
        &self,
        action: &str,
        payload: &BTreeMap<String, String>,
        runner: &dyn Runner,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        check_cancelled(cancelled)?;
        if matches!(action, "capture" | "save") {
            let (name, mut ws) = self.draft(payload.get("query").ok_or(INVALID)?)?;
            if action == "capture" {
                let (desktop, windows) = self.capture(runner, cancelled)?;
                ws.desktop = Some(desktop);
                ws.windows = windows;
            }
            let apps = if ws.apps.is_empty() && ws.windows.is_empty() {
                vec![]
            } else {
                self.backend.discover_apps().map_err(|e| e.to_string())?
            };
            for app in &mut ws.apps {
                *app = resolve(&apps, app)
                    .ok_or("Application not found or ambiguous; use its installed ID")?
                    .app_id
                    .clone();
            }
            let mut seen = HashSet::new();
            ws.apps.retain(|id| seen.insert(id.clone()));
            #[cfg(windows)]
            let shortcuts =
                if matches!(ws.desktop, Some(Desktop::Windows)) && !ws.windows.is_empty() {
                    Some(shortcut_index(&apps, desktop::shortcut_id, cancelled)?)
                } else {
                    None
                };
            for window in &ws.windows {
                if ws.apps.len() + ws.urls.len() >= 32 {
                    break;
                }
                let app = match &ws.desktop {
                    #[cfg(windows)]
                    Some(Desktop::Windows) => shortcuts
                        .as_ref()
                        .and_then(|index| index.get(window.application()).copied().flatten()),
                    _ => resolve(&apps, window.application()),
                };
                if let Some(app) = app
                    && seen.insert(app.app_id.clone())
                {
                    ws.apps.push(app.app_id.clone());
                }
            }
            check_cancelled(cancelled)?;
            self.save(&name, &ws)?;
            return Ok(format!(
                "Saved {name} · {} windows, {} apps, {} URLs",
                ws.windows.len(),
                ws.apps.len(),
                ws.urls.len()
            ));
        }
        let name = payload.get("name").ok_or(INVALID)?;
        let (ws, digest) = self.load(name)?;
        if payload.get("digest") != Some(&digest) {
            return Err("Workspace changed. Refresh and try again.".into());
        }
        if action == "switch" {
            self.switch(runner, ws.desktop.as_ref().ok_or(INVALID)?)?;
            return Ok(format!("Switched to {name}"));
        }
        if action == "focus" && matches!(ws.desktop, Some(Desktop::Windows)) {
            let live = self.windows(runner, &Desktop::Windows, cancelled)?;
            let pairs = desktop::matches(&ws.windows, &live);
            let target = desktop::focus_target(&ws.windows, &pairs)
                .ok_or("No matching window on this Windows desktop")?;
            check_cancelled(cancelled)?;
            desktop::focus(target)?;
            return Ok(format!("Focused {name}"));
        }
        if !matches!(action, "restore" | "launch") {
            return Err(INVALID.into());
        }
        let apps = if ws.apps.is_empty() {
            vec![]
        } else {
            self.backend.discover_apps().map_err(|e| e.to_string())?
        };
        let targets = ws
            .apps
            .iter()
            .map(|id| resolve(&apps, id).ok_or("Application missing or ambiguous"))
            .collect::<Result<Vec<_>, _>>()?;
        let desktop = ws.desktop.as_ref().filter(|_| action == "restore");
        let mut live = Vec::new();
        if let Some(d) = desktop {
            if !matches!(d, Desktop::Windows) {
                self.switch(runner, d)?;
            }
            live = self.windows(runner, d, cancelled)?;
        }
        let mut launched = false;
        for app in targets {
            let running = match desktop {
                #[cfg(windows)]
                Some(Desktop::Windows) => desktop::shortcut_id(app)
                    .is_some_and(|image| live.iter().any(|w| w.application() == image)),
                _ => live
                    .iter()
                    .any(|w| resolve(&apps, w.application()) == Some(app)),
            };
            if running {
                continue;
            }
            check_cancelled(cancelled)?;
            self.backend.launch_app(app).map_err(|e| e.to_string())?;
            launched = true;
        }
        for url in &ws.urls {
            check_cancelled(cancelled)?;
            self.backend
                .open_url_or_path(url)
                .map_err(|e| e.to_string())?;
        }
        if let Some(d) = desktop
            && !ws.windows.is_empty()
        {
            if launched {
                for _ in 0..8 {
                    check_cancelled(cancelled)?;
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    live = self.windows(runner, d, cancelled)?;
                    if desktop::matches(&ws.windows, &live).len() == ws.windows.len() {
                        break;
                    }
                }
            }
            let pairs = desktop::matches(&ws.windows, &live);
            for (saved, current) in &pairs {
                check_cancelled(cancelled)?;
                self.place(runner, saved, current)?;
            }
            let mut focus_status = "";
            if let Some(target) = desktop::focus_target(&ws.windows, &pairs) {
                check_cancelled(cancelled)?;
                if desktop::focus(target).is_err() {
                    focus_status = " · focus unavailable";
                }
            }
            return Ok(format!(
                "{name} · applied {}/{} window layouts{focus_status}",
                pairs.len(),
                ws.windows.len()
            ));
        }
        Ok(format!("Opened {name}"))
    }
}

impl BuiltinPlugin for Workspaces {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            TITLE,
            "Save and restore named desktops",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: root().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }
    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![root()]
    }
    fn search_on_empty(&self) -> bool {
        true
    }
    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.workspaces:search" && action == "search")
            .then_some("Find or capture a desktop, or enter Name | App | https://…")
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
        let query = query.trim();
        let dir = self
            .directory
            .as_ref()
            .ok_or("No configuration directory")?;
        let mut rows = vec![];
        let mut existing = HashSet::new();
        let filter = query.to_lowercase();
        match fs::read_dir(dir) {
            Ok(files) => {
                for file in files.take(1024).flatten() {
                    if cancelled() {
                        return Ok(vec![]);
                    }
                    let path = file.path();
                    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if path.extension().is_none_or(|ext| ext != "json") || !valid_name(name) {
                        continue;
                    }
                    let lower = name.to_lowercase();
                    existing.insert(lower.clone());
                    if !lower.contains(&filter) {
                        continue;
                    }
                    let Ok((ws, digest)) = self.load(name) else {
                        if lower == filter {
                            return Err(INVALID.into());
                        }
                        continue;
                    };
                    let mut actions = vec![];
                    if let Some(desktop) = &ws.desktop {
                        actions.push(("restore", "Restore Desktop"));
                        if matches!(desktop, Desktop::Windows) {
                            if !ws.windows.is_empty() {
                                actions.push(("focus", "Focus Workspace Window"));
                            }
                        } else {
                            actions.push(("switch", "Switch Desktop Only"));
                        }
                    }
                    if !ws.apps.is_empty() || !ws.urls.is_empty() {
                        actions.push(("launch", "Open Apps and URLs Only"));
                    }
                    let mut row = entry(
                        name,
                        &format!(
                            "{} windows · {} apps · {} URLs",
                            ws.windows.len(),
                            ws.apps.len(),
                            ws.urls.len()
                        ),
                        &actions,
                    );
                    row.payload =
                        BTreeMap::from([("name".into(), name.into()), ("digest".into(), digest)]);
                    rows.push(row);
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
        rows.sort_by_key(|r| (r.title.to_lowercase() != filter, r.title.to_lowercase()));
        if !query.is_empty() {
            match self.draft(query) {
                Ok((name, _)) => {
                    if !existing.contains(&name.to_lowercase()) {
                        let mut actions = vec![("capture", "Capture Current Desktop")];
                        if query.contains('|') {
                            actions.insert(0, ("save", "Save Apps and URLs"));
                        }
                        let mut row = entry(
                            &format!("{}: {name}", actions[0].1),
                            "Create a new workspace",
                            &actions,
                        );
                        row.payload.insert("query".into(), query.into());
                        rows.push(row);
                    }
                }
                Err(e) if rows.is_empty() || query.contains('|') => return Err(e),
                Err(_) => (),
            }
        }
        rows.truncate(limit);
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
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if key.as_str() != "builtin.workspaces:search" || cancelled() {
            return PluginActionOutcome::Error(INVALID.into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        #[cfg(unix)]
        let runner = native::Native(cancelled);
        #[cfg(not(unix))]
        let runner = desktop::Unsupported;
        match self.run(action, payload, &runner, cancelled) {
            Ok(msg) => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some(msg),
                toast: None,
            },
            Err(e) => PluginActionOutcome::Error(e),
        }
    }
}
