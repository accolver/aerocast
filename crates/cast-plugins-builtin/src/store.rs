//! Script Command and Extension catalog.
//! Script Commands run only via `builtin.scripts`; Extensions install into
//! `~/.config/aerocast/plugins/<id>` and load via `cast-ext-host`.
use super::*;
use std::path::{Component, Path};
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(unix)]
mod files;
#[cfg(all(test, unix))]
mod tests;
#[cfg(any(windows, test))]
mod windows;
#[cfg(windows)]
pub(super) use windows::check_managed_script;

const ID: &str = "builtin.store";
const TITLE: &str = "Extension Store";
const EXAMPLES: &[u8] = include_bytes!("../../../examples/store/catalog.json");
const MAX_SCRIPT: usize = 32 * 1024;
const MAX_EXT_FILES: usize = 32;
const MAX_EXT_BYTES: usize = 256 * 1024;
type Payload = BTreeMap<String, String>;

pub(super) fn plugin(
    config: &AeroCastConfig,
    _backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    #[cfg(target_os = "macos")]
    let database = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library/Application Support/io.aerocast/store.db");
    #[cfg(not(target_os = "macos"))]
    let database = dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("aerocast/store.db");
    plugin_with_database(config, database)
}

fn plugin_with_database(config: &AeroCastConfig, database: PathBuf) -> Box<dyn BuiltinPlugin> {
    let prefs = config.plugin_overrides.get(ID).map(|p| &p.preferences);
    #[cfg(not(unix))]
    let _ = database;
    #[cfg(unix)]
    let extensions_root = config
        .extensions
        .directories
        .first()
        .map(|s| expand_tilde(s))
        .or_else(|| dirs::config_dir().map(|dir| dir.join("aerocast/plugins")));
    Box::new(Store {
        #[cfg(unix)]
        database,
        root: config
            .scripts
            .directories
            .first()
            .map(|s| scripts::expand_path(s)),
        #[cfg(unix)]
        extensions_root,
        enabled: config.is_plugin_enabled(scripts::ID),
        catalog: prefs.and_then(|p| p.get("catalog")).cloned(),
        pin: prefs.and_then(|p| p.get("blake3")).cloned(),
        #[cfg(unix)]
        remote: OnceLock::new(),
        review: Mutex::default(),
        session_gen: AtomicU64::new(0),
    })
}

#[cfg_attr(test, derive(Default))]
struct Store {
    #[cfg(unix)]
    database: PathBuf,
    root: Option<PathBuf>,
    #[cfg(unix)]
    extensions_root: Option<PathBuf>,
    enabled: bool,
    catalog: Option<String>,
    pin: Option<String>,
    #[cfg(unix)]
    remote: OnceLock<Vec<u8>>,
    review: Mutex<Option<(Instant, Payload)>>,
    session_gen: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum PackageKind {
    #[default]
    Script,
    Extension,
}

impl PackageKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Extension => "extension",
        }
    }

    fn from_str(raw: &str) -> Option<Self> {
        match raw {
            "script" => Some(Self::Script),
            "extension" => Some(Self::Extension),
            _ => None,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    id: String,
    version: u32,
    blake3: String,
    #[serde(default)]
    kind: PackageKind,
    #[serde(default)]
    source: String,
    #[serde(default)]
    files: BTreeMap<String, String>,
}

fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn has_forbidden_bidi_or_control(s: &str, allow_whitespace_controls: bool) -> bool {
    s.chars().any(|c| {
        let forbidden_ctrl = if allow_whitespace_controls {
            c.is_control() && !matches!(c, '\n' | '\r' | '\t')
        } else {
            c.is_control()
        };
        forbidden_ctrl
            || matches!(
                c,
                '\u{061c}'
                    | '\u{200b}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{feff}'
            )
    })
}

fn valid_relative_file_path(rel: &str) -> Result<(), String> {
    if rel.is_empty()
        || rel.len() > 256
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.starts_with('-')
        || rel.contains('\\')
        || rel.contains(':')
        || has_forbidden_bidi_or_control(rel, false)
    {
        return Err(format!("Invalid extension file path: {rel}"));
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return Err(format!("Extension file path must be relative: {rel}"));
    }
    let mut segment_count = 0usize;
    for raw_seg in rel.split('/') {
        if raw_seg.is_empty()
            || raw_seg == "."
            || raw_seg == ".."
            || raw_seg.starts_with('.')
            || raw_seg.starts_with('-')
        {
            return Err(format!("Unsafe extension file path segment: {rel}"));
        }
        segment_count += 1;
        if segment_count > 8 {
            return Err(format!("Extension file path nested too deeply: {rel}"));
        }
    }
    let mut comp_count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(_) => comp_count += 1,
            _ => return Err(format!("Unsafe extension file path: {rel}")),
        }
    }
    if comp_count == 0 || comp_count != segment_count {
        return Err(format!("Invalid extension file path: {rel}"));
    }
    Ok(())
}

