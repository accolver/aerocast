use super::*;

pub(super) fn rows(config: &AeroCastConfig, profile: cast_platform::OsProfile) -> Vec<Setting> {
    let c = &config.clipboard;
    let s = &config.snippets;
    let defaults = cast_config::default_excluded_apps(profile);
    let mut blocked = if c.use_default_excluded_apps {
        defaults.clone()
    } else {
        vec![]
    };
    blocked.extend(c.allow_apps.iter().map(|a| a.to_ascii_lowercase()));
    let setting = |path, title, kind| Setting { path, title, kind };
    vec![
        setting(
            "clipboard.enabled",
            "Clipboard History",
            Kind::Toggle(c.enabled),
        ),
        setting(
            "clipboard.default-action",
            "Clipboard Default Action",
            Kind::Choice(c.default_action.clone(), &["copy", "paste"]),
        ),
        setting(
            "clipboard.retention-days",
            "Retention Days",
            Kind::Limit(
                c.retention_days as usize,
                1,
                u32::MAX as usize,
                &[1, 7, 14, 30, 90, 365],
                "Type “retention 14” to keep unpinned items for 14 days.",
            ),
        ),
        setting(
            "clipboard.max-items",
            "Max Items",
            Kind::Limit(
                c.max_items,
                2,
                10_000,
                &[100, 500, 1000, 5000, 10000],
                "Type “max items 500” for a limit of 2–10,000.",
            ),
        ),
        setting(
            "clipboard.max-item-mb",
            "Max Item Size (MB)",
            Kind::Limit(
                c.max_item_mb,
                1,
                c.max_total_mb.min(50),
                &[1, 5, 10, 25, 50],
                "Type “item size 5” for 1–50 MB, up to the total limit.",
            ),
        ),
        setting(
            "clipboard.max-total-mb",
            "Max Total Size (MB)",
            Kind::Limit(
                c.max_total_mb,
                c.max_item_mb.max(10),
                1024,
                &[10, 50, 100, 250, 500, 1024],
                "Type “total size 250” for 10–1,024 MB, at least the item limit.",
            ),
        ),
        setting(
            "clipboard.allow-unknown-source",
            "Allow Unknown Sources",
            Kind::Toggle(c.allow_unknown_source),
        ),
        setting(
            "clipboard.excluded-apps",
            "Excluded Apps",
            Kind::Exclusions(c.excluded_apps.clone(), blocked),
        ),
        setting(
            "clipboard.recognize-types",
            "Recognize Links, Colors and Files",
            Kind::Toggle(c.recognize_types),
        ),
        #[cfg(target_os = "macos")]
        setting(
            "clipboard.auto-ocr",
            "Automatic Text Recognition (OCR)",
            Kind::Toggle(c.auto_ocr),
        ),
        setting(
            "snippets.auto-expand",
            "Auto-Expand Keywords",
            Kind::Toggle(s.auto_expand),
        ),
        setting(
            "snippets.expand-trigger",
            "Expansion Trigger",
            Kind::Choice(s.expand_trigger.clone(), &["delimiter", "immediate"]),
        ),
        setting(
            "snippets.word-boundary",
            "Keyword Word Boundary",
            Kind::Choice(s.word_boundary.clone(), &["exact", "word", "anywhere"]),
        ),
        setting(
            "snippets.expand-delay-ms",
            "Expansion Delay (ms)",
            Kind::Limit(
                s.expand_delay_ms.into(),
                0,
                2000,
                &[0, 100, 250, 500, 1000, 2000],
                "Wait after a keyword match. Type “expansion delay 150” for 0–2,000 ms.",
            ),
        ),
        setting(
            "snippets.paste-on-expand",
            "Paste on Expansion",
            Kind::Toggle(s.paste_on_expand),
        ),
        setting(
            "snippets.expand-excluded-apps",
            "Expansion Excluded Apps",
            Kind::Exclusions(s.expand_excluded_apps.clone(), defaults),
        ),
    ]
}

fn valid(app: &str) -> bool {
    !app.is_empty() && app.trim() == app && app.len() <= 256 && !app.chars().any(char::is_control)
}

pub(super) fn exclusions(
    path: &str,
    apps: &[String],
    blocked: &[String],
    input: &str,
) -> Option<(String, &'static str, Vec<ActionNode>)> {
    let hint = if path.starts_with("clipboard.") {
        "Type “clipboard +app.id” to exclude an app. Built-in protections are separate."
    } else {
        "Type “snippets +app.id” to skip keyword expansion. Password managers are always excluded."
    };
    let custom: Vec<_> = apps.iter().filter(|app| !blocked.contains(app)).collect();
    let actions = if input.is_empty() {
        let mut actions = vec![action("open", "Open Configuration File")];
        actions.extend(
            custom
                .iter()
                .map(|app| action(&format!("remove:{app}"), &format!("Remove {app}"))),
        );
        actions
    } else {
        let app = input.strip_prefix('+')?;
        if !valid(app) || apps.iter().chain(blocked).any(|a| a == app) {
            return None;
        }
        vec![action(&format!("add:{app}"), &format!("Exclude {app}"))]
    };
    Some((format!("{} custom", custom.len()), hint, actions))
}

