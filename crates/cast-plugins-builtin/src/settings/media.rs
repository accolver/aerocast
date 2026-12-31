use super::*;
use cast_plugin_api::{PreferenceKind, PreferenceSpec};
use std::path::{Component, PathBuf};

struct Field {
    plugin: &'static str,
    key: &'static str,
    title: &'static str,
    default: &'static str,
    choices: &'static [&'static str],
}

const FIELDS: &[Field] = &[
    Field {
        plugin: "builtin.files",
        key: "scopes",
        title: "File Search Scopes",
        default: "",
        choices: &[],
    },
    Field {
        plugin: "builtin.files",
        key: "ignores",
        title: "File Search Ignores",
        default: "",
        choices: &[],
    },
    Field {
        plugin: "builtin.files",
        key: "show-hidden",
        title: "File Search Show Hidden",
        default: "false",
        choices: &["false", "true"],
    },
    Field {
        plugin: "builtin.files",
        key: "search-contents",
        title: "File Search Contents",
        default: "false",
        choices: &["false", "true"],
    },
    Field {
        plugin: "builtin.files",
        key: "root-search-contents",
        title: "File Search Root Contents",
        default: "false",
        choices: &["false", "true"],
    },
    Field {
        plugin: "builtin.emoji",
        key: "grid-columns",
        title: "Emoji Grid Columns",
        default: "6",
        choices: &["2", "3", "4", "5", "6", "7", "8"],
    },
    Field {
        plugin: "builtin.emoji",
        key: "skin-tone",
        title: "Emoji Skin Tone",
        default: "default",
        choices: &[
            "default",
            "light",
            "medium-light",
            "medium",
            "medium-dark",
            "dark",
        ],
    },
    Field {
        plugin: "builtin.emoji",
        key: "default-action",
        title: "Emoji Default Action",
        default: "copy",
        choices: &["copy", "paste"],
    },
    Field {
        plugin: "builtin.emoji",
        key: "custom-keywords",
        title: "Emoji Custom Keywords",
        default: "",
        choices: &[],
    },
    Field {
        plugin: "builtin.screenshots",
        key: "grid-columns",
        title: "Screenshot Grid Columns",
        default: "3",
        choices: &["3", "4", "5", "6"],
    },
    Field {
        plugin: "builtin.screenshots",
        key: "all-media",
        title: "Screenshot All Media",
        default: "false",
        choices: &["false", "true"],
    },
    Field {
        plugin: "builtin.screenshots",
        key: "scopes",
        title: "Screenshot Search Scopes",
        default: "",
        choices: &[],
    },
];

pub(crate) fn specs(plugin: &str) -> Vec<PreferenceSpec> {
    specs_for(plugin, cfg!(target_os = "macos"))
}

pub(crate) fn specs_for(plugin: &str, macos: bool) -> Vec<PreferenceSpec> {
    FIELDS
        .iter()
        .filter(|f| f.plugin == plugin && f.available(macos))
        .map(|f| PreferenceSpec {
            name: f.key.into(),
            title: f.title.into(),
            description: f.hint().into(),
            required: false,
            default_value: Some(f.default.into()),
            kind: match f.key {
                "show-hidden" | "search-contents" | "root-search-contents" | "all-media" => {
                    PreferenceKind::Checkbox
                }
                "scopes" | "ignores" | "custom-keywords" => PreferenceKind::Text,
                _ => PreferenceKind::Dropdown {
                    options: f.choices.iter().map(|&s| (s.into(), s.into())).collect(),
                },
            },
        })
        .collect()
}

pub(crate) fn pref<'a>(config: &'a AeroCastConfig, plugin: &str, key: &str) -> &'a str {
    config
        .plugin_overrides
        .get(plugin)
        .and_then(|p| p.preferences.get(key))
        .map_or("", |v| v.trim())
}

fn expand(raw: &str) -> Option<PathBuf> {
    let path = if raw == "~" || raw.starts_with("~/") || cfg!(windows) && raw.starts_with("~\\") {
        let home = dirs::home_dir()?;
        let joined = home.join(raw[1..].trim_start_matches(std::path::is_separator));
        joined.starts_with(&home).then_some(joined)?
    } else {
        PathBuf::from(raw)
    };
    (path.is_absolute()
        && path.parent().is_some()
        && !path.components().any(|c| c == Component::ParentDir))
    .then_some(path)
}

pub(crate) fn paths(raw: &str, ignores: bool) -> Result<Vec<PathBuf>, String> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.len() > 2048 || raw.chars().any(char::is_control) || raw.split(';').count() > 16 {
        return Err("Use up to 16 semicolon-separated paths".into());
    }
    raw.split(';')
        .map(str::trim)
        .map(|item| {
            if ignores
                && !item.is_empty()
                && !matches!(item, "*" | "." | ".." | "~")
                && !item.contains(std::path::is_separator)
                && !(cfg!(windows) && item.contains(':'))
                && !item.strip_prefix('*').unwrap_or(item).contains('*')
            {
                return Ok(PathBuf::from(item));
            }
            expand(item).ok_or_else(|| "Use absolute paths or ~/ folders without ..".into())
        })
        .collect()
}

