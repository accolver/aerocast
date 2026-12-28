//! Local, keyboard-driven appearance editor. Only explicit activation writes settings.
use super::*;
use toml_edit::{DocumentMut, Item};

const ID: &str = "builtin.themes";
const HINT: &str = "Choose a theme or type accent #147D75, font Inter, size 16…";
const COLORS: &[&str] = &[
    "accent",
    "background",
    "text",
    "muted",
    "selection",
    "panel",
    "border",
];
const PRESETS: &[(&str, &str, &str)] = &[
    ("dark", "Midnight blue and indigo", "#312E81"),
    ("light", "Porcelain and cobalt", "#2453AE"),
    ("forest", "Pine and sea glass", "#62DDB3"),
    ("plum", "Aubergine and lilac", "#E0AEFF"),
];

struct Themes {
    profile: cast_platform::OsProfile,
    preset: String,
    prefs: BTreeMap<String, String>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Themes {
        profile: backend.profile(),
        preset: config.general.theme.clone(),
        prefs: config
            .plugin_overrides
            .get(ID)
            .map(|p| p.preferences.clone())
            .unwrap_or_default(),
    })
}

fn entry(action: &str, title: &str, subtitle: &str, accent: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "editor"),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        category: "Command".into(),
        keywords: vec![
            "themes".into(),
            "appearance".into(),
            "colors".into(),
            "font".into(),
            "density".into(),
        ],
        priority: 10,
        icon: IconSpec::Badge {
            text: "Aa".into(),
            accent: accent.into(),
        },
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: if action == "edit" {
                "Open Theme Editor"
            } else {
                "Apply Changes"
            }
            .into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::new(),
    }
}

fn validate(field: &str, input: &str) -> Result<(), String> {
    let valid = match field {
        "preset" => PRESETS.iter().any(|p| p.0 == input),
        "density" => matches!(input, "compact" | "normal" | "spacious"),
        "size" => input.parse::<u8>().is_ok_and(|s| (13..=19).contains(&s)),
        "font" => {
            !input.trim().is_empty() && input.len() <= 80 && !input.chars().any(char::is_control)
        }
        "reset" => input == "all",
        key if COLORS.contains(&key) => {
            input.len() == 7
                && input.starts_with('#')
                && input[1..].bytes().all(|b| b.is_ascii_hexdigit())
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("Use #RRGGBB, an installed font name, size 13–19 or density compact, normal or spacious.".into())
    }
}

fn table<'a>(parent: &'a mut Item, key: &str) -> Result<&'a mut Item, String> {
    let child = if parent.is_inline_table() {
        Item::Value(toml_edit::InlineTable::new().into())
    } else {
        let mut t = toml_edit::Table::new();
        t.set_implicit(true);
        Item::Table(t)
    };
    let item = parent
        .as_table_like_mut()
        .ok_or("Invalid parent table")?
        .entry(key)
        .or_insert(child);
    if !item.is_table_like() {
        return Err(format!("Expected a table for {key}"));
    }
    Ok(item)
}

fn write_scalar(table: &mut dyn toml_edit::TableLike, key: &str, raw: &str) {
    let mut next = toml_edit::Value::from(raw);
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *next.decor_mut() = old.decor().clone();
    }
    table.insert(key, Item::Value(next));
}

fn os_prefs_has(doc: &DocumentMut, family: &str, key: &str) -> bool {
    doc.get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| os.get("plugins"))
        .and_then(|p| p.get(ID))
        .and_then(|p| p.get("preferences"))
        .and_then(|p| p.get(key))
        .is_some()
}

