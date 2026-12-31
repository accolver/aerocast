//! Offline developer tools. Clipboard reads happen only on explicit activation.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use cast_platform::ClipboardTextPolicy;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod color;
mod cron;
#[cfg(test)]
mod tests;

const ID: &str = "builtin.dev";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_RECENT_COLORS: usize = 24;
const COLOR_GRID_PLACEHOLDER: &str = "Type #FF5733, rgb(…), or browse swatches…";
const TOOLS: &[(&str, &str)] = &[
    ("format-json", "Format JSON"),
    ("validate-json", "Validate JSON"),
    ("base64-encode", "Base64 Encode"),
    ("base64-decode", "Base64 Decode"),
    ("url-encode", "URL Encode"),
    ("url-decode", "URL Decode"),
    ("cron", "Explain Cron"),
];

struct Dev {
    inline_colors: bool,
    backend: Arc<dyn PlatformBackend>,
    excluded: Vec<String>,
    max_bytes: usize,
    recent_colors: Mutex<VecDeque<String>>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    let cfg = &config.clipboard;
    Box::new(Dev {
        inline_colors: config
            .plugin_overrides
            .get("builtin.calc")
            .and_then(|p| p.preferences.get("colors"))
            .is_none_or(|s| s != "false"),
        backend,
        excluded: cfg.excluded_apps.clone(),
        max_bytes: if cfg.enabled {
            cfg.max_item_mb.saturating_mul(MAX_BYTES).min(MAX_BYTES)
        } else {
            0
        },
        recent_colors: Mutex::new(VecDeque::new()),
    })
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

fn icon_for_dev_command(id: &str) -> &'static str {
    match id {
        "pick-color" => "pipette",
        "color-picker" => "palette",
        "uuid" => "hash",
        id if id.contains("json") => "braces",
        id if id.contains("url") => "link",
        id if id.contains("cron") => "timer",
        _ => "code",
    }
}

fn entry(id: &str, title: &str, subtitle: &str, primary: ActionNode) -> CatalogEntry {
    CatalogEntry {
        stable_key: StableCommandKey::new(ID, id),
        plugin_id: PluginId::new(ID),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec!["developer".into(), "dev".into()],
        icon: IconSpec::Symbol(icon_for_dev_command(id).into()),
        category: "Developer".into(),
        priority: 0,
        actions: vec![primary],
        payload: BTreeMap::new(),
    }
}

impl Dev {
    fn record_recent_color(&self, hex: &str) {
        if let Ok(mut recent) = self.recent_colors.lock() {
            recent.retain(|c| !c.eq_ignore_ascii_case(hex));
            recent.push_front(hex.to_string());
            while recent.len() > MAX_RECENT_COLORS {
                recent.pop_back();
            }
        }
    }

