//! In-launcher editor for a small, typed set of AeroCast preferences.
use super::*;
use cast_calc::currency;
use toml_edit::{DocumentMut, Item, Table, Value};

const ID: &str = "builtin.settings";
const HINT: &str = "Find a setting, or type “currency EUR” or “max results 30”";

struct Settings {
    profile: cast_platform::OsProfile,
    family: &'static str,
    options: Vec<Setting>,
    providers: BTreeMap<String, (String, bool)>,
}

struct Setting {
    path: &'static str,
    title: &'static str,
    kind: Kind,
}

enum Kind {
    Toggle(bool),
    Currency(String),
    MaxResults(usize),
    Choice(String, &'static [&'static str]),
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
    providers: &[Box<dyn BuiltinPlugin>],
) -> Box<dyn BuiltinPlugin> {
    Box::new(Settings {
        profile: backend.profile(),
        family: backend.profile().family(),
        providers: providers
            .iter()
            .map(|p| {
                let manifest = p.manifest();
                let id = manifest.id.as_str();
                (id.to_owned(), (manifest.name, config.is_plugin_enabled(id)))
            })
            .collect(),
        options: vec![
            #[cfg(target_os = "linux")]
            Setting {
                path: "general.start-at-login",
                title: "Open at Login",
                kind: Kind::Toggle(config.general.start_at_login),
            },
            #[cfg(target_os = "linux")]
            Setting {
                path: "general.show-tray-icon",
                title: "Show Tray Icon",
                kind: Kind::Toggle(config.general.show_tray_icon),
            },
            Setting {
                path: "general.dismiss-on-blur",
                title: "Dismiss on Blur",
                kind: Kind::Toggle(config.general.dismiss_on_blur),
            },
            Setting {
                path: "general.theme",
                title: "Theme",
                kind: Kind::Choice(
                    config.general.theme.clone(),
                    &["dark", "light", "forest", "plum"],
                ),
            },
            Setting {
                path: "search.default-currency",
                title: "Default Currency",
                kind: Kind::Currency(config.search.default_currency.clone()),
            },
            Setting {
                path: "search.currency-refresh",
                title: "Exchange Rate Refresh",
                kind: Kind::Choice(
                    config.search.currency_refresh.clone(),
                    &["off", "manual", "daily"],
                ),
            },
            Setting {
                path: "search.max-results",
                title: "Max Results",
                kind: Kind::MaxResults(config.search.max_results),
            },
            Setting {
                path: "search.show-calculator",
                title: "Show Calculator",
                kind: Kind::Toggle(config.search.show_calculator),
            },
            Setting {
                path: "clipboard.enabled",
                title: "Clipboard History",
                kind: Kind::Toggle(config.clipboard.enabled),
            },
            Setting {
                path: "clipboard.default-action",
                title: "Clipboard Default Action",
                kind: Kind::Choice(config.clipboard.default_action.clone(), &["copy", "paste"]),
            },
        ],
    })
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: None,
        destructive: false,
        section: None,
    }
}

fn entry(title: &str, subtitle: &str, mut actions: Vec<ActionNode>) -> CatalogEntry {
    actions[0].shortcut = Some("Enter".into());
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords: vec!["preferences".into(), "config".into(), "settings".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Badge {
            text: "⚙".into(),
            accent: "#64748B".into(),
        },
        actions,
        payload: BTreeMap::new(),
    }
}

fn command() -> CatalogEntry {
    entry(
        "AeroCast Settings",
        HINT,
        vec![
            action("search", "Edit Settings"),
            action("open", "Open Config File"),
        ],
    )
}

impl Setting {
    fn value(&self, raw: &str) -> Result<Value, String> {
        match &self.kind {
            Kind::Toggle(_) => raw.parse::<bool>().ok().map(Value::from),
            Kind::Currency(_) => currency::lookup(raw).map(|c| Value::from(c.code)),
            Kind::MaxResults(_) => raw
                .parse::<i64>()
                .ok()
                .filter(|n| (5..=200).contains(n))
                .map(Value::from),
            Kind::Choice(_, choices) => choices.contains(&raw).then(|| Value::from(raw)),
        }
        .ok_or_else(|| format!("Invalid value for {}", self.path))
    }