fn apply(doc: &mut DocumentMut, family: &str, field: &str, input: &str) -> Result<(), String> {
    validate(field, input)?;
    if matches!(field, "preset" | "reset") {
        let theme_in_os = doc
            .get("os")
            .and_then(|os| os.get(family))
            .and_then(|os| os.get("general"))
            .and_then(|g| g.get("theme"))
            .is_some();
        let root = if theme_in_os {
            &mut doc["os"][family]
        } else {
            doc.as_item_mut()
        };
        let general = table(root, "general")?
            .as_table_like_mut()
            .ok_or("Invalid general table")?;
        write_scalar(
            general,
            "theme",
            if field == "reset" { "dark" } else { input },
        );
    }
    if matches!(field, "preset" | "reset") {
        let keys: &[&str] = if field == "reset" {
            &[
                "accent",
                "background",
                "text",
                "muted",
                "selection",
                "panel",
                "border",
                "density",
                "font",
                "size",
            ]
        } else {
            COLORS
        };
        for target_os in [false, true] {
            if target_os
                && doc
                    .get("os")
                    .and_then(|os| os.get(family))
                    .and_then(|os| os.get("plugins"))
                    .and_then(|p| p.get(ID))
                    .and_then(|p| p.get("preferences"))
                    .is_none()
            {
                continue;
            }
            let root = if target_os {
                &mut doc["os"][family]
            } else {
                doc.as_item_mut()
            };
            let plugins = table(root, "plugins")?;
            let prefs = table(table(plugins, ID)?, "preferences")?
                .as_table_like_mut()
                .ok_or("Invalid preferences table")?;
            for key in keys {
                prefs.remove(key);
            }
        }
    } else if field == "font" && input.eq_ignore_ascii_case("system") {
        let has_os = os_prefs_has(doc, family, field);
        for target_os in [false, true] {
            if target_os && !has_os {
                continue;
            }
            let root = if target_os {
                &mut doc["os"][family]
            } else {
                doc.as_item_mut()
            };
            let plugins = table(root, "plugins")?;
            let prefs = table(table(plugins, ID)?, "preferences")?
                .as_table_like_mut()
                .ok_or("Invalid preferences table")?;
            prefs.remove(field);
        }
    } else {
        let root = if os_prefs_has(doc, family, field) {
            &mut doc["os"][family]
        } else {
            doc.as_item_mut()
        };
        let plugins = table(root, "plugins")?;
        let prefs = table(table(plugins, ID)?, "preferences")?
            .as_table_like_mut()
            .ok_or("Invalid preferences table")?;
        write_scalar(prefs, field, input);
    }
    Ok(())
}

impl Themes {
    fn command(&self) -> CatalogEntry {
        entry(
            "edit",
            "Theme Editor",
            &format!("{} · Colors, fonts and density", self.preset),
            "#6366F1",
        )
    }

    fn row(&self, field: &str, input: &str, hint: &str) -> CatalogEntry {
        let current = match field {
            "preset" => self.preset == input && !COLORS.iter().any(|k| self.prefs.contains_key(*k)),
            _ => self.prefs.get(field).is_some_and(|s| s == input),
        };
        let mut title = if field == "reset" {
            "Reset theme".into()
        } else {
            format!("{field} {input}")
        };
        title[..1].make_ascii_uppercase();
        let accent = if COLORS.contains(&field) {
            input
        } else {
            PRESETS
                .iter()
                .find(|p| field == "preset" && p.0 == input)
                .map_or("#6366F1", |p| p.2)
        };
        let subtitle = if current {
            "Current".into()
        } else if let Some(previous) = self.prefs.get(field) {
            format!("Current: {previous} · {hint}")
        } else {
            hint.into()
        };
        let mut row = entry("apply", &title, &subtitle, accent);
        row.payload = BTreeMap::from([
            ("field".into(), field.into()),
            ("value".into(), input.into()),
        ]);
        row
    }
}