    fn recent_colors(&self) -> Vec<String> {
        self.recent_colors
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn clipboard(&self, operation: &str, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        if cancelled() {
            return Err("Cancelled".into());
        }
        if self.max_bytes == 0 || self.backend.is_session_locked() {
            return Err("Clipboard access unavailable".into());
        }
        let backend = Arc::clone(&self.backend);
        let policy = ClipboardTextPolicy {
            excluded_apps: self.excluded.clone(),
            max_bytes: self.max_bytes,
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled: Arc::new(move || backend.is_session_locked()),
        };
        let capture = self
            .backend
            .read_filtered_text(&policy)
            .filter(|c| !cancelled() && policy.permits(c) && !self.backend.is_session_locked())
            .ok_or("No eligible clipboard text")?;
        if cancelled() || self.backend.is_session_locked() {
            return Err("Cancelled".into());
        }
        transform(operation, &capture.text)
    }
}

impl BuiltinPlugin for Dev {
    fn manifest(&self) -> PluginManifest {
        let mut commands = vec![CommandContribution {
            id: "inline".into(),
            title: "Developer Tools".into(),
            subtitle: None,
            mode: CommandMode::InlineProvider,
            keywords: vec!["dev".into()],
            prefix: None,
            interval_secs: None,
            arguments: vec![],
            preferences: vec![],
        }];
        commands.extend(self.root_items().into_iter().map(|row| {
            CommandContribution {
                id: row
                    .stable_key
                    .command_id()
                    .expect("developer command")
                    .into(),
                title: row.title,
                subtitle: row.subtitle,
                mode: if row.actions[0].id.0 == "search" {
                    CommandMode::View
                } else {
                    CommandMode::NoView
                },
                keywords: row.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }
        }));
        let mut manifest = builtin_manifest(
            ID,
            "Developer Tools",
            "JSON, encodings, UUIDs, cron and colors",
            commands,
        );
        manifest.capabilities.clipboard_read = self.max_bytes > 0;
        manifest.capabilities.clipboard_write = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        let mut pick_color = entry(
            "pick-color",
            "Pick Color from Screen",
            "Sample a pixel color anywhere on screen",
            action("pick", "Pick Color", "Enter"),
        );
        pick_color.keywords = vec![
            "eyedropper".into(),
            "color".into(),
            "sample".into(),
            "hex".into(),
        ];

        let mut color_picker = entry(
            "color-picker",
            "Color Picker",
            "Search colors or enter HEX, RGB or HSL",
            action("search", "Pick Color", "Enter"),
        );
        color_picker.keywords = vec![
            "developer".into(),
            "dev".into(),
            "color".into(),
            "palette".into(),
            "swatch".into(),
            "hex".into(),
            "rgb".into(),
            "hsl".into(),
        ];

        let mut rows = vec![
            entry(
                "uuid",
                "Generate UUID",
                "Copy a new random UUID v4",
                action("copy", "Generate and Copy", "Enter"),
            ),
            pick_color,
            color_picker,
        ];
        rows[0].actions.extend([
            action("paste", "Generate and Paste UUID", "Mod+Enter"),
            result_action("uppercase", "Copy Uppercase UUID"),
            result_action("compact", "Copy UUID Without Hyphens"),
        ]);
        rows.extend(TOOLS.iter().map(|&(id, title)| {
            if self.max_bytes == 0 {
                return entry(
                    id,
                    title,
                    "Type this command followed by text in search",
                    action("help", "Show Example", "Enter"),
                );
            }
            let validate = id == "validate-json";
            let mut row = entry(
                id,
                title,
                if validate {
                    "Check clipboard text"
                } else {
                    "Replace clipboard text with the result"
                },
                action(
                    "run",
                    if validate {
                        "Validate Clipboard"
                    } else {
                        "Transform Clipboard"
                    },
                    "Enter",
                ),
            );
            if !validate {
                row.actions.push(action("paste", "Transform and Paste", "Mod+Enter"));
            }
            row.actions.push(result_action("help", "Show Example"));
            row
        }));
        rows
    }