    fn row(&self, query: &str) -> Option<CatalogEntry> {
        let group = match self.path {
            "general.theme" => "Appearance",
            p if p.starts_with("general.") => "General",
            p if p.starts_with("clipboard.") => "Clipboard",
            _ => "Search & Calculator",
        };
        let label = format!("{} {} {group}", self.title, self.path).to_lowercase();
        let matches = |text: &str| text.split_whitespace().all(|word| label.contains(word));
        let (filter, input) = if matches(query) {
            (query, "")
        } else {
            query.rsplit_once(' ').unwrap_or(("", query))
        };
        if !matches(filter) {
            return None;
        }
        let set = |v: &str| action(&format!("set:{v}"), &format!("Set to {v}"));
        let (current, hint, actions) = match &self.kind {
            Kind::Toggle(on) if input.is_empty() => (
                if *on { "On" } else { "Off" }.into(),
                match self.path {
                    "general.start-at-login" => {
                        "Start AeroCast in the background when you sign in."
                    }
                    "general.show-tray-icon" => "Keep AeroCast in the system tray.",
                    "general.dismiss-on-blur" => "Hide the launcher when it loses focus.",
                    "search.show-calculator" => "Show calculation results as you type.",
                    "clipboard.enabled" => "Save copied items for later use.",
                    _ => self.path,
                },
                vec![action(
                    &format!("set:{}", !on),
                    if *on { "Turn Off" } else { "Turn On" },
                )],
            ),
            Kind::Currency(code) => (
                code.clone(),
                "Choose a currency or type “currency EUR”.",
                currency::ALL
                    .iter()
                    .filter(|c| {
                        c.code != code.as_str() && c.code.to_ascii_lowercase().starts_with(input)
                    })
                    .map(|c| set(c.code))
                    .collect(),
            ),
            Kind::MaxResults(n) => {
                let choices = if input.is_empty() {
                    [10, 25, 50, 100, 200]
                        .into_iter()
                        .filter(|v| v != n)
                        .map(|v| set(&v.to_string()))
                        .collect()
                } else {
                    self.value(input).ok()?;
                    vec![set(input)]
                };
                (
                    n.to_string(),
                    "Type “max results 37” for a limit of 5–200.",
                    choices,
                )
            }
            Kind::Choice(current, choices) => (
                current.clone(),
                match self.path {
                    "general.theme" => "Choose the colors of the launcher.",
                    "search.currency-refresh" => "Choose when to update exchange rates.",
                    "clipboard.default-action" => "Copy or paste when you select a history item.",
                    _ => self.path,
                },
                choices
                    .iter()
                    .copied()
                    .filter(|v| *v != current.as_str() && v.starts_with(input))
                    .map(set)
                    .collect(),
            ),
            _ => return None,
        };
        actions.first()?;
        let mut row = entry(self.title, hint, actions);
        row.payload.insert("group".into(), group.into());
        row.payload.insert("current".into(), current);
        row.payload.insert("setting".into(), self.path.into());
        Some(row)
    }

    fn write(&self, doc: &mut DocumentMut, family: &str, mut value: Value) -> Result<(), String> {
        let (section, key) = self.path.split_once('.').expect("static setting path");
        // Respect the effective OS layer, without creating redundant overrides.
        let root = doc.as_item_mut();
        let layer = if root
            .get("os")
            .and_then(|os| os.get(family))
            .and_then(|os| os.get(section))
            .and_then(|table| table.get(key))
            .is_some()
        {
            &mut root["os"][family]
        } else {
            root
        };
        let group = layer
            .as_table_like_mut()
            .ok_or("Invalid config layer")?
            .entry(section)
            .or_insert(Item::Table(Table::new()));
        let table = group
            .as_table_like_mut()
            .ok_or_else(|| format!("Expected a table at {section}"))?;
        if let Some(old) = table.get_mut(key) {
            let old = old
                .as_value_mut()
                .filter(|v| !v.is_array() && !v.is_inline_table())
                .ok_or_else(|| format!("Expected a scalar at {}", self.path))?;
            *value.decor_mut() = old.decor().clone();
            *old = value;
        } else {
            table.insert(key, Item::Value(value));
        }
        Ok(())
    }
}

