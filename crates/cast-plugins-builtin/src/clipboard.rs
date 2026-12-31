use super::*;
use cast_protocol::{FilterOption, ListFilter};
use url::Url;

pub const ID: &str = "builtin.clipboard";
pub struct Clipboard(pub bool);

const COMMANDS: [(&str, &str, &str, &str); 3] = [
    (
        "history",
        "Clipboard History",
        "Search previous copies",
        "open",
    ),
    (
        "paste-next",
        "Paste Next Clipboard Item",
        "Step through history, newest first",
        "paste-next",
    ),
    (
        "reset-sequence",
        "Reset Clipboard Sequence",
        "Start again at the newest copy",
        "reset-sequence",
    ),
];

fn action(id: &str, title: &str, key: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: key.map(str::to_owned),
        destructive: matches!(id, "delete" | "clear"),
        section: None,
    }
}

pub fn filter_options() -> ListFilter {
    ListFilter {
        options: vec![
            FilterOption {
                id: "all".into(),
                label: "All Types".into(),
            },
            FilterOption {
                id: "text".into(),
                label: "Text".into(),
            },
            FilterOption {
                id: "image".into(),
                label: "Images".into(),
            },
            FilterOption {
                id: "link".into(),
                label: "Links".into(),
            },
            FilterOption {
                id: "color".into(),
                label: "Colors".into(),
            },
            FilterOption {
                id: "file".into(),
                label: "Files".into(),
            },
        ],
        selected: "all".into(),
    }
}

fn normalize_hex_color(input: &str) -> Option<String> {
    let hex = input.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        3 | 4 => {
            let mut b = hex.bytes();
            let r = b.next()? as char;
            let g = b.next()? as char;
            let bl = b.next()? as char;
            Some(format!("#{r}{r}{g}{g}{bl}{bl}").to_ascii_uppercase())
        }
        6 | 8 => Some(format!("#{}", hex[..6].to_ascii_uppercase())),
        _ => None,
    }
}

fn split_color_args(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let inner = inner.trim();
    if inner.is_empty() || inner.contains('(') || inner.contains(')') {
        return None;
    }
    if inner.contains(',') {
        if inner.contains('/') {
            return None;
        }
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        match parts.len() {
            3 => Some((parts, None)),
            4 => Some((parts[..3].to_vec(), Some(parts[3]))),
            _ => None,
        }
    } else if let Some((channels, alpha)) = inner.split_once('/') {
        if alpha.contains('/') {
            return None;
        }
        let parts: Vec<&str> = channels.split_whitespace().collect();
        let alpha = alpha.trim();
        if parts.len() == 3 && !alpha.is_empty() {
            Some((parts, Some(alpha)))
        } else {
            None
        }
    } else {
        let parts: Vec<&str> = inner.split_whitespace().collect();
        if parts.len() == 3 {
            Some((parts, None))
        } else {
            None
        }
    }
}

fn is_valid_percent(tok: &str) -> bool {
    tok.strip_suffix('%')
        .and_then(|n| n.parse::<f64>().ok())
        .is_some_and(|v| v.is_finite() && (0.0..=100.0).contains(&v))
}

fn is_valid_alpha(tok: &str) -> bool {
    is_valid_percent(tok)
        || tok
            .parse::<f64>()
            .ok()
            .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v))
}

fn is_valid_rgb_channel(tok: &str) -> bool {
    is_valid_percent(tok)
        || tok
            .parse::<f64>()
            .ok()
            .is_some_and(|v| v.is_finite() && (0.0..=255.0).contains(&v))
}

fn is_valid_hue(tok: &str) -> bool {
    let num = tok
        .strip_suffix("deg")
        .or_else(|| tok.strip_suffix("grad"))
        .or_else(|| tok.strip_suffix("rad"))
        .or_else(|| tok.strip_suffix("turn"))
        .unwrap_or(tok);
    num.parse::<f64>().ok().is_some_and(f64::is_finite)
}