    fn inline_query(&self, query: &str, _: SimWallTime) -> Option<InlineProviderResult> {
        if query.len() > 4096 {
            return None;
        }
        let query = query.trim_start();
        let lower = query.to_ascii_lowercase();
        let color = if self.inline_colors {
            color::convert(lower.trim_end())
        } else {
            None
        };
        let (category, value) = if let Some((_, value)) = &color {
            ("Color", value.clone())
        } else {
            let (operation, input) = TOOLS
                .iter()
                .map(|&(_, title)| title)
                .chain(["cron", "json format", "json validate"])
                .find_map(|op| {
                    lower
                        .strip_prefix(&op.to_ascii_lowercase())?
                        .strip_prefix(' ')?;
                    Some((op, &query[op.len() + 1..]))
                })?;
            if input.is_empty() {
                return None;
            }
            let result = transform(operation, input);
            let value = match result {
                Ok(v) => v,
                Err(e) if operation.to_ascii_lowercase().contains("json") => e,
                Err(_) => return None,
            };
            (operation, value)
        };
        let mut answer = inline_answer(
            ID,
            cast_calc::CalcResult {
                expression: query.into(),
                formatted: value.clone(),
                copy_value: value,
                category: category.into(),
            },
        );
        if let Some((hex, _)) = color {
            for (format, id, title) in [
                ("hex", "copy-hex", "Copy HEX"),
                ("rgb", "copy-rgb", "Copy RGB"),
                ("hsl", "copy-hsl", "Copy HSL"),
            ] {
                if let Some((_, value)) = color::convert(&format!("{hex} to {format}")) {
                    alternate_value(&mut answer, id, title, &value);
                }
            }
            answer.item.icon = color::swatch(hex);
        }
        Some(answer)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        if let Ok(mut recent) = self.recent_colors.lock() {
            recent.clear();
        }
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        _: &BTreeMap<String, String>,
    ) -> bool {
        key.as_str() == "builtin.dev:pick-color" && action == "pick"
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if cancelled() || limit == 0 {
            return Ok(vec![]);
        }
        if query.len() > 128 {
            return Err("Enter a shorter color".into());
        }
        let recent = if self.backend.is_session_locked() {
            Vec::new()
        } else {
            self.recent_colors()
        };
        Ok(color::picker(query, limit, &recent))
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
        if matches!(key.as_str(), "builtin.dev:color-picker" | "builtin.dev:colors")
            && action == "search"
            && payload.is_empty()
        {
            return PluginActionOutcome::PushGrid {
                placeholder: COLOR_GRID_PLACEHOLDER.into(),
                columns: 5,
            };
        }
        if key.as_str() == "builtin.dev:pick-color" && action == "pick" {
            if self.backend.is_session_locked() {
                return PluginActionOutcome::Error("Session is locked".into());
            }
            let raw = match self.backend.pick_screen_color() {
                Ok(raw) => raw,
                Err(e) => return PluginActionOutcome::Error(e.to_string()),
            };
            if cancelled() || self.backend.is_session_locked() {
                return PluginActionOutcome::Error("Cancelled".into());
            }
            let Some(hex) = color::parse_hex6(&raw) else {
                return PluginActionOutcome::Error("Invalid color returned by eyedropper".into());
            };
            self.record_recent_color(&hex);
            return PluginActionOutcome::CopyToClipboard {
                text: hex.clone(),
                concealed: false,
                hud: Some(format!("Picked {hex}")),
                hide_overlay: true,
            };
        }
        let result = match (key.as_str(), action) {
            ("builtin.dev:uuid", "copy" | "paste") => uuid(),
            ("builtin.dev:uuid", "uppercase") => uuid().map(|s| s.to_ascii_uppercase()),
            ("builtin.dev:uuid", "compact") => uuid().map(|s| s.replace('-', "")),
            ("builtin.dev:color-picker" | "builtin.dev:colors", "hex" | "rgb" | "hsl" | "paste") => payload
                .get("hex")
                .and_then(|hex| {
                    let format = if action == "paste" { "hex" } else { action };
                    color::convert(&format!("{hex} to {format}"))
                })
                .map(|(_, value)| value)
                .ok_or_else(|| "Invalid color".into()),
            (_, "run" | "help" | "paste") => {
                let Some(&(id, op)) = TOOLS
                    .iter()
                    .find(|(id, _)| *key == StableCommandKey::new(ID, id))
                else {
                    return PluginActionOutcome::Error("Unknown developer tool".into());
                };
                if action == "help" {
                    let example = match id {
                        "format-json" | "validate-json" => r#"{"hello":"world"}"#,
                        "base64-decode" => "SGVsbG8=",
                        "url-decode" => "Hello%20world",
                        "cron" => "0 9 * * MON-FRI",
                        _ => "Hello world",
                    };
                    return PluginActionOutcome::PushDetail {
                        title: op.into(),
                        markdown: format!(
                            "Type this in the main search field:\n\n`{op} {example}`\n\nPress Enter on the answer to copy it."
                        ),
                        metadata: vec![],
                    };
                }
                if action == "paste" && id == "validate-json" {
                    return PluginActionOutcome::Error("Validation has no paste result".into());
                }
                let result = self.clipboard(op, cancelled);
                if id == "validate-json" {
                    return match result {
                        Ok(msg) => PluginActionOutcome::Done {
                            hide_overlay: true,
                            hud: Some(msg),
                            toast: None,
                        },
                        Err(e) => PluginActionOutcome::Error(e),
                    };
                }
                result
            }
            _ => return PluginActionOutcome::Error("Unknown developer action".into()),
        };
        if cancelled() || (matches!(action, "run" | "paste") && self.backend.is_session_locked()) {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        match result {
            Ok(text) if action == "paste" => PluginActionOutcome::PasteToOrigin {
                text,
                hud: None,
                hide_overlay: true,
            },
            Ok(text) => PluginActionOutcome::CopyToClipboard {
                text,
                concealed: action == "run",
                hud: Some("Copied to Clipboard".into()),
                hide_overlay: true,
            },
            Err(e) => PluginActionOutcome::Error(e),
        }
    }
}

fn uuid() -> Result<String, String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Randomness unavailable")?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let s = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..]
    ))
}