fn set_enabled(doc: &mut DocumentMut, family: &str, id: &str, enabled: bool) -> Result<(), String> {
    let root = doc.as_item_mut();
    let override_exists = root
        .get("os")
        .and_then(|x| x.get(family))
        .and_then(|x| x.get("plugins"))
        .and_then(|x| x.get(id))
        .and_then(|x| x.get("enabled"))
        .is_some();
    let mut layer = if override_exists {
        &mut root["os"][family]
    } else {
        root
    };
    for key in ["plugins", id] {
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
    let table = layer.as_table_like_mut().ok_or("Invalid plugin table")?;
    let mut value = Value::from(enabled);
    if let Some(old) = table.get("enabled").and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table.insert("enabled", Item::Value(value));
    Ok(())
}

impl BuiltinPlugin for Settings {
    fn manifest(&self) -> PluginManifest {
        let root = command();
        builtin_manifest(
            ID,
            "AeroCast Settings",
            HINT,
            vec![CommandContribution {
                id: "search".into(),
                title: root.title,
                subtitle: root.subtitle,
                mode: CommandMode::View,
                keywords: root.keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![command()]
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key == &StableCommandKey::new(ID, "search") && action == "search").then_some(HINT)
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let query = query.trim().to_ascii_lowercase();
        let mut rows = self
            .options
            .iter()
            .take_while(|_| !cancelled())
            .filter_map(|option| option.row(&query))
            .take(limit)
            .collect::<Vec<_>>();
        for (id, (name, enabled)) in &self.providers {
            if rows.len() >= limit || cancelled() {
                break;
            }
            let label = format!("plugins {name} {id}").to_lowercase();
            if !query.split_whitespace().all(|q| label.contains(q)) {
                continue;
            }
            let verb = if *enabled { "Disable" } else { "Enable" };
            let mut row = entry(name, id, vec![action("toggle-plugin", verb)]);
            row.payload.insert("provider".into(), id.clone());
            row.payload.insert("group".into(), "Plugins".into());
            row.payload
                .insert("current".into(), if *enabled { "On" } else { "Off" }.into());
            rows.push(row);
        }
        if rows.len() < limit && !cancelled() && "advanced open config file".contains(&query) {
            let mut row = entry(
                "Open Config File",
                "Edit advanced settings",
                vec![action("open", "Open Config File")],
            );
            row.payload.insert("group".into(), "Advanced".into());
            rows.push(row);
        }
        Ok(rows)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        if key != &StableCommandKey::new(ID, "search") {
            return PluginActionOutcome::Error("Unknown settings command".into());
        }
        match action {
            "toggle-plugin" => {
                let Some((id, (_, enabled))) = payload
                    .get("provider")
                    .and_then(|id| self.providers.get_key_value(id))
                else {
                    return PluginActionOutcome::Error("Unknown plugin".into());
                };
                config_edit::edit_config_for(self.profile, |doc| {
                    set_enabled(doc, self.family, id, !enabled)
                })
            }
            "search" => PluginActionOutcome::PushSearch {
                placeholder: HINT.into(),
            },
            "open" => {
                match config_edit::config_path()
                    .and_then(|path| std::path::absolute(path).map_err(|e| e.to_string()))
                {
                    Ok(path) => PluginActionOutcome::OpenTarget {
                        target: path.to_string_lossy().into_owned(),
                        hide_overlay: true,
                    },
                    Err(e) => PluginActionOutcome::Error(e),
                }
            }
            _ => {
                let Some(setting) = self
                    .options
                    .iter()
                    .find(|s| payload.get("setting").is_some_and(|path| path == s.path))
                else {
                    return PluginActionOutcome::Error("Unknown setting".into());
                };
                let Some(raw) = action.strip_prefix("set:") else {
                    return PluginActionOutcome::Error("Unknown settings action".into());
                };
                match setting.value(raw) {
                    Ok(value) => config_edit::edit_config_for(self.profile, |doc| {
                        setting.write(doc, self.family, value)
                    }),
                    Err(e) => PluginActionOutcome::Error(e),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::{MockPlatformBackend, OsProfile};

    fn settings() -> Box<dyn BuiltinPlugin> {
        plugin(
            &AeroCastConfig::default_for_profile(OsProfile::LinuxX11),
            Arc::new(MockPlatformBackend::default()),
            &[],
        )
    }

    #[test]
    fn plugin_toggle_respects_inline_tables_and_platform_overrides() {
        let mut doc =
            "plugins = {}\n[os.linux.plugins.\"builtin.notes\"]\nenabled = false # local\n"
                .parse()
                .unwrap();
        set_enabled(&mut doc, "linux", "builtin.notes", true).unwrap();
        set_enabled(&mut doc, "linux", "builtin.ai", false).unwrap();
        let text = doc.to_string();
        assert!(text.contains("true # local"));
        let config = AeroCastConfig::parse_for_profile(&text, OsProfile::LinuxX11).unwrap();
        assert!(config.is_plugin_enabled("builtin.notes"));
        assert!(!config.is_plugin_enabled("builtin.ai"));
    }

    #[test]
    fn view_lists_current_values_and_filters_actions() {
        let plugin = settings();
        let root = plugin.root_items().remove(0);
        assert!(plugin.search_on_empty());
        assert_eq!(
            plugin.search_placeholder(&root.stable_key, "search"),
            Some(HINT)
        );
        let list = |query| plugin.search(query, 100, &|| false).unwrap();
        let rows = list("");
        assert!(
            rows.iter()
                .any(|r| r.title == "Default Currency" && r.payload["current"] == "USD")
        );
        assert!(
            rows.iter()
                .any(|r| r.title == "Max Results" && r.payload["current"] == "50")
        );
        assert_eq!(list("appearance")[0].payload["setting"], "general.theme");
        assert_eq!(list("currency eur")[0].actions[0].id.0, "set:EUR");
        assert_eq!(list("max results 37")[0].actions[0].id.0, "set:37");
        assert_eq!(list("config")[0].actions[0].id.0, "open");
        assert!(list("max results 201").is_empty());
        assert!(plugin.search("", 10, &|| true).unwrap().is_empty());
        assert_eq!(plugin.search("", 2, &|| false).unwrap().len(), 2);
    }

    #[test]
    fn invalid_actions_cannot_write_arbitrary_keys_or_values() {
        let plugin = settings();
        let key = StableCommandKey::new(ID, "search");
        for (setting, value) in [
            ("general.hotkey", "true"),
            ("general.dismiss-on-blur", "yes"),
            ("search.max-results", "4"),
            ("search.max-results", "201"),
            ("search.default-currency", "ZZZ"),
            ("clipboard.default-action", "delete"),
        ] {
            let payload = BTreeMap::from([("setting".into(), setting.into())]);
            assert!(matches!(
                plugin.execute(&key, &format!("set:{value}"), &payload, None),
                PluginActionOutcome::Error(_)
            ));
        }
    }

    #[test]
    fn edits_effective_layer_and_keeps_comments_and_other_profiles() {
        let src = "# base\n[search]\nmax-results = 50\n[os.linux.search]\n# local\nmax-results  =  20 # keep\n";
        let mut doc = src.parse::<DocumentMut>().unwrap();
        let setting = Setting {
            path: "search.max-results",
            title: "Max Results",
            kind: Kind::MaxResults(20),
        };
        setting
            .write(&mut doc, "linux", setting.value("37").unwrap())
            .unwrap();
        let edited = doc.to_string();
        assert_eq!(edited, src.replace("20 #", "37 #"));
        for (profile, expected) in [(OsProfile::LinuxX11, 37), (OsProfile::Windows, 50)] {
            assert_eq!(
                AeroCastConfig::parse_for_profile(&edited, profile)
                    .unwrap()
                    .search
                    .max_results,
                expected
            );
        }
    }

    #[test]
    fn creates_missing_sections_and_edits_inline_tables_without_replacing_siblings() {
        let mut doc = "general = { theme = 'dark', dismiss-on-blur = true }\n"
            .parse::<DocumentMut>()
            .unwrap();
        let toggle = Setting {
            path: "general.dismiss-on-blur",
            title: "Dismiss on Blur",
            kind: Kind::Toggle(true),
        };
        let row = toggle.row("blur").unwrap();
        let raw = row.actions[0].id.0.strip_prefix("set:").unwrap();
        toggle
            .write(&mut doc, "linux", toggle.value(raw).unwrap())
            .unwrap();
        let currency = Setting {
            path: "search.default-currency",
            title: "Default Currency",
            kind: Kind::Currency("USD".into()),
        };
        currency
            .write(&mut doc, "linux", currency.value("eur").unwrap())
            .unwrap();
        let config =
            AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::LinuxX11).unwrap();
        assert!(!config.general.dismiss_on_blur);
        assert_eq!(config.general.theme, "dark");
        assert_eq!(config.search.default_currency, "EUR");
    }
}
