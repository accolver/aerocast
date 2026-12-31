//! File-backed Tier-0 templates. The catalog holds names and IDs only.
use super::*;
use jiff::{Span, civil::DateTime};
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;

const ID: &str = "builtin.snippets";
const LIMIT: usize = 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnippetsPlugin {
    #[serde(default)]
    snippets: Vec<Snippet>,
    #[serde(skip)]
    source: Option<PathBuf>,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Snippet {
    id: String,
    name: String,
    text: String,
    #[serde(default)]
    keyword: Option<String>,
    #[serde(default)]
    choices: Vec<String>,
}

impl Snippet {
    fn template(&self, index: usize) -> Option<String> {
        if self.choices.is_empty() {
            return (index == 0).then(|| self.text.clone());
        }
        Some(self.text.replacen("{choice}", self.choices.get(index)?, 1))
    }

    fn actions(&self) -> Vec<ActionNode> {
        (0..self.choices.len().max(1))
            .map(|i| ActionNode {
                id: ActionId(if i == 0 {
                    "paste".into()
                } else {
                    format!("choice:{i}")
                }),
                title: self.choices.get(i).map_or_else(
                    || "Insert Snippet".into(),
                    |label| format!("Insert: {}", cast_core::sanitize_bidi_and_controls(label)),
                ),
                shortcut: (i == 0).then(|| "Enter".into()),
                destructive: false,
                section: None,
            })
            .collect()
    }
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

    /// Returns `(keyword, template_text)` pairs for snippets defining an auto-expand keyword.
    pub fn auto_expand_entries(&self) -> Vec<(String, String)> {
        self.snippets
            .iter()
            .filter_map(|s| Some((s.keyword.clone()?, s.template(0)?)))
            .collect()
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
        let path = path.canonicalize().ok()?;
        let mut plugin = Self::parse_toml(&Self::read_source(&path)?)?;
        plugin.source = Some(path);
        Some(plugin)
    }

    fn read_source(path: &Path) -> Option<String> {
        if !path.symlink_metadata().ok()?.is_file() {
            return None;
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
        Some(src)
    }

    fn delete(&self, snippet: &Snippet) -> Result<(), &'static str> {
        const CHANGED: &str = "Snippets changed on disk. Reload and try again.";
        const FAILED: &str = "Could not save the snippets file";
        static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = WRITER.lock().map_err(|_| FAILED)?;
        let path = self.source.as_deref().ok_or(FAILED)?;
        let original = Self::read_source(path).ok_or(CHANGED)?;
        let mut current = Self::parse_toml(&original).ok_or(CHANGED)?;
        let index = current
            .snippets
            .iter()
            .position(|s| s == snippet)
            .ok_or(CHANGED)?;
        current.snippets.remove(index);

        // Preserve unrelated edits, including comments and ordering. Never
        // render a parser diagnostic containing the user's private templates.
        let mut doc = original
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| CHANGED)?;
        let entries = doc.get_mut("snippets").ok_or(CHANGED)?;
        if let Some(tables) = entries.as_array_of_tables_mut() {
            tables.remove(index);
        } else if let Some(array) = entries.as_array_mut() {
            array.remove(index);
        } else {
            return Err(CHANGED);
        }
        let updated = doc.to_string();
        if Self::parse_toml(&updated).ok_or(FAILED)?.snippets != current.snippets {
            return Err(FAILED);
        }
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(FAILED)?).map_err(|_| FAILED)?;
        file.write_all(updated.as_bytes())
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| FAILED)?;
        if Self::read_source(path).as_ref() != Some(&original) {
            return Err(CHANGED);
        }
        file.persist(path).map_err(|_| FAILED)?;
        Ok(())
    }

    pub(crate) fn parse_toml(src: &str) -> Option<Self> {
        let plugin: Self = toml::from_str(src).ok()?;
        if plugin.snippets.len() > 1024 {
            return None;
        }
        let mut ids = HashSet::new();
        let mut keywords = HashSet::new();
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
            if !s.choices.is_empty() {
                let (before, after) = s.text.split_once("{choice}")?;
                if !(2..=16).contains(&s.choices.len())
                    || before.rsplit('}').next()?.contains('{')
                    || after.contains("{choice}")
                    || s.choices.iter().any(|v| {
                        v.trim().is_empty()
                            || v.len() > 128
                            || v.contains(['{', '}'])
                            || v.chars().any(char::is_control)
                    })
                {
                    return None;
                }
            }
            if let Some(kw) = &s.keyword {
                let char_len = kw.chars().count();
                if kw.trim() != kw
                    || !(2..=32).contains(&char_len)
                    || kw.chars().any(char::is_control)
                    || !keywords.insert(kw.to_lowercase())
                {
                    return None;
                }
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
            .map(|s| {
                let mut subtitle_parts = vec!["Snippet".to_string()];
                if let Some(kw) = &s.keyword {
                    subtitle_parts.push(kw.clone());
                }
                if s.text.contains("{clipboard}") {
                    subtitle_parts.push("Uses current clipboard".into());
                }
                if !s.choices.is_empty() {
                    subtitle_parts.push(format!("{} choices", s.choices.len()));
                }
                let mut keywords = vec!["snippet".into(), "template".into(), s.id.clone()];
                if let Some(kw) = &s.keyword {
                    keywords.push(kw.clone());
                }
                let mut actions = s.actions();
                actions.push(ActionNode {
                    id: ActionId("preview".into()),
                    title: "Preview Template".into(),
                    shortcut: Some("Mod+Enter".into()),
                    destructive: false,
                    section: None,
                });
                actions.extend(s.copy_actions());
                if self.source.is_some() {
                    actions.push(ActionNode {
                        id: ActionId("delete-snippet".into()),
                        title: "Delete Snippet…".into(),
                        shortcut: None,
                        destructive: true,
                        section: None,
                    });
                }
                CatalogEntry {
                    stable_key: StableCommandKey::new(ID, &s.id),
                    plugin_id: PluginId::new(ID),
                    title: s.name.clone(),
                    subtitle: Some(subtitle_parts.join(" · ")),
                    keywords,
                    icon: IconSpec::Symbol("scissors".into()),
                    category: "Snippet".into(),
                    priority: 4,
                    actions,
                    payload: BTreeMap::new(),
                }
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
        if key.plugin_id() == Some(ID)
            && let Some(s) = self
                .snippets
                .iter()
                .find(|s| Some(s.id.as_str()) == key.command_id())
        {
            if action == "preview" {
                let mut actions = s.actions();
                actions.extend(s.copy_actions());
                return PluginActionOutcome::PushDetailWithActions {
                    title: s.name.clone(),
                    markdown: format!("    {}", s.text.replace('\n', "\n    ")),
                    metadata: s
                        .keyword
                        .iter()
                        .map(|k| ("Keyword".into(), k.clone()))
                        .collect(),
                    actions,
                    payload: BTreeMap::new(),
                };
            }
            if action.starts_with("copy-") {
                let text = match action {
                    "copy-template" => Some(s.text.clone()),
                    "copy-keyword" => s.keyword.clone(),
                    _ => None,
                };
                if let Some(text) = text {
                    return PluginActionOutcome::CopyToClipboard {
                        text,
                        concealed: false,
                        hud: Some("Copied".into()),
                        hide_overlay: true,
                    };
                }
            }
            if action == "delete-snippet" {
                return match self.delete(s) {
                    Ok(()) => PluginActionOutcome::ReloadConfig,
                    Err(message) => PluginActionOutcome::Error(message.into()),
                };
            }
            if let Some(index) = s.actions().iter().position(|a| a.id.0 == action)
                && let Some(template) = s.template(index)
            {
                return PluginActionOutcome::InsertTemplate { template };
            }
        }
        PluginActionOutcome::Error("Unknown snippet or action".into())
    }
}

impl Snippet {
    fn copy_actions(&self) -> Vec<ActionNode> {
        let mut items = vec![("copy-template", "Copy Template as Written")];
        if self.keyword.is_some() {
            items.push(("copy-keyword", "Copy Keyword"));
        }
        items
            .into_iter()
            .map(|(id, title)| ActionNode {
                id: ActionId(id.into()),
                title: title.into(),
                shortcut: None,
                destructive: false,
                section: Some("Copy".into()),
            })
            .collect()
    }
}

pub fn expand_now(template: &str, clipboard: Option<&str>) -> Result<Expansion, &'static str> {
    expand(template, clipboard, jiff::Zoned::now().datetime())
}

/// Scan only the template. Never recursively interpret substituted clipboard text.
pub fn expand(
    template: &str,
    clipboard: Option<&str>,
    now: DateTime,
) -> Result<Expansion, &'static str> {
    expand_template_rich(template, clipboard, None, &BTreeMap::new(), now)
}