// Arrays merge additively across layers. Edit the most specific matching array
// in the fresh document, never serialize the merged list (which includes defaults).
pub(super) fn edit_apps(
    doc: &mut DocumentMut,
    family: &str,
    path: &str,
    apps: &[String],
    blocked: &[String],
    action: &str,
) -> Result<(), String> {
    let (section, key) = path.split_once('.').unwrap();
    let (op, app) = action.split_once(':').ok_or("Invalid exclusion")?;
    if blocked.iter().any(|a| a.eq_ignore_ascii_case(app)) {
        return Err("Check built-in exclusions and allow-apps".into());
    }
    let root = doc.as_item_mut();
    let local = root
        .get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| os.get(section))
        .and_then(|s| s.get(key));
    let remove = op == "remove" && apps.iter().any(|a| a == app);
    let add = op == "add" && valid(app) && !apps.iter().any(|a| a.eq_ignore_ascii_case(app));
    if !remove && !add {
        return Err("Invalid exclusion".into());
    }
    let matches = |v: &Value| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(app));
    let layer = if local.is_some_and(|v| add || v.as_array().is_some_and(|a| a.iter().any(matches)))
    {
        &mut root["os"][family]
    } else {
        root
    };
    let section = layer
        .as_table_like_mut()
        .ok_or("Invalid layer")?
        .entry(section)
        .or_insert(Item::Table(Table::new()));
    let list = section
        .as_table_like_mut()
        .ok_or("Invalid section")?
        .entry(key)
        .or_insert(Item::Value(Value::Array(toml_edit::Array::new())))
        .as_array_mut()
        .ok_or("Expected an app list")?;
    if remove {
        list.retain(|v| !matches(v));
    } else if !list.iter().any(matches) {
        list.push(app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile::LinuxX11;

    #[test]
    fn clipboard_settings_validate_limits_and_preserve_layered_exclusions() {
        let src = "[clipboard]\nexcluded-apps=['Base']\nmax-total-mb=15\n\
                   [os.linux.clipboard]\nexcluded-apps=['Editor'] # local\n\
                   [os.macos.clipboard]\nexcluded-apps=['Mac']\n";
        let cfg = AeroCastConfig::parse_for_profile(src, LinuxX11).unwrap();
        let mut doc = src.parse::<DocumentMut>().unwrap();
        let rows = rows(&cfg, LinuxX11);
        let get = |path: &str| rows.iter().find(|s| s.path == path).unwrap();
        assert!(get("clipboard.max-item-mb").row("item size 16").is_none());
        assert!(get("clipboard.max-item-mb").row("item size 15").is_some());
        assert!(get("clipboard.retention-days").value("0").is_err());
        let apps = get("clipboard.excluded-apps");
        assert!(apps.row("clipboard +my editor.exe").is_some());
        let Kind::Exclusions(current, blocked) = &apps.kind else {
            panic!()
        };
        let action = apps.row("clipboard +org.test").unwrap().actions.remove(0);
        for op in [action.id.0.as_str(), "remove:editor"] {
            edit_apps(&mut doc, "linux", apps.path, current, blocked, op).unwrap();
        }
        let text = doc.to_string();
        assert!(text.contains("# local"));
        assert!(text.contains("['Base']"));
        assert!(text.contains("['Mac']"));
        assert!(!text.contains("bitwarden"));
        let updated = AeroCastConfig::parse_for_profile(&text, LinuxX11).unwrap();
        assert!(updated.clipboard.excluded_apps.contains(&"org.test".into()));
        assert!(!updated.clipboard.excluded_apps.contains(&"editor".into()));
    }

    #[test]
    fn snippet_controls_write_only_supported_trigger_boundary_and_delay_values() {
        let cfg = AeroCastConfig::default_for_profile(LinuxX11);
        let controls = rows(&cfg, LinuxX11);
        let mut doc = DocumentMut::new();
        for (path, query, value, invalid) in [
            (
                "snippets.expand-trigger",
                "expansion trigger immediate",
                "immediate",
                "enter",
            ),
            (
                "snippets.word-boundary",
                "word boundary anywhere",
                "anywhere",
                "invalid",
            ),
            (
                "snippets.expand-delay-ms",
                "expansion delay 150",
                "150",
                "2001",
            ),
        ] {
            let control = controls.iter().find(|s| s.path == path).unwrap();
            let row = control.row(query).unwrap();
            assert_eq!(row.actions[0].id.0, format!("set:{value}"));
            control
                .write(&mut doc, "linux", control.value(value).unwrap())
                .unwrap();
            assert!(control.value(invalid).is_err());
        }
        let cfg = AeroCastConfig::parse_for_profile(&doc.to_string(), LinuxX11).unwrap();
        assert_eq!(cfg.snippets.expand_trigger, "immediate");
        assert_eq!(cfg.snippets.word_boundary, "anywhere");
        assert_eq!(cfg.snippets.expand_delay_ms, 150);
        for invalid in [
            "expand-trigger='enter'",
            "word-boundary=false",
            "expand-delay-ms=-1",
            "expand-delay-ms=2001",
        ] {
            assert!(
                AeroCastConfig::parse_for_profile(&format!("[snippets]\n{invalid}"), LinuxX11)
                    .is_err()
            );
        }
    }

    #[test]
    fn clipboard_recognition_and_snippet_paste_are_layered_booleans() {
        let cfg = AeroCastConfig::parse_for_profile(
            "[clipboard]\nauto-ocr=false\nrecognize-types=false\n\
             [os.linux.snippets]\npaste-on-expand=false\n",
            LinuxX11,
        )
        .unwrap();
        assert!(!cfg.clipboard.auto_ocr && !cfg.clipboard.recognize_types);
        assert!(!cfg.snippets.paste_on_expand);
        for path in [
            "clipboard.auto-ocr",
            "clipboard.recognize-types",
            "snippets.paste-on-expand",
        ] {
            assert!(AeroCastConfig::parse_for_profile(&format!("{path}=123"), LinuxX11).is_err());
        }
    }
}