fn is_color_string(s: &str) -> bool {
    if normalize_hex_color(s).is_some() {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return split_color_args(inner).is_some_and(|(channels, alpha)| {
            channels.iter().all(|c| is_valid_rgb_channel(c)) && alpha.is_none_or(is_valid_alpha)
        });
    }
    if let Some(inner) = lower
        .strip_prefix("hsl(")
        .or_else(|| lower.strip_prefix("hsla("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return split_color_args(inner).is_some_and(|(channels, alpha)| {
            is_valid_hue(channels[0])
                && is_valid_percent(channels[1])
                && is_valid_percent(channels[2])
                && alpha.is_none_or(is_valid_alpha)
        });
    }
    false
}

fn extract_link_host(s: &str) -> Option<String> {
    if s.chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let (scheme, rest) = s.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(s).ok()?;
    let host = url.host_str()?;
    let sanitized = cast_core::sanitize_bidi_and_controls(host);
    (!sanitized.is_empty()).then_some(sanitized)
}

/// Recheck the decrypted item: the history preview can be truncated.
pub fn contextual_copy(action: &str, text: &str) -> Option<String> {
    let value = text.trim();
    match (action, classify_preview(text)) {
        ("copy-host", "link") => extract_link_host(value),
        ("copy-filename", "file") => {
            let name = value
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()?;
            (!matches!(name, "" | "." | ".." | "~") && !name.ends_with(':'))
                .then(|| name.to_owned())
        }
        ("copy-hex", "color") => {
            let mut hex = normalize_hex_color(value)?;
            match value.len() {
                5 => hex.push_str(&value[4..].repeat(2).to_ascii_uppercase()),
                9 => hex.push_str(&value[7..].to_ascii_uppercase()),
                _ => {}
            }
            Some(hex)
        }
        ("copy-trimmed", "text") if !value.is_empty() && value != text && !text.contains('\0') => {
            Some(value.into())
        }
        _ => None,
    }
}

fn is_file_path(s: &str) -> bool {
    if s.starts_with('/') && !s.starts_with("//") && s.len() > 1 {
        return true;
    }
    if s.starts_with("~/") && s.len() > 2 {
        return true;
    }
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

pub fn classify_preview(preview: &str) -> &'static str {
    if preview.starts_with("\0PNG ") {
        return "image";
    }
    let trimmed = preview.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.contains('\r')
        || trimmed.contains('\0')
    {
        return "text";
    }
    if is_color_string(trimmed) {
        return "color";
    }
    if extract_link_host(trimmed).is_some() {
        return "link";
    }
    if is_file_path(trimmed) {
        return "file";
    }
    "text"
}

impl BuiltinPlugin for Clipboard {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Clipboard History",
            "Search encrypted clipboard history",
            COMMANDS
                .into_iter()
                .map(|(id, title, _, _)| CommandContribution {
                    id: id.into(),
                    title: title.into(),
                    subtitle: None,
                    mode: if id == "history" {
                        CommandMode::View
                    } else {
                        CommandMode::NoView
                    },
                    keywords: vec!["paste".into()],
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                })
                .collect(),
        )
    }

    fn search_filter(&self) -> Option<ListFilter> {
        Some(filter_options())
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        if !self.0 {
            return vec![];
        }
        COMMANDS
            .into_iter()
            .map(|(id, title, description, op)| CatalogEntry {
                stable_key: StableCommandKey::new(ID, id),
                plugin_id: PluginId::new(ID),
                title: title.into(),
                subtitle: Some(description.into()),
                keywords: if id == "history" {
                    vec!["paste".into(), "copy".into()]
                } else {
                    vec!["sequential paste".into()]
                },
                icon: IconSpec::Symbol("clipboard".into()),
                category: "Utilities".into(),
                priority: if id == "history" { 5 } else { 3 },
                actions: vec![action(
                    op,
                    if op == "open" {
                        "Show Clipboard History"
                    } else {
                        title
                    },
                    Some("Enter"),
                )],
                payload: BTreeMap::new(),
            })
            .collect()
    }

    fn execute(
        &self,
        _: &StableCommandKey,
        _: &str,
        _: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        PluginActionOutcome::Error("Clipboard requires an interactive launcher session".into())
    }
}

fn format_timestamp_in_tz(epoch: i64, tz: jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_second(epoch)
        .ok()
        .map(|ts| {
            let local = ts.to_zoned(tz);
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                local.year(),
                local.month(),
                local.day(),
                local.hour(),
                local.minute()
            )
        })
        .unwrap_or_else(|| "Unknown date".into())
}

pub fn row(
    uid: [u8; 16],
    preview: &str,
    source: Option<&str>,
    epoch: i64,
    pinned: bool,
) -> ListItem {
    row_with_default(uid, preview, source, epoch, pinned, false)
}

pub fn row_with_default(
    uid: [u8; 16],
    preview: &str,
    source: Option<&str>,
    epoch: i64,
    pinned: bool,
    copy_default: bool,
) -> ListItem {
    history_row(uid, preview, source, epoch, pinned, copy_default, true)
}