/// Scan only the template. Never recursively interpret substituted text.
pub fn expand_template_rich(
    mut template: &str,
    clipboard: Option<&str>,
    selection: Option<&str>,
    args: &BTreeMap<String, String>,
    now: DateTime,
) -> Result<Expansion, &'static str> {
    let date = now.strftime("%Y-%m-%d").to_string();
    let time = now.strftime("%H:%M:%S").to_string();
    let mut text = String::new();
    let mut cursor = None;
    while !template.is_empty() {
        let part: Cow<'_, str> = if let Some(rest) = template.strip_prefix("{clipboard}") {
            template = rest;
            Cow::Borrowed(clipboard.ok_or("Clipboard text unavailable")?)
        } else if let Some(rest) = template.strip_prefix("{selection}") {
            template = rest;
            Cow::Borrowed(selection.ok_or("Selected text unavailable")?)
        } else if let Some(rest) = template.strip_prefix("{date}") {
            template = rest;
            Cow::Borrowed(date.as_str())
        } else if let Some(after) = template.strip_prefix("{date ")
            && let Some(parsed) = parse_date_placeholder(after, now)
        {
            let (rendered, rest) = parsed?;
            template = rest;
            Cow::Owned(rendered)
        } else if let Some(rest) = template.strip_prefix("{time}") {
            template = rest;
            Cow::Borrowed(time.as_str())
        } else if let Some(after) = template.strip_prefix("{time ")
            && let Some(parsed) = parse_time_placeholder(after, now)
        {
            let (rendered, rest) = parsed?;
            template = rest;
            Cow::Owned(rendered)
        } else if let Some(rest) = template.strip_prefix("{uuid}") {
            template = rest;
            Cow::Owned(generate_uuid_v4()?)
        } else if let Some(rest) = template.strip_prefix("{argument}") {
            template = rest;
            Cow::Borrowed(args.get("").map(String::as_str).unwrap_or(""))
        } else if let Some(after) = template.strip_prefix("{argument name=\"")
            && let Some((value, rest)) = parse_argument_placeholder(after, args)
        {
            template = rest;
            Cow::Borrowed(value)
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
            Cow::Borrowed(literal)
        };
        if part.len() > LIMIT - text.len() {
            return Err("Expanded snippet exceeds 1 MiB");
        }
        text.push_str(&part);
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