impl Field {
    fn available(&self, macos: bool) -> bool {
        macos || !matches!(self.key, "search-contents" | "root-search-contents")
    }

    fn hint(&self) -> &'static str {
        match self.key {
            "search-contents" => "Include text indexed by Spotlight in Search Files",
            "root-search-contents" => {
                "Include Spotlight text matches when files appear in Root Search"
            }
            "scopes" => "Type the setting name, then folders separated by ; or reset",
            "ignores" => "Type File Search Ignores node_modules;*.tmp or reset",
            "custom-keywords" => "Type Emoji Custom Keywords 🚀=deploy,ship;✅=done or reset",
            "all-media" => "Show all images and videos in the selected screenshot folders",
            _ => "Choose a value in Actions",
        }
    }

    fn valid(&self, value: &str) -> bool {
        if self.key == "custom-keywords" {
            emoji::custom_keywords(value).is_some()
        } else if self.choices.is_empty() {
            paths(value, self.key == "ignores").is_ok()
        } else {
            self.choices.contains(&value)
        }
    }
}

pub(super) struct Preferences(Vec<(&'static Field, String)>);

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn file_search_settings_accept_native_drive_and_tilde_paths() {
        assert_eq!(
            paths(r"~\Documents;D:\Work", false).unwrap(),
            [
                dirs::home_dir().unwrap().join("Documents"),
                PathBuf::from(r"D:\Work")
            ]
        );
        let ignores = paths(r"~\Archive;*.bak;C:\Work\Cache", true).unwrap();
        assert_eq!(ignores[0], dirs::home_dir().unwrap().join("Archive"));
        assert!(paths(r"C:\Work\..\elsewhere", true).is_err());
        assert!(paths(r"D:relative", true).is_err());
    }

    #[test]
    fn gallery_and_keyword_preferences_round_trip_and_validate() {
        let profile = cast_platform::OsProfile::Macos;
        let prefs = Preferences::new(&AeroCastConfig::default_for_profile(profile), profile);
        let mut doc = DocumentMut::new();
        for query in [
            "Screenshot Grid Columns 5",
            "Screenshot All Media true",
            "Emoji Custom Keywords 🚀=Deploy,Release",
        ] {
            let row = prefs.rows(query).next().unwrap();
            write(&mut doc, "macos", &row.payload, &row.actions[0].id.0).unwrap();
        }
        let prefs_doc = &doc["plugins"]["builtin.screenshots"]["preferences"];
        assert_eq!(prefs_doc["grid-columns"].as_str(), Some("5"));
        assert_eq!(prefs_doc["all-media"].as_str(), Some("true"));
        assert_eq!(
            doc["plugins"]["builtin.emoji"]["preferences"]["custom-keywords"].as_str(),
            Some("🚀=Deploy,Release")
        );
        assert!(prefs.rows("Screenshot Grid Columns 2").next().is_none());
        assert!(
            prefs
                .rows("Emoji Custom Keywords bogus=bad")
                .next()
                .is_none()
        );
    }

    #[test]
    fn spotlight_contents_settings_are_independent_and_macos_only() {
        use cast_platform::OsProfile;
        let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let prefs = Preferences::new(&config, OsProfile::Macos);
        let mut doc = DocumentMut::new();
        for (input, value) in [
            ("file search contents true", "true"),
            ("file search root contents false", "false"),
        ] {
            let row = prefs.rows(input).next().unwrap();
            assert_eq!(row.payload["current"], "false");
            write(
                &mut doc,
                "macos",
                &row.payload,
                &format!("set-media:{value}"),
            )
            .unwrap();
        }
        let table = &doc["plugins"]["builtin.files"]["preferences"];
        assert_eq!(table["search-contents"].as_str(), Some("true"));
        assert_eq!(table["root-search-contents"].as_str(), Some("false"));
        let linux = Preferences::new(&config, OsProfile::LinuxX11);
        assert_eq!(linux.rows("contents").count(), 0);
    }

    #[test]
    fn edits_preserve_case_and_effective_layer_and_reject_unknown_preferences() {
        let profile = cast_platform::OsProfile::current_default();
        let family = profile.family();
        let prefs = Preferences::new(&AeroCastConfig::default_for_profile(profile), profile);
        let mut doc = format!(
            r#"[os.{family}.plugins."builtin.files"]
preferences = {{ scopes = "~/Old", ignores = "*.tmp" }}
"#
        )
        .parse::<DocumentMut>()
        .unwrap();
        let scopes = if cfg!(windows) {
            r"C:\Docs\Work Files;D:\External"
        } else {
            "/Docs/Work Files;/External"
        };
        let row = prefs
            .rows(&format!("file search scopes {scopes}"))
            .next()
            .unwrap();
        write(&mut doc, family, &row.payload, &row.actions[0].id.0).unwrap();
        let table = &doc["os"][family]["plugins"]["builtin.files"]["preferences"];
        assert_eq!(table["scopes"].as_str(), Some(scopes));
        assert_eq!(table["ignores"].as_str(), Some("*.tmp"));
        assert!(prefs.rows("file search scopes ../escape").next().is_none());
        let row = prefs.rows("emoji grid columns 4").next().unwrap();
        assert!(write(&mut doc, family, &row.payload, "set-media:9").is_err());
        write(&mut doc, family, &row.payload, &row.actions[0].id.0).unwrap();
        assert_eq!(
            doc["plugins"]["builtin.emoji"]["preferences"]["grid-columns"].as_str(),
            Some("4")
        );
    }
}

impl Preferences {
    pub(super) fn new(config: &AeroCastConfig, profile: cast_platform::OsProfile) -> Self {
        Self(
            FIELDS
                .iter()
                .filter(|f| f.available(profile == cast_platform::OsProfile::Macos))
                .map(|f| {
                    let raw = pref(config, f.plugin, f.key);
                    (f, if raw.is_empty() { f.default } else { raw }.into())
                })
                .collect(),
        )
    }

    pub(super) fn rows(&self, input: &str) -> impl Iterator<Item = CatalogEntry> + '_ {
        let query = input.to_ascii_lowercase();
        let input = input.to_owned();
        self.0.iter().filter_map(move |(f, current)| {
            let title = f.title.to_ascii_lowercase();
            let edit = query.strip_prefix(&title).and_then(|s| s.strip_prefix(' '));
            if edit.is_none() && !query.split_whitespace().all(|s| title.contains(s)) {
                return None;
            }
            let group = match f.plugin {
                "builtin.files" => "File Search",
                "builtin.emoji" => "Emoji",
                _ => "Screenshots",
            };
            let mut payload = BTreeMap::from([
                ("setting".into(), format!("{}.{}", f.plugin, f.key)),
                ("group".into(), group.to_string()),
                (
                    "current".into(),
                    if current.is_empty() {
                        "Default".into()
                    } else {
                        current.clone()
                    },
                ),
            ]);
            let actions = if f.choices.is_empty() {
                let value = if edit.is_some() && edit != Some("reset") {
                    input[title.len()..].trim()
                } else {
                    ""
                };
                if !f.valid(value) {
                    return None;
                }
                payload.insert("text".into(), value.into());
                if edit.is_none() {
                    vec![action("open", "Open Config File")]
                } else {
                    vec![action(
                        "set-media:text",
                        if value.is_empty() { "Reset" } else { "Save" },
                    )]
                }
            } else {
                let mut values = f
                    .choices
                    .iter()
                    .copied()
                    .filter(|v| edit.is_none_or(|s| s == *v))
                    .collect::<Vec<_>>();
                values.sort_by_key(|v| *v == current);
                if values.is_empty() {
                    return None;
                }
                values
                    .into_iter()
                    .map(|v| action(&format!("set-media:{v}"), &format!("Set to {v}")))
                    .collect()
            };
            let hint = match payload.get("text") {
                Some(value) if edit.is_some() && value.is_empty() => "Restore default value",
                Some(value) if edit.is_some() => value.as_str(),
                _ => f.hint(),
            };
            let mut row = entry(f.title, hint, actions);
            row.payload = payload;
            Some(row)
        })
    }
}

