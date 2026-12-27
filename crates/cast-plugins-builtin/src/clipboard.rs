use super::*;

pub const ID: &str = "builtin.clipboard";
pub struct Clipboard(pub bool);

fn action(id: &str, title: &str, key: Option<&str>) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: key.map(str::to_owned),
        destructive: matches!(id, "delete" | "clear"),
        section: None,
    }
}

impl BuiltinPlugin for Clipboard {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            "Clipboard History",
            "Search encrypted clipboard history",
            vec![CommandContribution {
                id: "history".into(),
                title: "Clipboard History".into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: vec!["paste".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }
    fn root_items(&self) -> Vec<CatalogEntry> {
        if !self.0 {
            return vec![];
        }
        vec![CatalogEntry {
            stable_key: StableCommandKey::new(ID, "history"),
            plugin_id: PluginId::new(ID),
            title: "Clipboard History".into(),
            subtitle: Some("Search previous copies".into()),
            keywords: vec!["paste".into(), "copy".into()],
            icon: IconSpec::Emoji("📋".into()),
            category: "Utilities".into(),
            priority: 5,
            actions: vec![action("open", "Show Clipboard History", Some("Enter"))],
            payload: BTreeMap::new(),
        }]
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
    let id = format!("{:032x}", u128::from_be_bytes(uid));
    let timestamp = format_timestamp_in_tz(epoch, jiff::tz::TimeZone::system());
    let image = preview.starts_with("\0PNG ");
    let mut actions = vec![
        action("paste", "Paste", Some("Enter")),
        action("copy", "Copy", Some("Mod+Enter")),
    ];
    if !image {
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
    ListItem {
        id: ItemId(id.clone()),
        stable_key: StableCommandKey::new(ID, &id),
        title: if title.is_empty() {
            "Whitespace".into()
        } else {
            cast_core::sanitize_bidi_and_controls(&title)
        },
        subtitle: Some(format!(
            "{} · {timestamp}",
            cast_core::sanitize_bidi_and_controls(source.unwrap_or("Unknown source"))
        )),
        icon: IconSpec::Emoji(
            if pinned {
                "📌"
            } else if image {
                "🖼"
            } else {
                "📋"
            }
            .into(),
        ),
        accessories: vec![],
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
        let ist = jiff::tz::TimeZone::fixed(
            jiff::tz::Offset::from_seconds(5 * 3600 + 1800).unwrap(),
        );
        assert_eq!(format_timestamp_in_tz(epoch, ist), "2023-11-15 03:43");

        let item = row([0x11; 16], "hello", Some("Safari"), epoch, false);
        let subtitle = item.subtitle.expect("subtitle");
        assert!(subtitle.starts_with("Safari · "), "got {subtitle}");
        assert!(!subtitle.contains("UTC"), "unexpected UTC suffix: {subtitle}");
        let expected = format_timestamp_in_tz(epoch, jiff::tz::TimeZone::system());
        assert_eq!(subtitle.strip_prefix("Safari · "), Some(expected.as_str()));

        let bad = row([0x22; 16], "hello", None, i64::MAX, false);
        assert_eq!(
            bad.subtitle.as_deref(),
            Some("Unknown source · Unknown date")
        );
    }
}