pub(super) fn transform(operation: &str, input: &str) -> Result<String, String> {
    if input.len() > MAX_BYTES {
        return Err("Input exceeds 1 MiB".into());
    }
    match operation.trim().to_ascii_lowercase().as_str() {
        "format json" | "json format" => json(input, true),
        "validate json" | "json validate" => json(input, false),
        "base64 encode" => Ok(STANDARD.encode(input)),
        "base64 decode" => String::from_utf8(
            STANDARD
                .decode(input.trim())
                .map_err(|_| "Invalid Base64")?,
        )
        .map_err(|_| "Decoded data is not UTF-8".into()),
        "url encode" => Ok(url::form_urlencoded::byte_serialize(input.as_bytes())
            .collect::<String>()
            .replace('+', "%20")
            .replace('*', "%2A")
            .replace("%7E", "~")),
        "url decode" => {
            let mut bytes = input.bytes();
            let mut output = Vec::with_capacity(input.len());
            while let Some(b) = bytes.next() {
                if b == b'%' {
                    let mut digit = || {
                        bytes
                            .next()
                            .and_then(|x| char::from(x).to_digit(16))
                            .ok_or("Invalid URL escape")
                    };
                    output.push((16 * digit()? + digit()?) as u8);
                } else {
                    output.push(b);
                }
            }
            String::from_utf8(output).map_err(|_| "Decoded data is not UTF-8".into())
        }
        "explain cron" | "cron" => {
            cron::explain(input).ok_or_else(|| "Invalid five-field cron expression".into())
        }
        _ => Err("Unknown transformation".into()),
    }
}

fn json(input: &str, pretty: bool) -> Result<String, String> {
    serde_json::from_str::<serde_json::Value>(input).map_err(|e| format!("Invalid JSON: {e}"))?;
    if !pretty {
        return Ok("Valid JSON".into());
    }
    // Re-indent the validated tokens rather than serializing Value: keep member
    // order, repeated keys, exact decimal literals and original string escapes.
    let mut output = String::new();
    let (mut quoted, mut escaped, mut depth) = (false, false, 0);
    let mut previous = ' ';
    for c in input.chars() {
        if output.len() > 4 * MAX_BYTES {
            return Err("Formatted JSON exceeds 4 MiB".into());
        }
        if quoted {
            output.push(c);
            if !escaped && c == '"' {
                quoted = false;
            }
            escaped = !escaped && c == '\\';
        } else {
            if c.is_ascii_whitespace() {
                continue;
            }
            let close = matches!(c, '}' | ']');
            let open = matches!(previous, '{' | '[');
            if close {
                depth -= 1;
            }
            if (close != open) || previous == ',' {
                output.push('\n');
                output.push_str(&"  ".repeat(depth));
            }
            output.push(c);
            match c {
                '"' => quoted = true,
                '{' | '[' => depth += 1,
                ':' => output.push(' '),
                _ => {}
            }
        }
        previous = c;
    }
    Ok(output)
}