pub(super) fn write(
    doc: &mut DocumentMut,
    family: &str,
    payload: &BTreeMap<String, String>,
    action: &str,
) -> Result<(), String> {
    let f = FIELDS
        .iter()
        .find(|f| payload.get("setting") == Some(&format!("{}.{}", f.plugin, f.key)))
        .ok_or("Unknown provider preference")?;
    let raw = action.strip_prefix("set-media:").ok_or("Invalid action")?;
    let raw = if f.choices.is_empty() {
        if raw != "text" {
            return Err("Invalid text action".into());
        }
        payload.get("text").ok_or("Missing value")?.as_str()
    } else {
        raw
    };
    if !f.valid(raw) {
        return Err("Invalid provider preference".into());
    }
    let root = doc.as_item_mut();
    let keys = ["plugins", f.plugin, "preferences"];
    let overridden = root
        .get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| keys.iter().try_fold(os, |t, k| t.get(*k)))
        .and_then(|prefs| prefs.get(f.key))
        .is_some();
    let mut layer = if overridden {
        &mut root["os"][family]
    } else {
        root
    };
    for key in keys {
        let inline = layer.is_inline_table();
        layer = layer
            .as_table_like_mut()
            .ok_or("Invalid plugin table")?
            .entry(key)
            .or_insert_with(|| {
                if inline {
                    toml_edit::value(toml_edit::InlineTable::new())
                } else {
                    toml_edit::table()
                }
            });
    }
    let table = layer.as_table_like_mut().ok_or("Invalid preferences")?;
    let mut value = Value::from(raw);
    if let Some(old) = table.get(f.key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table.insert(f.key, Item::Value(value));
    Ok(())
}