fn split_placeholder_body(s: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '}' if !in_quotes => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
    }
    None
}

fn parse_date_placeholder(
    after_prefix: &str,
    now: DateTime,
) -> Option<Result<(String, &str), &'static str>> {
    let (body, rest) = split_placeholder_body(after_prefix)?;
    let mut remaining = body.trim();
    if remaining.is_empty() {
        return None;
    }
    let mut offset: Option<(i64, char)> = None;
    let mut format: Option<&str> = None;
    while !remaining.is_empty() {
        remaining = remaining.trim_start();
        if remaining.is_empty() {
            break;
        }
        if let Some(after_fmt) = remaining.strip_prefix("format=\"") {
            if format.is_some() {
                return Some(Err("Duplicate date format"));
            }
            let end = after_fmt.find('"')?;
            format = Some(&after_fmt[..end]);
            remaining = &after_fmt[end + 1..];
            if !remaining.is_empty() && !remaining.starts_with(char::is_whitespace) {
                return None;
            }
        } else if remaining.starts_with(['+', '-']) {
            if offset.is_some() {
                return Some(Err("Duplicate date offset"));
            }
            let token_end = remaining
                .find(char::is_whitespace)
                .unwrap_or(remaining.len());
            let token = &remaining[..token_end];
            remaining = &remaining[token_end..];
            let sign: i64 = if token.starts_with('-') { -1 } else { 1 };
            let digits_unit = &token[1..];
            if digits_unit.len() < 2 {
                return None;
            }
            let unit = digits_unit.as_bytes()[digits_unit.len() - 1] as char;
            if !matches!(unit, 'd' | 'w' | 'm' | 'y') {
                return None;
            }
            let digits = &digits_unit[..digits_unit.len() - 1];
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let Some(val) = digits.parse::<i64>().ok().and_then(|v| v.checked_mul(sign)) else {
                return Some(Err("Date offset out of range"));
            };
            offset = Some((val, unit));
        } else {
            return None;
        }
    }
    if offset.is_none() && format.is_none() {
        return None;
    }
    let dt = if let Some((n, unit)) = offset {
        let span_res = match unit {
            'd' => Span::new().try_days(n),
            'w' => Span::new().try_weeks(n),
            'm' => Span::new().try_months(n),
            'y' => Span::new().try_years(n),
            _ => unreachable!(),
        };
        let Ok(span) = span_res else {
            return Some(Err("Date offset out of range"));
        };
        match now.checked_add(span) {
            Ok(shifted) => shifted,
            Err(_) => return Some(Err("Date arithmetic out of range")),
        }
    } else {
        now
    };
    let rendered = match format {
        Some(fmt) => match format_safe_strftime(dt, fmt) {
            Ok(s) => s,
            Err(e) => return Some(Err(e)),
        },
        None => dt.strftime("%Y-%m-%d").to_string(),
    };
    Some(Ok((rendered, rest)))
}

