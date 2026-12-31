//! Local, keyboard-driven appearance editor. Only explicit activation writes settings.
use super::*;
use cast_protocol::appearance::{self, COLORS, PRESETS};
use toml_edit::{DocumentMut, Item};

pub(super) const ID: &str = "builtin.themes";
const HINT: &str = "Choose a theme or type accent #147D75, font Inter, size 16…";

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

pub(super) fn validate(field: &str, input: &str) -> Result<(), String> {
    let valid = match field {
        "preset" => PRESETS.iter().any(|p| p.id == input),
        "light-theme" | "dark-theme" => PRESETS
            .iter()
            .any(|p| p.id == input && p.light == (field == "light-theme")),
        "follow-system" | "compact-favorites" => matches!(input, "on" | "off"),
        "window-mode" => matches!(input, "compact" | "expanded"),
        "interface-size" => matches!(input, "small" | "medium" | "large"),
        "opacity" => appearance::opacity(input).is_some(),
        "glass" => matches!(input, "on" | "off"),
        "density" => matches!(input, "compact" | "normal" | "spacious"),
        "size" => input.parse::<u8>().is_ok_and(|s| (13..=19).contains(&s)),
        "font" => {
            !input.trim().is_empty() && input.len() <= 80 && !input.chars().any(char::is_control)
        }
        "reset" => input == "all",
        key if COLORS.contains(&key) => appearance::color(input).is_some(),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("Use #RRGGBB, opacity 40–100, glass on/off, a font name, size 13–19 or density compact, normal or spacious.".into())
    }
}

pub(super) fn table<'a>(parent: &'a mut Item, key: &str) -> Result<&'a mut Item, String> {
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

pub(super) fn write_scalar(table: &mut dyn toml_edit::TableLike, key: &str, raw: &str) {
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

pub fn preview_theme(
    base_theme: &str,
    base_prefs: Option<&BTreeMap<String, String>>,
    field: &str,
    input: &str,
) -> (String, BTreeMap<String, String>) {
    let mut theme = base_theme.to_owned();
    let mut prefs = base_prefs.cloned().unwrap_or_default();
    if validate(field, input).is_err() {
        return (theme, prefs);
    }
    if field == "preset" || COLORS.contains(&field) {
        prefs.insert("follow-system".into(), "off".into());
    }
    if field == "glass"
        && input == "on"
        && prefs
            .get("opacity")
            .and_then(|s| appearance::opacity(s))
            == Some(100)
    {
        prefs.insert("opacity".into(), "70".into());
    }
    if matches!(field, "preset" | "reset") {
        theme = if field == "reset" {
            "dark".into()
        } else {
            input.to_owned()
        };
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
                "opacity",
                "glass",
                "follow-system",
                "light-theme",
                "dark-theme",
                "window-mode",
                "compact-favorites",
                "interface-size",
            ]
        } else {
            &COLORS
        };
        for key in keys {
            prefs.remove(*key);
        }
    } else if field == "font" && input.eq_ignore_ascii_case("system") {
        prefs.remove("font");
    } else {
        prefs.insert(field.to_owned(), input.to_owned());
    }
    (theme, prefs)
}