impl BuiltinPlugin for Themes {
    fn manifest(&self) -> PluginManifest {
        let cmd = self.command();
        builtin_manifest(
            ID,
            "Themes",
            "Customize the launcher",
            vec![CommandContribution {
                id: "editor".into(),
                title: cmd.title,
                subtitle: cmd.subtitle,
                keywords: cmd.keywords,
                mode: CommandMode::View,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![self.command()]
    }
    fn search_on_empty(&self) -> bool {
        true
    }
    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &StableCommandKey::new(ID, "editor") && action == "edit").then_some(HINT)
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
        if let Some((key, input)) = query.split_once(char::is_whitespace) {
            let key = key.to_ascii_lowercase();
            let input = input.trim();
            if key == "font" || key == "size" || COLORS.contains(&key.as_str()) {
                validate(&key, input)?;
                return Ok(vec![self.row(&key, input, "Press Enter to apply")]);
            }
        }
        let q = query.to_ascii_lowercase();
        let mut rows = vec![];
        for &(preset, description, _) in PRESETS {
            rows.push(self.row("preset", preset, description));
        }
        for density in ["compact", "normal", "spacious"] {
            rows.push(self.row("density", density, "Result row spacing"));
        }
        rows.push(self.row(
            "font",
            "system",
            "Use system font or type font followed by a family",
        ));
        for size in ["14", "16", "18"] {
            rows.push(self.row("size", size, "Type size followed by 13–19"));
        }
        for (field, color) in COLORS.iter().zip([
            "#5C56D7", "#131B27", "#F0F7FF", "#A3B6CC", "#293952", "#192337", "#41506A",
        ]) {
            rows.push(self.row(field, color, "Type a custom #RRGGBB after the color name"));
        }
        rows.push(self.row(
            "reset",
            "all",
            "Restore dark, system font and normal spacing",
        ));
        Ok(rows
            .into_iter()
            .filter(|r| {
                r.title.to_ascii_lowercase().contains(&q)
                    || ("colors".starts_with(&q) && COLORS.contains(&r.payload["field"].as_str()))
            })
            .take(limit)
            .collect())
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if let Some(hint) = self.search_placeholder(key, action) {
            return PluginActionOutcome::PushSearch {
                placeholder: hint.into(),
            };
        }
        if action == "apply"
            && key == &StableCommandKey::new(ID, "editor")
            && let (Some(field), Some(input)) = (payload.get("field"), payload.get("value"))
        {
            let family = self.profile.family();
            return super::config_edit::edit_config_for(self.profile, |doc| {
                apply(doc, family, field, input)
            });
        }
        PluginActionOutcome::Error("Unknown theme action".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_preserves_family_names_and_rejects_invalid_edits() {
        let editor = Themes {
            profile: cast_platform::OsProfile::LinuxX11,
            preset: "dark".into(),
            prefs: BTreeMap::new(),
        };
        assert_eq!(editor.search("", 3, &|| false).unwrap().len(), 3);
        assert!(editor.search("", 3, &|| true).unwrap().is_empty());
        let rows = editor.search("font IBM Plex Sans", 1, &|| false).unwrap();
        assert_eq!(rows[0].payload["value"], "IBM Plex Sans");
        for q in ["accent #ZZ9999", "text #abc", "size 20", "font A\nB"] {
            assert!(editor.search(q, 1, &|| false).is_err());
        }
    }

    #[test]
    fn custom_swatch_round_trips_through_an_empty_config() {
        let editor = Themes {
            profile: cast_platform::OsProfile::LinuxX11,
            preset: "dark".into(),
            prefs: BTreeMap::new(),
        };
        let row = editor
            .search("accent #80BBAA", 1, &|| false)
            .unwrap()
            .remove(0);
        assert!(matches!(row.icon, IconSpec::Badge { accent, .. } if accent == "#80BBAA"));
        let mut doc = DocumentMut::new();
        apply(&mut doc, "linux", &row.payload["field"], &row.payload["value"]).unwrap();
        let cfg =
            AeroCastConfig::parse_for_profile(&doc.to_string(), cast_platform::OsProfile::LinuxX11)
                .unwrap();
        assert_eq!(cfg.plugin_overrides[ID].preferences["accent"], "#80BBAA");
    }

    #[test]
    fn preset_only_replaces_colors_and_reset_preserves_other_preferences() {
        let mut doc: DocumentMut =
            "[plugins.\"builtin.themes\"]\npreferences = { other = 'keep' }\n"
                .parse()
                .unwrap();
        apply(&mut doc, "linux", "font", "Fira Sans").unwrap();
        apply(&mut doc, "linux", "accent", "#0011ff").unwrap();
        apply(&mut doc, "linux", "preset", "forest").unwrap();
        let saved: toml::Value = toml::from_str(&doc.to_string()).unwrap();
        assert_eq!(saved["general"]["theme"].as_str(), Some("forest"));
        let prefs = &saved["plugins"][ID]["preferences"];
        assert_eq!(prefs["font"].as_str(), Some("Fira Sans"));
        assert!(prefs.get("accent").is_none());
        apply(&mut doc, "linux", "reset", "all").unwrap();
        let saved: toml::Value = toml::from_str(&doc.to_string()).unwrap();
        assert_eq!(
            saved["plugins"][ID]["preferences"]
                .as_table()
                .unwrap()
                .len(),
            1
        );
        assert!(apply(&mut doc, "linux", "enabled", "false").is_err());
    }

    #[test]
    fn theme_edits_update_active_os_layer_and_preserve_comments() {
        let mut doc: DocumentMut = r##"
[os.macos.general]
theme = "light" # keep comment
[os.macos.plugins."builtin.themes".preferences]
accent = "#112233" # keep accent
"##
        .parse()
        .unwrap();
        apply(&mut doc, "macos", "accent", "#445566").unwrap();
        apply(&mut doc, "macos", "preset", "plum").unwrap();
        let text = doc.to_string();
        assert!(text.contains("# keep comment"));
        let cfg =
            AeroCastConfig::parse_for_profile(&text, cast_platform::OsProfile::Macos).unwrap();
        assert_eq!(cfg.general.theme, "plum");
        assert!(!cfg.plugin_overrides[ID].preferences.contains_key("accent"));
    }
}