pub fn history_row(
    uid: [u8; 16],
    preview: &str,
    source: Option<&str>,
    epoch: i64,
    pinned: bool,
    copy_default: bool,
    recognize_types: bool,
) -> ListItem {
    let id = format!("{:032x}", u128::from_be_bytes(uid));
    let timestamp = format_timestamp_in_tz(epoch, jiff::tz::TimeZone::system());
    let kind = if recognize_types || preview.starts_with("\0PNG ") {
        classify_preview(preview)
    } else {
        "text"
    };
    let image = kind == "image";
    let mut actions = if copy_default {
        vec![
            action("copy", "Copy", Some("Enter")),
            action("paste", "Paste", Some("Mod+Enter")),
        ]
    } else {
        vec![
            action("paste", "Paste", Some("Enter")),
            action("copy", "Copy", Some("Mod+Enter")),
        ]
    };
    if image {
        actions.push(action("ocr", "Extract Text (OCR)", None));
    } else {
        if recognize_types {
            let (id, title) = match kind {
                "link" => ("copy-host", "Copy Hostname"),
                "file" => ("copy-filename", "Copy File Name"),
                "color" => ("copy-hex", "Copy Expanded Hex Color"),
                _ => ("copy-trimmed", "Copy Without Surrounding Whitespace"),
            };
            if contextual_copy(id, preview).is_some() {
                actions.push(action(id, title, None));
            }
        }
        actions.push(action("plain", "Paste as Plain Text", None));
        actions.push(action("preview", "View Full Text", None));
    }
    actions.extend([
        if pinned {
            action("unpin", "Unpin", None)
        } else {
            action("pin", "Pin", None)
        },
        action("delete", "Delete Item", None),
        action("clear", "Clear Unpinned History", None),
    ]);
    let title = preview
        .trim_start_matches('\0')
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(100)
        .collect::<String>();

    let icon = if pinned {
        IconSpec::Symbol("pin".into())
    } else {
        match kind {
            "image" => IconSpec::Symbol("image".into()),
            "color" => match normalize_hex_color(preview) {
                Some(accent) => IconSpec::Badge {
                    text: "■".into(),
                    accent,
                },
                None => IconSpec::Symbol("palette".into()),
            },
            "link" => IconSpec::Symbol("link".into()),
            "file" => IconSpec::Symbol("file-text".into()),
            _ => IconSpec::Symbol("clipboard".into()),
        }
    };

    let mut accessories = Vec::new();
    if kind == "link"
        && let Some(host) = extract_link_host(preview.trim())
    {
        accessories.push(Accessory {
            text: host,
            tag: true,
        });
    }

    ListItem {
        id: ItemId(id.clone()),
        stable_key: StableCommandKey::new(ID, &id),
        title: if image {
            format!(
                "Image ({})",
                cast_core::sanitize_bidi_and_controls(title.trim_start_matches("PNG "))
            )
        } else if title.is_empty() {
            "Whitespace".into()
        } else {
            cast_core::sanitize_bidi_and_controls(&title)
        },
        subtitle: Some(format!(
            "{} · {timestamp}",
            cast_core::sanitize_bidi_and_controls(source.unwrap_or("Unknown source"))
        )),
        icon,
        accessories,
        actions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_formats_local_timestamp_without_utc_and_handles_out_of_range() {
        // 2023-11-14 22:13:20 UTC
        let epoch = 1_700_000_000;
        let mst = jiff::tz::TimeZone::fixed(jiff::tz::offset(-7));
        assert_eq!(format_timestamp_in_tz(epoch, mst), "2023-11-14 15:13");
        let ist =
            jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(5 * 3600 + 1800).unwrap());
        assert_eq!(format_timestamp_in_tz(epoch, ist), "2023-11-15 03:43");

        let item = row([0x11; 16], "hello", Some("Safari"), epoch, false);
        let subtitle = item.subtitle.expect("subtitle");
        assert!(subtitle.starts_with("Safari · "), "got {subtitle}");
        assert!(
            !subtitle.contains("UTC"),
            "unexpected UTC suffix: {subtitle}"
        );
        let expected = format_timestamp_in_tz(epoch, jiff::tz::TimeZone::system());
        assert_eq!(subtitle.strip_prefix("Safari · "), Some(expected.as_str()));

        let bad = row([0x22; 16], "hello", None, i64::MAX, false);
        assert_eq!(
            bad.subtitle.as_deref(),
            Some("Unknown source · Unknown date")
        );
        assert_eq!(bad.actions[0].id.0, "paste");
        assert_eq!(bad.actions[1].id.0, "copy");

        let copy_first = row_with_default([0x33; 16], "hello", None, epoch, false, true);
        assert_eq!(copy_first.actions[0].id.0, "copy");
        assert_eq!(copy_first.actions[0].shortcut.as_deref(), Some("Enter"));
        assert_eq!(copy_first.actions[1].id.0, "paste");
        assert_eq!(copy_first.actions[1].shortcut.as_deref(), Some("Mod+Enter"));
    }

    #[test]
    fn filter_options_returns_expected_types_with_all_selected() {
        let filter = filter_options();
        assert_eq!(filter.selected, "all");
        let pairs: Vec<(&str, &str)> = filter
            .options
            .iter()
            .map(|o| (o.id.as_str(), o.label.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("all", "All Types"),
                ("text", "Text"),
                ("image", "Images"),
                ("link", "Links"),
                ("color", "Colors"),
                ("file", "Files"),
            ]
        );
    }

    #[test]
    fn classify_preview_distinguishes_all_types() {
        assert_eq!(classify_preview("\0PNG 800x600\nJ:24:12:AAAA"), "image");
        assert_eq!(classify_preview("#f50"), "color");
        assert_eq!(classify_preview("#FF5733"), "color");
        assert_eq!(classify_preview("rgb(12, 34, 56)"), "color");
        assert_eq!(classify_preview("hsl(210deg, 50%, 40%)"), "color");
        assert_eq!(classify_preview("https://docs.rs/gpui/latest/"), "link");
        assert_eq!(classify_preview("http://localhost:8080/health"), "link");
        assert_eq!(classify_preview("/usr/local/bin/aerocast"), "file");
        assert_eq!(classify_preview("~/Documents/notes.md"), "file");
        assert_eq!(classify_preview("C:\\Users\\demo\\file.txt"), "file");
        assert_eq!(classify_preview("just some plain text"), "text");
        assert_eq!(classify_preview("https://example.com\nsecond line"), "text");
        assert_eq!(classify_preview("   "), "text");
    }

    #[test]
    fn transformed_copies_validate_full_values_and_preserve_alpha() {
        assert_eq!(
            contextual_copy("copy-hex", "#abc8").as_deref(),
            Some("#AABBCC88")
        );
        assert_eq!(
            contextual_copy("copy-filename", r"C:\dir\a.txt").as_deref(),
            Some("a.txt")
        );
        assert_eq!(
            contextual_copy("copy-trimmed", " x \n").as_deref(),
            Some("x")
        );
        assert_eq!(
            contextual_copy("copy-host", "https://example.org/x").as_deref(),
            Some("example.org")
        );
        for bad in [
            "https://user@example.org",
            "javascript:x",
            "https://a/\nother",
            "\0PNG x",
        ] {
            assert!(contextual_copy("copy-host", bad).is_none());
        }
        let plain = history_row([0; 16], "#abc", None, 0, false, true, false);
        assert!(!plain.actions.iter().any(|a| a.id.0 == "copy-hex"));
    }

    #[test]
    fn row_renders_color_swatch_link_accessory_and_image_ocr_action() {
        let epoch = 1_700_000_000;

        let short_hex = row([0x01; 16], "#f5a", Some("Figma"), epoch, false);
        assert_eq!(
            short_hex.icon,
            IconSpec::Badge {
                text: "■".into(),
                accent: "#FF55AA".into(),
            }
        );

        let full_hex = row([0x02; 16], "#3b82f6", Some("Figma"), epoch, false);
        assert_eq!(
            full_hex.icon,
            IconSpec::Badge {
                text: "■".into(),
                accent: "#3B82F6".into(),
            }
        );

        let link = row(
            [0x03; 16],
            "https://docs.rs/gpui/latest/",
            Some("Arc"),
            epoch,
            false,
        );
        assert_eq!(link.icon, IconSpec::Symbol("link".into()));
        let plain = history_row(
            [0x03; 16],
            "https://docs.rs/gpui/latest/",
            None,
            epoch,
            false,
            false,
            false,
        );
        assert_eq!(plain.icon, IconSpec::Symbol("clipboard".into()));
        assert!(plain.accessories.is_empty());
        assert_eq!(
            link.accessories,
            vec![Accessory {
                text: "docs.rs".into(),
                tag: true,
            }]
        );

        let file = row([0x04; 16], "/tmp/report.pdf", Some("Finder"), epoch, false);
        assert_eq!(file.icon, IconSpec::Symbol("file-text".into()));

        let text = row([0x05; 16], "hello world", Some("Notes"), epoch, false);
        assert_eq!(text.icon, IconSpec::Symbol("clipboard".into()));
        assert!(!text.actions.iter().any(|a| a.id.0 == "ocr"));

        let pinned_color = row([0x06; 16], "#112233", Some("Figma"), epoch, true);
        assert_eq!(pinned_color.icon, IconSpec::Symbol("pin".into()));

        let image = row([0x07; 16], "\0PNG 640x480", Some("Preview"), epoch, false);
        assert_eq!(image.icon, IconSpec::Symbol("image".into()));
        let ocr = image
            .actions
            .iter()
            .find(|a| a.id.0 == "ocr")
            .expect("image row must expose ocr action");
        assert_eq!(ocr.title, "Extract Text (OCR)");
        assert!(!image.actions.iter().any(|a| a.id.0 == "plain"));
    }
}