pub(super) fn apply(
    doc: &mut DocumentMut,
    family: &str,
    field: &str,
    input: &str,
) -> Result<(), String> {
    validate(field, input)?;
    // Explicit palette edits switch back to the fixed theme, keeping both system choices.
    if (field == "preset" || COLORS.contains(&field))
        && (os_prefs_has(doc, family, "follow-system")
            || doc
                .get("plugins")
                .and_then(|p| p.get(ID))
                .and_then(|p| p.get("preferences"))
                .and_then(|p| p.get("follow-system"))
                .is_some())
    {
        apply(doc, family, "follow-system", "off")?;
    }
    if field == "glass" && input == "on" {
        // A previously saved opaque surface would completely hide the blur.
        let root = if os_prefs_has(doc, family, "opacity") {
            &doc["os"][family]
        } else {
            doc.as_item()
        };
        if root
            .get("plugins")
            .and_then(|p| p.get(ID))
            .and_then(|p| p.get("preferences"))
            .and_then(|p| p.get("opacity"))
            .and_then(Item::as_str)
            .and_then(appearance::opacity)
            == Some(100)
        {
            apply(doc, family, "opacity", "70")?;
        }
    }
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
                "opacity",
                "glass",
                "follow-system",
                "light-theme",
                "dark-theme",
                "window-mode",
                "compact-favorites",
                "interface-size",
            ]
        } else {
            &COLORS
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
        let mut title = if field == "preset" {
            appearance::lookup(input).name.to_owned()
        } else if field == "reset" {
            "Reset theme".into()
        } else {
            format!("{field} {input}")
        };
        title[..1].make_ascii_uppercase();
        let swatch;
        let accent = if COLORS.contains(&field) {
            input
        } else if field == "preset" {
            swatch = format!("#{:06X}", appearance::lookup(input).colors[6]);
            &swatch
        } else {
            "#6366F1"
        };
        let subtitle = if current {
            "Current".into()
        } else if let Some(previous) = self.prefs.get(field) {
            format!("Current: {previous} · {hint}")
        } else {
            hint.into()
        };
        let mut row = entry("apply", &title, &subtitle, accent);
        if field == "preset" {
            row.actions
                .push(settings::action("palette", "Preview Color Palette"));
            row.actions
                .push(settings::action("copy-palette", "Copy Color Palette"));
        }
        if field != "reset" {
            let label = if COLORS.contains(&field) {
                "Copy Hex Color"
            } else {
                "Copy Value"
            };
            row.actions.push(settings::action("copy-value", label));
        }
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
            if matches!(key.as_str(), "font" | "size" | "opacity" | "glass")
                || COLORS.contains(&key.as_str())
            {
                let input = if key == "opacity" {
                    input.strip_suffix('%').unwrap_or(input)
                } else {
                    input
                };
                validate(&key, input)?;
                return Ok(vec![self.row(&key, input, "Press Enter to apply")]);
            }
        }
        let q = query.to_ascii_lowercase();
        let mut rows = vec![];
        for preset in PRESETS {
            rows.push(self.row(
                "preset",
                preset.id,
                if preset.light {
                    "Light theme"
                } else {
                    "Dark theme"
                },
            ));
        }
        rows.push(self.row("opacity", "70", "Type opacity 40–100"));
        for value in ["on", "off"] {
            rows.push(self.row("glass", value, "Blur behind the launcher where supported"));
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
            "#131B27", "#F0F7FF", "#A3B6CC", "#41506A", "#192337", "#293952", "#5C56D7",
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
                    || (r.payload["field"] == "preset"
                        && (r.payload["value"].contains(&q) || q == "preset"))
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
        if key == &StableCommandKey::new(ID, "editor")
            && let (Some(field), Some(input)) = (payload.get("field"), payload.get("value"))
            && validate(field, input).is_ok()
        {
            if action == "copy-value" && field != "reset" {
                return settings::copy_text(input, "Copied theme value");
            }
            if field == "preset" && matches!(action, "palette" | "copy-palette") {
                let preset = appearance::lookup(input);
                let palette = COLORS
                    .iter()
                    .zip(preset.colors.iter())
                    .map(|(name, color)| format!("{name} = \"#{color:06X}\""))
                    .collect::<Vec<_>>()
                    .join("\n");
                if action == "copy-palette" {
                    return settings::copy_text(&palette, "Copied palette");
                }
                return PluginActionOutcome::PushDetailWithActions {
                    title: format!("{} Palette", preset.name),
                    markdown: format!("```toml\n{palette}\n```"),
                    metadata: vec![],
                    actions: vec![
                        settings::action("apply", "Apply Theme"),
                        settings::action("copy-palette", "Copy Color Palette"),
                    ],
                    payload: payload.clone(),
                };
            }
            if action == "apply" {
                let family = self.profile.family();
                return super::config_edit::edit_config_for(self.profile, |doc| {
                    apply(doc, family, field, input)
                });
            }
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
        let preset = editor.row("preset", "forest", "");
        assert!(
            matches!(editor.execute(&preset.stable_key, "palette", &preset.payload, None),
            PluginActionOutcome::PushDetailWithActions { payload, markdown, .. }
                if payload == preset.payload && markdown.contains("accent = \"#"))
        );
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
        apply(
            &mut doc,
            "linux",
            &row.payload["field"],
            &row.payload["value"],
        )
        .unwrap();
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
        apply(&mut doc, "linux", "glass", "on").unwrap();
        apply(&mut doc, "linux", "opacity", "78").unwrap();
        apply(&mut doc, "linux", "accent", "#0011ff").unwrap();
        apply(&mut doc, "linux", "preset", "forest").unwrap();
        let saved: toml::Value = toml::from_str(&doc.to_string()).unwrap();
        assert_eq!(saved["general"]["theme"].as_str(), Some("forest"));
        let prefs = &saved["plugins"][ID]["preferences"];
        assert_eq!(prefs["font"].as_str(), Some("Fira Sans"));
        assert_eq!(prefs["glass"].as_str(), Some("on"));
        assert_eq!(prefs["opacity"].as_str(), Some("78"));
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

    #[test]
    fn enabling_glass_lowers_saved_opaque_surface_but_preserves_custom_opacity() {
        let mut doc: DocumentMut =
            "[plugins.\"builtin.themes\".preferences]\nopacity = \"100\"\n"
                .parse()
                .unwrap();
        apply(&mut doc, "macos", "glass", "on").unwrap();
        let saved: toml::Value = toml::from_str(&doc.to_string()).unwrap();
        assert_eq!(
            saved["plugins"][ID]["preferences"]["opacity"].as_str(),
            Some("70")
        );

        let mut os_doc: DocumentMut =
            "[os.macos.plugins.\"builtin.themes\".preferences]\nopacity = \"100\"\n"
                .parse()
                .unwrap();
        apply(&mut os_doc, "macos", "glass", "on").unwrap();
        let saved: toml::Value = toml::from_str(&os_doc.to_string()).unwrap();
        assert_eq!(
            saved["os"]["macos"]["plugins"][ID]["preferences"]["opacity"].as_str(),
            Some("70")
        );

        let mut custom: DocumentMut =
            "[plugins.\"builtin.themes\".preferences]\nopacity = \"60\"\n"
                .parse()
                .unwrap();
        apply(&mut custom, "macos", "glass", "on").unwrap();
        let saved: toml::Value = toml::from_str(&custom.to_string()).unwrap();
        assert_eq!(
            saved["plugins"][ID]["preferences"]["opacity"].as_str(),
            Some("60")
        );
    }

    #[test]
    fn preview_theme_matches_apply_rules() {
        let base_prefs = BTreeMap::from([
            ("follow-system".into(), "on".into()),
            ("accent".into(), "#112233".into()),
            ("font".into(), "Inter".into()),
            ("opacity".into(), "100".into()),
            ("other".into(), "keep".into()),
        ]);

        // Preset switches off follow-system, clears color overrides, keeps font/opacity.
        let (theme, prefs) = preview_theme("rust", Some(&base_prefs), "preset", "forest");
        assert_eq!(theme, "forest");
        assert_eq!(prefs.get("follow-system").map(String::as_str), Some("off"));
        assert!(!prefs.contains_key("accent"));
        assert_eq!(prefs.get("font").map(String::as_str), Some("Inter"));
        assert_eq!(prefs.get("opacity").map(String::as_str), Some("100"));

        // Custom color switches off follow-system and updates only that color.
        let (theme, prefs) = preview_theme("rust", Some(&base_prefs), "accent", "#147D75");
        assert_eq!(theme, "rust");
        assert_eq!(prefs.get("follow-system").map(String::as_str), Some("off"));
        assert_eq!(prefs.get("accent").map(String::as_str), Some("#147D75"));

        // Glass on adjusts 100% opacity to 70% so blur previews accurately.
        let (_, prefs) = preview_theme("rust", Some(&base_prefs), "glass", "on");
        assert_eq!(prefs.get("glass").map(String::as_str), Some("on"));
        assert_eq!(prefs.get("opacity").map(String::as_str), Some("70"));

        // Font system clears custom font.
        let (_, prefs) = preview_theme("rust", Some(&base_prefs), "font", "system");
        assert!(!prefs.contains_key("font"));

        // Reset restores dark and drops appearance preferences while keeping unrelated keys.
        let (theme, prefs) = preview_theme("rust", Some(&base_prefs), "reset", "all");
        assert_eq!(theme, "dark");
        assert_eq!(prefs.len(), 1);
        assert_eq!(prefs.get("other").map(String::as_str), Some("keep"));

        // Invalid field/value leaves base theme untouched.
        let (theme, prefs) = preview_theme("rust", Some(&base_prefs), "accent", "not-a-hex");
        assert_eq!(theme, "rust");
        assert_eq!(prefs, base_prefs);
    }
}