pub(super) fn extension_digest(files: &BTreeMap<String, String>) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"aerocast-store-extension-v1\0");
    hasher.update(&(files.len() as u64).to_le_bytes());
    for (path, content) in files {
        hasher.update(&(path.len() as u64).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update(&(content.len() as u64).to_le_bytes());
        hasher.update(content.as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

fn format_capabilities(caps: &CapabilitySet) -> String {
    if caps.is_empty() {
        return "None (default-deny)".into();
    }
    let mut lines = Vec::new();
    if !caps.network_domains.is_empty() {
        lines.push(format!(
            "Network domains: {}",
            caps.network_domains.join(", ")
        ));
    }
    if !caps.filesystem_read.is_empty() {
        lines.push(format!(
            "Filesystem read: {}",
            caps.filesystem_read.join(", ")
        ));
    }
    if !caps.filesystem_write.is_empty() {
        lines.push(format!(
            "Filesystem write: {}",
            caps.filesystem_write.join(", ")
        ));
    }
    if caps.clipboard_read {
        lines.push("Clipboard read: yes".into());
    }
    if caps.clipboard_write {
        lines.push("Clipboard write: yes".into());
    }
    if caps.clipboard_paste {
        lines.push("Clipboard paste: yes".into());
    }
    if !caps.exec_binaries.is_empty() {
        lines.push(format!("Exec binaries: {}", caps.exec_binaries.join(", ")));
    }
    if !caps.oauth_hosts.is_empty() {
        lines.push(format!("OAuth hosts: {}", caps.oauth_hosts.join(", ")));
    }
    if !caps.cross_plugin.is_empty() {
        lines.push(format!("Cross-plugin: {}", caps.cross_plugin.join(", ")));
    }
    lines
        .iter()
        .map(|line| format!("- {}", review_text(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn review_text(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            if "\\`*_{}[]<>#!|~&".contains(ch) {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

fn review_code(source: &str) -> String {
    // Use a longer fence than any run in the untrusted source.
    let longest = source
        .split(|ch| ch != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{source}\n{fence}")
}

impl Package {
    fn manageable(&self) -> bool {
        #[cfg(windows)]
        return windows::python_source(self);
        #[cfg(not(windows))]
        true
    }

    fn extension_manifest(&self) -> Result<PluginManifest, String> {
        let manifest = if let Some(toml_src) = self.files.get("plugin.toml") {
            PluginManifest::from_toml_str(toml_src)
                .map_err(|e| format!("Invalid plugin.toml for {}: {e}", self.id))?
        } else if let Some(pkg_src) = self.files.get("package.json") {
            PluginManifest::from_raycast_package_json(pkg_src)
                .map_err(|e| format!("Invalid package.json for {}: {e}", self.id))?
        } else {
            return Err(format!(
                "Extension {} must contain plugin.toml or package.json",
                self.id
            ));
        };
        manifest
            .validate_external()
            .map_err(|e| format!("External manifest rejected for {}: {e}", self.id))?;
        if manifest.id.as_str() != format!("ext.{}", self.id) {
            return Err(format!("Expected manifest ID ext.{}", self.id));
        }
        if manifest.name.trim().is_empty()
            || manifest.name.len() > 128
            || has_forbidden_bidi_or_control(&manifest.name, false)
        {
            return Err(format!("Invalid extension name for {}", self.id));
        }
        Ok(manifest)
    }

    fn validate_extension(&self) -> Result<PluginManifest, String> {
        if !valid_id(&self.id) || self.version == 0 || !self.source.is_empty() {
            return Err("Invalid extension ID, version, or unexpected script source".into());
        }
        if self.files.is_empty() || self.files.len() > MAX_EXT_FILES {
            return Err(format!(
                "Extension {} must include 1–{MAX_EXT_FILES} files",
                self.id
            ));
        }
        let mut total_bytes = 0usize;
        let paths: Vec<&String> = self.files.keys().collect();
        for (path, content) in &self.files {
            valid_relative_file_path(path)?;
            if has_forbidden_bidi_or_control(content, true) {
                return Err(format!(
                    "Extension {} file '{path}' contains forbidden control or bidi characters",
                    self.id
                ));
            }
            total_bytes = total_bytes
                .checked_add(content.len())
                .ok_or_else(|| "Extension size overflow".to_string())?;
            if total_bytes > MAX_EXT_BYTES {
                return Err(format!(
                    "Extension {} exceeds {} KiB limit",
                    self.id,
                    MAX_EXT_BYTES / 1024
                ));
            }
        }
        // Reject file/directory path collisions (e.g. both "src" and "src/index.ts").
        for (i, a) in paths.iter().enumerate() {
            let prefix = format!("{a}/");
            if paths[i + 1..].iter().any(|b| b.starts_with(&prefix)) {
                return Err(format!(
                    "Conflicting file and directory path '{a}' in extension {}",
                    self.id
                ));
            }
        }
        if extension_digest(&self.files) != self.blake3 {
            return Err(format!("BLAKE3 mismatch for {}", self.id));
        }
        self.extension_manifest()
    }

    fn title(&self) -> Result<String, String> {
        match self.kind {
            PackageKind::Extension => Ok(self.validate_extension()?.name),
            PackageKind::Script => {
                if !self.files.is_empty() {
                    return Err("Script packages cannot include extension files".into());
                }
                if !valid_id(&self.id)
                    || self.version == 0
                    || self.source.len() > MAX_SCRIPT
                    || !self.source.starts_with("#!/")
                    || !self.source.ends_with('\n')
                    || self.source.chars().any(|c| {
                        (c.is_control() && !matches!(c, '\n' | '\t'))
                            || matches!(
                                c,
                                '\u{061c}'
                                    | '\u{200b}'..='\u{200f}'
                                    | '\u{2028}'..='\u{202e}'
                                    | '\u{2066}'..='\u{2069}'
                                    | '\u{feff}'
                            )
                    })
                {
                    return Err("Invalid store ID, version or script source".into());
                }
                if digest(self.source.as_bytes()) != self.blake3 {
                    return Err(format!("BLAKE3 mismatch for {}", self.id));
                }
                let meta = parse_script_header(&self.source)
                    .map_err(|_| format!("Invalid Script Command: {}", self.id))?;
                if parse_script_header(&self.stamped()).as_ref().ok() != Some(&meta) {
                    return Err(format!("Cannot stamp Script Command: {}", self.id));
                }
                if !meta.needs_confirmation
                    || meta.mode == ScriptMode::Inline
                    || meta.title.len() > 128
                {
                    return Err(format!(
                        "{} requires a short title, manual mode and @raycast.needsConfirmation true",
                        self.id
                    ));
                }
                Ok(meta.title)
            }
        }
    }

    fn stamped(&self) -> String {
        format!(
            "{}# AeroCast Store {} {} {}\n",
            self.source, self.id, self.version, self.blake3
        )
    }

    fn selection_digest(&self) -> String {
        match self.kind {
            PackageKind::Script => digest(self.stamped().as_bytes()),
            PackageKind::Extension => {
                let mut h = blake3::Hasher::new();
                h.update(b"ext-selection-v1\0");
                h.update(self.id.as_bytes());
                h.update(b"\0");
                h.update(&self.version.to_le_bytes());
                h.update(self.blake3.as_bytes());
                h.finalize().to_hex().to_string()
            }
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn parse_installed(id: &str, bytes: Vec<u8>) -> Result<Package, String> {
    let conflict = "Modified or unmanaged script";
    let text = String::from_utf8(bytes).map_err(|_| conflict)?;
    let (source, stamp) = text.rsplit_once("\n# AeroCast Store ").ok_or(conflict)?;
    let mut fields = stamp.split_whitespace();
    if fields.next() != Some(id) {
        return Err(conflict.into());
    }
    let package = Package {
        id: id.into(),
        version: fields.next().and_then(|s| s.parse().ok()).ok_or(conflict)?,
        blake3: fields.next().ok_or(conflict)?.into(),
        kind: PackageKind::Script,
        source: format!("{source}\n"),
        files: BTreeMap::new(),
    };
    package.title()?;
    if !package.manageable() || package.stamped() != text {
        return Err(conflict.into());
    }
    Ok(package)
}

fn row(
    title: String,
    subtitle: String,
    action: &str,
    label: &str,
    payload: Payload,
) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "browse"),
        title,
        subtitle: Some(subtitle),
        keywords: vec!["plugins".into(), "scripts".into(), "install".into()],
        category: "Extensions".into(),
        priority: 10,
        icon: IconSpec::Symbol("puzzle".into()),
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: label.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload,
    }
}

#[cfg(any(unix, windows))]
impl Store {
    fn packages(&self, cancelled: &dyn Fn() -> bool) -> Result<BTreeMap<String, Package>, String> {
        let bytes = self.load(cancelled)?;
        let packages: Vec<Package> =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid store JSON; see docs/store.md")?;
        if packages.is_empty() || packages.len() > 128 {
            return Err("Expected 1–128 store packages".into());
        }
        let mut result = BTreeMap::new();
        for package in packages {
            package.title()?;
            if result.insert(package.id.clone(), package).is_some() {
                return Err("Duplicate store ID".into());
            }
        }
        Ok(result)
    }

    fn review_markdown(
        &self,
        selected: &Package,
        instructions: &[String],
        is_remote: bool,
    ) -> Result<(String, Vec<(String, String)>), String> {
        let origin = if is_remote {
            self.catalog.as_deref().unwrap_or("Bundled catalog")
        } else if selected.kind == PackageKind::Extension {
            "Installed extension"
        } else {
            "Installed script"
        };
        let origin = review_text(origin);
        let next = if instructions.is_empty() {
            "Review only. Windows can manage Python Script Commands only.".to_owned()
        } else {
            format!(
                "Esc, then replace the search with: {}",
                instructions.join("  or  ")
            )
        };
        match selected.kind {
            PackageKind::Script => {
                let source = if instructions.is_empty() {
                    review_code(&selected.source)
                } else {
                    review_code(&selected.stamped())
                };
                let markdown = format!(
                    "Runs with your account privileges when launched. Review all code first.\n\
                     {next}\n\
                     Source: {origin}\nBLAKE3 (before stamp): {}\n\n{source}",
                    selected.blake3
                );
                let interpreter = if cfg!(windows) && selected.manageable() {
                    "python.exe -I -B -X utf8"
                } else {
                    selected
                        .source
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .trim_start_matches("#!")
                };
                Ok((
                    markdown,
                    vec![
                        ("Package".into(), selected.id.clone()),
                        ("Version".into(), selected.version.to_string()),
                        ("Interpreter".into(), interpreter.into()),
                        ("BLAKE3".into(), selected.blake3.clone()),
                    ],
                ))
            }
            PackageKind::Extension => {
                let manifest = selected.validate_extension()?;
                let commands_summary = if manifest.commands.is_empty() {
                    "None".to_string()
                } else {
                    manifest
                        .commands
                        .iter()
                        .map(|c| {
                            format!(
                                "- {} — {} ({:?})",
                                review_text(&c.id),
                                review_text(&c.title),
                                c.mode
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let caps_summary = format_capabilities(&manifest.capabilities);
                let file_list = selected
                    .files
                    .iter()
                    .map(|(p, c)| format!("- {} ({} bytes)", review_text(p), c.len()))
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut sources = String::new();
                for (path, content) in &selected.files {
                    sources.push_str(&format!(
                        "\n### {}\n{}\n",
                        review_text(path),
                        review_code(content)
                    ));
                }
                let markdown = format!(
                    "Review the manifest, capabilities, and all files first.\n\n\
                     Removal and fresh installation clear stored permissions, local data, and OAuth tokens. Updates preserve them.\n\n\
                     {next}\n\n\
                     Source: {origin}\nBLAKE3: {}\n\n\
                     ## Manifest\n\
                     - Plugin ID: `{}`\n\
                     - Name: {}\n\
                     - Version: {} (store v{})\n\
                     - Runtime: {:?}\n\
                     - Description: {}\n\n\
                     ## Commands\n{commands_summary}\n\n\
                     ## Requested Capabilities\n{caps_summary}\n\n\
                     ## Files ({})\n{file_list}\n{sources}",
                    selected.blake3,
                    manifest.id.as_str(),
                    review_text(&manifest.name),
                    review_text(&manifest.version),
                    selected.version,
                    manifest.runtime,
                    if manifest.description.is_empty() {
                        "—".to_string()
                    } else {
                        review_text(&manifest.description)
                    },
                    selected.files.len()
                );
                let metadata = vec![
                    ("Kind".into(), "Extension".into()),
                    ("Plugin ID".into(), manifest.id.0),
                    (
                        "Version".into(),
                        format!("{} (v{})", manifest.version, selected.version),
                    ),
                    ("Files".into(), selected.files.len().to_string()),
                    ("BLAKE3".into(), selected.blake3.clone()),
                ];
                Ok((markdown, metadata))
            }
        }
    }

    fn act(
        &self,
        action: &str,
        payload: &Payload,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<PluginActionOutcome, String> {
        let stale = "Store selection changed or expired; review again";
        let id = payload.get("id").filter(|id| valid_id(id)).ok_or(stale)?;
        if action == "copy-id" {
            return Ok(settings::copy_text(id, "Copied package ID"));
        }
        let kind = payload
            .get("kind")
            .and_then(|k| PackageKind::from_str(k))
            .unwrap_or(PackageKind::Script);
        let start_gen = self.session_gen.load(Ordering::Acquire);
        let aborted = || cancelled() || self.session_gen.load(Ordering::Acquire) != start_gen;
        let confirming = matches!(action, "install" | "update" | "remove");
        if confirming {
            let mut review = self.review.lock().map_err(|_| stale)?;
            let valid = review.take().is_some_and(|(at, p)| {
                at.elapsed() < Duration::from_secs(300)
                    && &p == payload
                    && p.get("confirm").is_some_and(|v| v == action)
            });
            drop(review);
            if !valid {
                return Err(stale.into());
            }
        }
        let old = self.installed_for_kind(id, kind)?;
        let new = if payload.contains_key("new") {
            let candidate = self.packages(&aborted)?.remove(id).ok_or(stale)?;
            if candidate.kind != kind {
                return Err(stale.into());
            }
            Some(candidate)
        } else {
            None
        };
        let selected = new.as_ref().or(old.as_ref()).ok_or(stale)?;
        let mut expected = selection(old.as_ref(), new.as_ref());
        if confirming {
            expected.insert("confirm".into(), action.into());
        }
        if &expected != payload || aborted() {
            return Err(stale.into());
        }
        let change = change(old.as_ref(), new.as_ref());
        #[cfg(windows)]
        if action == "copy-source" {
            let reviewed = self.review.lock().map_err(|_| stale)?.take();
            if !selected.manageable()
                || !reviewed
                    .is_some_and(|(at, p)| at.elapsed() < Duration::from_secs(300) && &p == payload)
                || aborted()
            {
                return Err(stale.into());
            }
            return Ok(settings::copy_text(
                &selected.source,
                "Copied reviewed Python source",
            ));
        }
        if action == "package-info" {
            let markdown = match selected.kind {
                PackageKind::Script => "This script runs with your account privileges. Review the full source before installing.".into(),
                PackageKind::Extension => {
                    let manifest = selected.validate_extension()?;
                    let commands = manifest.commands.iter()
                        .map(|c| format!("- {}", review_text(&c.title)))
                        .collect::<Vec<_>>().join("\n");
                    format!("{}\n\n## Commands\n{commands}\n\n## Requested capabilities\n{}",
                        review_text(&manifest.description), format_capabilities(&manifest.capabilities))
                }
            };
            return Ok(PluginActionOutcome::PushDetailWithActions {
                title: selected.title()?,
                markdown,
                metadata: vec![
                    ("Package".into(), id.clone()),
                    ("Version".into(), selected.version.to_string()),
                    ("BLAKE3".into(), selected.blake3.clone()),
                ],
                actions: vec![
                    settings::action("review", "Review Source"),
                    settings::action("copy-id", "Copy Package ID"),
                ],
                payload: payload.clone(),
            });
        }
        if action == "review" {
            let mut instructions = Vec::new();
            if let Some(verb) = change {
                instructions.push(format!("{verb} {id}"));
            }
            if old.is_some() {
                instructions.push(format!("remove {id}"));
            }
            let (markdown, metadata) =
                self.review_markdown(selected, &instructions, new.is_some())?;
            let title = format!("Review {id} v{} · {}", selected.version, selected.title()?);
            let mut review = self.review.lock().map_err(|_| stale)?;
            if aborted() {
                return Err(stale.into());
            }
            *review = selected
                .manageable()
                .then(|| (Instant::now(), payload.clone()));
            drop(review);
            #[cfg(windows)]
            if selected.manageable() {
                return Ok(PluginActionOutcome::PushDetailWithActions {
                    title,
                    markdown,
                    metadata,
                    actions: vec![settings::action(
                        "copy-source",
                        "Copy Reviewed Python Source",
                    )],
                    payload: payload.clone(),
                });
            }
            return Ok(PluginActionOutcome::PushDetail {
                title,
                markdown,
                metadata,
            });
        }
        let allowed_install = kind == PackageKind::Extension || self.enabled;
        if action == "remove" && old.is_some() {
            self.commit(id, kind, old.as_ref(), None, &aborted)?;
        } else if Some(action) == change && allowed_install {
            self.commit(id, kind, old.as_ref(), new.as_ref(), &aborted)?;
        } else {
            return Err("Unavailable action; check builtin.scripts is enabled".into());
        }
        Ok(PluginActionOutcome::ReloadConfig)
    }
}

fn change(old: Option<&Package>, new: Option<&Package>) -> Option<&'static str> {
    if !new?.manageable() {
        return None;
    }
    match (old, new) {
        (None, Some(_)) => Some("install"),
        (Some(a), Some(b)) if b.version > a.version => Some("update"),
        _ => None,
    }
}

fn selection(old: Option<&Package>, new: Option<&Package>) -> Payload {
    let mut payload = Payload::new();
    for (key, package) in [("old", old), ("new", new)] {
        if let Some(p) = package {
            payload.insert("id".into(), p.id.clone());
            payload.insert("kind".into(), p.kind.as_str().into());
            payload.insert(key.into(), p.selection_digest());
        }
    }
    payload
}

impl BuiltinPlugin for Store {
    fn clear_session(&self) {
        if let Ok(mut review) = self.review.lock() {
            self.session_gen.fetch_add(1, Ordering::AcqRel);
            *review = None;
        } else {
            self.session_gen.fetch_add(1, Ordering::AcqRel);
        }
    }

    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            TITLE,
            "Review and manage Script Commands and Extensions",
            vec![CommandContribution {
                id: "browse".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: self.root_items().remove(0).keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.capabilities.clipboard_write = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut command = row(
            TITLE.into(),
            "Browse and review Script Commands and Extensions".into(),
            "browse",
            "Browse",
            Payload::new(),
        );
        command
            .actions
            .push(settings::action("guide", "View Store Guide"));
        command.actions.push(settings::action(
            "configure",
            "Configure Catalog in Config File",
        ));
        vec![command]
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.store:browse" && action == "browse")
            .then_some("Search extensions or type installed…")
    }

    #[cfg(any(unix, windows))]
    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if cancelled() || limit == 0 {
            return Ok(vec![]);
        }
        #[cfg(unix)]
        if self.directory().is_err() && self.extensions_directory().is_err() {
            return Err("Configure an absolute scripts or extensions directory".into());
        }
        let q = query.trim().to_lowercase();
        if let Some((verb @ ("install" | "update" | "remove"), id)) = q.split_once(' ')
            && valid_id(id)
        {
            let mut review = self.review.lock().map_err(|_| "Store unavailable")?;
            let (_, payload) = review
                .as_mut()
                .filter(|(at, p)| {
                    at.elapsed() < Duration::from_secs(300) && p.get("id").is_some_and(|s| s == id)
                })
                .ok_or("Review this package first")?;
            let old = payload.contains_key("old");
            let new = payload.contains_key("new");
            if !matches!(
                (verb, old, new),
                ("install", false, true) | ("update", true, true) | ("remove", true, _)
            ) {
                return Err("Select an action offered in the review".into());
            }
            let is_script = payload.get("kind").map(String::as_str) != Some("extension");
            if is_script && !self.enabled && verb != "remove" {
                return Err("Enable builtin.scripts before installing".into());
            }
            payload.insert("confirm".into(), verb.into());
            return Ok(vec![row(
                format!("Confirm {verb} {id}"),
                "Press Enter to apply the reviewed change".into(),
                verb,
                "Confirm",
                payload.clone(),
            )]);
        }
        let offline = q == "installed" || q.starts_with("installed ");
        let filter = if offline {
            q["installed".len()..].trim()
        } else {
            &q
        };
        let entries: Vec<(String, PackageKind, Option<Package>)> = if offline {
            self.installed_ids()?
                .into_iter()
                .map(|(id, kind)| (id, kind, None))
                .collect()
        } else {
            self.packages(cancelled)
                .map_err(|e| format!("{e}. Type installed to manage offline"))?
                .into_iter()
                .map(|(id, p)| {
                    let kind = p.kind;
                    (id, kind, Some(p))
                })
                .collect()
        };
        let mut rows = vec![];
        for (id, kind, candidate) in entries {
            if cancelled() || rows.len() >= limit {
                break;
            }
            let old = match self.installed_for_kind(&id, kind) {
                Ok(old) => old,
                Err(_error) => {
                    if id.contains(filter) {
                        #[cfg(unix)]
                        let reason = "Modified or unmanaged file; resolve manually".into();
                        #[cfg(windows)]
                        let reason = format!("Store unavailable: {_error}");
                        rows.push(row(id, reason, "blocked", "Unavailable", Payload::new()));
                    }
                    continue;
                }
            };
            let new = candidate.as_ref().filter(|p| {
                old.as_ref()
                    .is_none_or(|o| p.manageable() && p.version > o.version)
            });
            let Some(p) = new.or(old.as_ref()) else {
                continue;
            };
            let title = p.title()?;
            if !id.contains(filter) && !title.to_lowercase().contains(filter) {
                continue;
            }
            let status = match (&old, new) {
                (None, Some(p)) if !p.manageable() => format!("Review only v{}", p.version),
                (Some(a), Some(b)) => format!("Update v{} → v{}", a.version, b.version),
                (Some(a), None) => format!("Installed v{}", a.version),
                _ => format!("Install v{}", p.version),
            };
            let kind_label = match kind {
                PackageKind::Script => "Script",
                PackageKind::Extension => "Extension",
            };
            let mut item = row(
                title,
                format!("{id} · {kind_label} · {status} · Review source"),
                "review",
                "Review Source",
                selection(old.as_ref(), new),
            );
            item.actions
                .push(settings::action("package-info", "View Package Info"));
            item.actions
                .push(settings::action("copy-id", "Copy Package ID"));
            rows.push(item);
        }
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &Payload,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &Payload,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if key.as_str() != "builtin.store:browse" || cancelled() {
            return PluginActionOutcome::Error("Invalid store action".into());
        }
        if action == "configure" {
            return settings::open_config();
        }
        if action == "guide" {
            return PluginActionOutcome::PushDetail {
                title: TITLE.into(),
                markdown: if cfg!(windows) {
                    "Review bundled or local packages offline. For supported Python scripts, inspect the source and enter the exact install, update or remove command shown. Type `installed` to manage scripts offline. Use a private NTFS scripts directory under your Windows user profile. Other packages are review only."
                } else {
                    "Search for a package or type `installed` to browse local packages offline. Select **Review Source** and inspect the code and permissions. Return to search and type the exact install, update or remove command shown in the review."
                }.into(),
                metadata: vec![("Catalog setting".into(), "plugins.\"builtin.store\".preferences.catalog".into())],
            };
        }
        if let Some(placeholder) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        #[cfg(any(unix, windows))]
        return self
            .act(action, payload, cancelled)
            .unwrap_or_else(PluginActionOutcome::Error);
        #[cfg(not(any(unix, windows)))]
        PluginActionOutcome::Error("Store installations require Unix".into())
    }
}
