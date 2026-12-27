//! File-backed Tier-0 templates. The catalog holds names and IDs only.
use super::*;
use jiff::civil::DateTime;
use serde::Deserialize;
use std::{collections::HashSet, fs::File, io::Read};
use unicode_segmentation::UnicodeSegmentation;

const ID: &str = "builtin.snippets";
const LIMIT: usize = 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetsPlugin {
    #[serde(default)]
    snippets: Vec<Snippet>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snippet {
    id: String,
    name: String,
    text: String,
}

impl SnippetsPlugin {
    pub fn load(config: &AeroCastConfig) -> Result<Self, &'static str> {
        if !config.is_plugin_enabled(ID) {
            return Ok(Self::default());
        }
        // TOML diagnostics contain source lines, which may be private.
        Self::read(&config.snippets.file)
            .ok_or("Cannot load snippets; check snippets.file, permissions and TOML format")
    }

    fn read(path: &str) -> Option<Self> {
        let path = match path.strip_prefix("~/") {
            Some(rest) => dirs::home_dir()?.join(rest),
            None => PathBuf::from(path),
        };
        match path.metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Self::default()),
            Ok(m) if m.is_file() && m.len() <= LIMIT as u64 => {}
            _ => return None,
        }
        let mut src = String::new();
        File::open(path)
            .ok()?
            .take(LIMIT as u64 + 1)
            .read_to_string(&mut src)
            .ok()?;
        if src.len() > LIMIT {
            return None;
        }
        let plugin: Self = toml::from_str(&src).ok()?;
        if plugin.snippets.len() > 1024 {
            return None;
        }
        let mut ids = HashSet::new();
        for s in &plugin.snippets {
            if s.id.is_empty()
                || s.id.len() > 128
                || !s
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                || !ids.insert(&s.id)
                || s.name.trim().is_empty()
                || s.name.len() > 256
                || s.name.chars().any(char::is_control)
                || s.text.is_empty()
                || s.text.contains('\0')
                || s.text == "{cursor}"
                || s.text.matches("{cursor}").count() > 1
            {
                return None;
            }
        }
        Some(plugin)
    }
}

pub struct Expansion {
    pub text: String,
    pub cursor_left: usize,
}

impl BuiltinPlugin for SnippetsPlugin {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Snippets",
            "Insert text templates from snippets.toml",
            vec![CommandContribution {
                id: "index".into(),
                title: "Snippets".into(),
                subtitle: None,
                mode: CommandMode::RootItemProvider,
                keywords: vec!["snippet".into(), "template".into()],
                prefix: None,
                interval_secs: None,
                arguments: Vec::new(),
                preferences: Vec::new(),
            }],
        );
        manifest.capabilities.clipboard_read = true;
        manifest.capabilities.clipboard_write = true;
        manifest.capabilities.clipboard_paste = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        self.snippets
            .iter()
            .map(|s| CatalogEntry {
                stable_key: StableCommandKey::new(ID, &s.id),
                plugin_id: PluginId::new(ID),
                title: s.name.clone(),
                subtitle: Some(if s.text.contains("{clipboard}") {
                    "Snippet · Uses current clipboard".into()
                } else {
                    "Snippet".into()
                }),
                keywords: vec!["snippet".into(), "template".into(), s.id.clone()],
                icon: IconSpec::Badge {
                    text: "SN".into(),
                    accent: "#8B5CF6".into(),
                },
                category: "Snippet".into(),
                priority: 4,
                actions: vec![ActionNode {
                    id: ActionId("paste".into()),
                    title: "Insert Snippet".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect()
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if action == "paste"
            && key.plugin_id() == Some(ID)
            && let Some(s) = self
                .snippets
                .iter()
                .find(|s| Some(s.id.as_str()) == key.command_id())
        {
            return PluginActionOutcome::InsertTemplate {
                template: s.text.clone(),
            };
        }
        PluginActionOutcome::Error("Unknown snippet or action".into())
    }
}

pub fn expand_now(template: &str, clipboard: Option<&str>) -> Result<Expansion, &'static str> {
    expand(template, clipboard, jiff::Zoned::now().datetime())
}

/// Scan only the template. Never recursively interpret substituted clipboard text.
pub fn expand(
    mut template: &str,
    clipboard: Option<&str>,
    now: DateTime,
) -> Result<Expansion, &'static str> {
    let date = now.strftime("%Y-%m-%d").to_string();
    let time = now.strftime("%H:%M:%S").to_string();
    let mut text = String::new();
    let mut cursor = None;
    while !template.is_empty() {
        let part = if let Some(rest) = template.strip_prefix("{clipboard}") {
            template = rest;
            clipboard.ok_or("Clipboard text unavailable")?
        } else if let Some(rest) = template.strip_prefix("{date}") {
            template = rest;
            &date
        } else if let Some(rest) = template.strip_prefix("{time}") {
            template = rest;
            &time
        } else if let Some(rest) = template.strip_prefix("{cursor}") {
            if cursor.replace(text.len()).is_some() {
                return Err("Multiple cursor markers");
            }
            template = rest;
            continue;
        } else {
            // Copy a literal run, including any initial unknown opening brace.
            let n = template.as_bytes()[1..]
                .iter()
                .position(|&b| b == b'{')
                .map_or(template.len(), |i| i + 1);
            let (literal, rest) = template.split_at(n);
            template = rest;
            literal
        };
        if part.len() > LIMIT - text.len() {
            return Err("Expanded snippet exceeds 1 MiB");
        }
        text.push_str(part);
    }
    if text.is_empty() || text.contains('\0') {
        return Err("Invalid snippet text");
    }
    // A substitution can complete a grapheme on either side of the marker.
    // Never prescribe an impossible caret position.
    let cursor_left = match cursor {
        Some(offset) if offset < text.len() => {
            let mut indices = text.grapheme_indices(true).skip_while(|(i, _)| *i < offset);
            if indices.next().map(|(i, _)| i) != Some(offset) {
                return Err("Cursor splits a character");
            }
            1 + indices.count()
        }
        _ => 0,
    };
    Ok(Expansion { text, cursor_left })
}