fn parse_time_placeholder(
    after_prefix: &str,
    now: DateTime,
) -> Option<Result<(String, &str), &'static str>> {
    let (body, rest) = split_placeholder_body(after_prefix)?;
    let trimmed = body.trim();
    let after_fmt = trimmed.strip_prefix("format=\"")?;
    let fmt = after_fmt.strip_suffix('"')?;
    if fmt.contains('"') {
        return None;
    }
    Some(format_safe_strftime(now, fmt).map(|s| (s, rest)))
}

fn format_safe_strftime(dt: DateTime, fmt: &str) -> Result<String, &'static str> {
    if fmt.len() > 128 || fmt.chars().any(char::is_control) {
        return Err("Invalid date format");
    }
    let mut out = String::with_capacity(fmt.len() + 16);
    let mut chars = fmt.chars();
    while let Some(ch) = chars.next() {
        if ch == '%' {
            let directive = match chars.next() {
                Some('Y') => "%Y",
                Some('m') => "%m",
                Some('d') => "%d",
                Some('H') => "%H",
                Some('M') => "%M",
                Some('S') => "%S",
                Some('B') => "%B",
                Some('b') => "%b",
                Some('A') => "%A",
                Some('a') => "%a",
                Some('I') => "%I",
                Some('p') => "%p",
                Some('%') => {
                    out.push('%');
                    continue;
                }
                _ => return Err("Unsupported date format directive"),
            };
            out.push_str(&dt.strftime(directive).to_string());
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_argument_placeholder<'a, 'b>(
    after_prefix: &'a str,
    args: &'b BTreeMap<String, String>,
) -> Option<(&'b str, &'a str)> {
    let end_quote = after_prefix.find('"')?;
    let name = &after_prefix[..end_quote];
    let rest = after_prefix[end_quote + 1..].strip_prefix('}')?;
    if name.chars().any(char::is_control) {
        return None;
    }
    Some((args.get(name).map(String::as_str).unwrap_or(""), rest))
}

fn generate_uuid_v4() -> Result<String, &'static str> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Random number generator unavailable")?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_now() -> DateTime {
        "2024-02-29T15:04:05".parse().unwrap()
    }

    #[test]
    fn date_arithmetic_and_safe_format_directives() {
        let now = sample_now();
        let args = BTreeMap::new();
        assert_eq!(
            expand_template_rich("{date +7d}", None, None, &args, now)
                .unwrap()
                .text,
            "2024-03-07"
        );
        assert_eq!(
            expand_template_rich("{date -1d}", None, None, &args, now)
                .unwrap()
                .text,
            "2024-02-28"
        );
        assert_eq!(
            expand_template_rich("{date +2w}", None, None, &args, now)
                .unwrap()
                .text,
            "2024-03-14"
        );
        assert_eq!(
            expand_template_rich("{date -1m}", None, None, &args, now)
                .unwrap()
                .text,
            "2024-01-29"
        );
        assert_eq!(
            expand_template_rich("{date +1y}", None, None, &args, now)
                .unwrap()
                .text,
            "2025-02-28"
        );
        assert_eq!(
            expand_template_rich("{date format=\"%Y/%m/%d\"}", None, None, &args, now)
                .unwrap()
                .text,
            "2024/02/29"
        );
        assert_eq!(
            expand_template_rich(
                "{date +7d format=\"%A, %b %d, %Y %I:%M:%S %p (%H) %B %a %%\"}",
                None,
                None,
                &args,
                now
            )
            .unwrap()
            .text,
            "Thursday, Mar 07, 2024 03:04:05 PM (15) March Thu %"
        );
        assert!(expand_template_rich("{date format=\"%Z\"}", None, None, &args, now).is_err());
        assert!(expand_template_rich("{date +999999y}", None, None, &args, now).is_err());
    }

    #[test]
    fn time_uuid_selection_and_arguments_expand_without_recursion() {
        let now = sample_now();
        let args = BTreeMap::from([
            ("".into(), "default-arg".into()),
            ("user".into(), "Alice {uuid}".into()),
        ]);
        assert_eq!(
            expand_template_rich("{time}", None, None, &args, now)
                .unwrap()
                .text,
            "15:04:05"
        );
        assert_eq!(
            expand_template_rich("{time format=\"%H:%M\"}", None, None, &args, now)
                .unwrap()
                .text,
            "15:04"
        );
        let uuid_pair = expand_template_rich("{uuid} {uuid}", None, None, &args, now)
            .unwrap()
            .text;
        let uuids: Vec<&str> = uuid_pair.split(' ').collect();
        assert_eq!(uuids.len(), 2);
        assert_ne!(uuids[0], uuids[1]);
        for u in uuids {
            assert_eq!(u.len(), 36);
            assert_eq!(u.as_bytes()[14], b'4');
            assert!(matches!(u.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        }

        assert!(expand_template_rich("{selection}", None, None, &args, now).is_err());
        assert_eq!(
            expand_template_rich(
                "Sel={selection}; User={argument name=\"user\"}; Arg={argument}; Missing={argument name=\"none\"}",
                None,
                Some("{date}"),
                &args,
                now
            )
            .unwrap()
            .text,
            "Sel={date}; User=Alice {uuid}; Arg=default-arg; Missing="
        );
    }

    #[test]
    fn cursor_computes_exact_grapheme_offset_with_rich_placeholders() {
        let now = sample_now();
        let args = BTreeMap::from([("user".into(), "👩🏽‍💻".into())]);
        let expanded = expand_template_rich(
            "Hi {argument name=\"user\"}{cursor} e\u{301}!",
            None,
            None,
            &args,
            now,
        )
        .unwrap();
        assert_eq!(expanded.text, "Hi 👩🏽‍💻 e\u{301}!");
        assert_eq!(expanded.cursor_left, 3);
    }

    #[test]
    fn preview_and_copy_never_expand_private_placeholders() {
        let plugin = SnippetsPlugin::parse_toml(
            r#"
            [[snippets]]
            id = "private"
            name = "Private"
            text = "{clipboard} {selection}"
        "#,
        )
        .unwrap();
        let row = &plugin.root_items()[0];
        let run = |action| plugin.execute(&row.stable_key, action, &row.payload, None);
        assert!(
            matches!(run("preview"), PluginActionOutcome::PushDetailWithActions { markdown, actions, .. }
            if markdown.contains("{clipboard}") && actions[0].id.0 == "paste")
        );
        assert!(
            matches!(run("copy-template"), PluginActionOutcome::CopyToClipboard { text, .. }
            if text == "{clipboard} {selection}")
        );
        assert!(matches!(run("copy-keyword"), PluginActionOutcome::Error(_)));
    }

    #[test]
    fn keywords_validate_uniqueness_bounds_and_expose_auto_expand_entries() {
        let valid = r#"
            [[snippets]]
            id = "addr"
            name = "Home Address"
            text = "123 Main St"
            keyword = ";addr"

            [[snippets]]
            id = "plain"
            name = "Plain"
            text = "Hello {clipboard}"
        "#;
        let plugin = SnippetsPlugin::parse_toml(valid).expect("valid snippets");
        assert_eq!(
            plugin.auto_expand_entries(),
            vec![(";addr".into(), "123 Main St".into())]
        );
        let items = plugin.root_items();
        assert_eq!(items[0].subtitle.as_deref(), Some("Snippet · ;addr"));
        assert!(items[0].keywords.iter().any(|k| k == ";addr"));
        assert_eq!(
            items[1].subtitle.as_deref(),
            Some("Snippet · Uses current clipboard")
        );

        let too_long = "k".repeat(33);
        for bad in [
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword='x'\n".to_string(),
            format!("[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword='{too_long}'\n"),
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword=' ;ab'\n".to_string(),
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword=';ab '\n".to_string(),
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword=\";a\\nb\"\n".to_string(),
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword=';dup'\n[[snippets]]\nid='b'\nname='B'\ntext='y'\nkeyword=';dup'\n".to_string(),
            "[[snippets]]\nid='a'\nname='A'\ntext='x'\nkeyword=';dup'\n[[snippets]]\nid='b'\nname='B'\ntext='y'\nkeyword=';DUP'\n".to_string(),
        ] {
            assert!(
                SnippetsPlugin::parse_toml(&bad).is_none(),
                "expected invalid keyword to be rejected: {bad}"
            );
        }
    }
}
