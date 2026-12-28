//! Edit bindings by searching the same active catalog that handles activation.
use super::*;
use cast_platform::hotkey::canonical;

const ID: &str = "builtin.shortcuts";
const TITLE: &str = "Manage Aliases & Hotkeys";
const HELP: &str = "alias ff files · hotkey mod-shift-f files · unalias / unbind files · list";

struct Editor {
    config: AeroCastConfig,
    profile: cast_platform::OsProfile,
    family: &'static str,
    targets: BTreeMap<String, String>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Editor {
        config: config.clone(),
        profile: backend.profile(),
        family: backend.profile().family(),
        targets: BTreeMap::new(),
    })
}

fn row(id: &str, title: String, subtitle: String, action: &str, label: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, id),
        title,
        subtitle: Some(subtitle),
        keywords: vec!["shortcuts".into(), "keybindings".into(), "assign".into()],
        category: "Command".into(),
        priority: 0,
        icon: IconSpec::Symbol("keyboard".into()),
        actions: vec![ActionNode {
            id: ActionId(action.into()),
            title: label.into(),
            shortcut: Some("Enter".into()),
            destructive: false,
            section: None,
        }],
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for Editor {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            TITLE,
            HELP,
            vec![CommandContribution {
                id: "manage".into(),
                title: TITLE.into(),
                subtitle: Some(HELP.into()),
                mode: CommandMode::View,
                keywords: vec!["shortcuts".into()],
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        );
        manifest.capabilities.clipboard_write = true;
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![row("manage", TITLE.into(), HELP.into(), "manage", TITLE)]
    }

    fn set_shortcut_targets(
        &mut self,
        targets: &mut dyn Iterator<Item = (&StableCommandKey, &str)>,
    ) {
        self.targets = targets
            .map(|(key, title)| (key.0.clone(), title.to_owned()))
            .collect();
        // Allow stale bindings (removed apps, disabled providers) to be cleared.
        for key in self.config.hotkeys.keys().chain(self.config.aliases.keys()) {
            self.targets.entry(key.clone()).or_default();
        }
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.shortcuts:manage" && action == "manage").then_some(HELP)
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        let mut words = query.split_whitespace();
        let op = words.next().unwrap_or_default().to_ascii_lowercase();
        let op = op.as_str();
        let (table, value) = match op {
            "alias" => ("aliases", words.next().ok_or(HELP)?.to_owned()),
            "hotkey" => ("hotkeys", canonical(words.next().ok_or(HELP)?)?),
            "unalias" => ("aliases", String::new()),
            "unbind" => ("hotkeys", String::new()),
            "list" => ("", String::new()),
            _ => return Err(HELP.into()),
        };
        let needle = words.collect::<Vec<_>>().join(" ").to_lowercase();
        let mut matches = Vec::new();
        for (key, title) in &self.targets {
            if cancelled() {
                return Ok(vec![]);
            }
            let alias = self.config.aliases.get(key);
            let hotkey = self.config.hotkeys.get(key);
            if (title.is_empty() && !value.is_empty())
                || (op == "unalias" && alias.is_none())
                || (op == "unbind" && hotkey.is_none())
                || (op == "list" && needle.is_empty() && alias.is_none() && hotkey.is_none())
            {
                continue;
            }
            let name = title.to_lowercase();
            let id = key.to_lowercase();
            if !name.contains(&needle) && !id.contains(&needle) {
                continue;
            }
            matches.push((
                (
                    id != needle && name != needle,
                    !name.starts_with(&needle),
                    title,
                    key,
                ),
                alias,
                hotkey,
            ));
        }
        matches.sort_unstable_by_key(|m| m.0);
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|((_, _, title, key), alias, hotkey)| {
                let title = if title.is_empty() {
                    "Unavailable command"
                } else {
                    title.as_str()
                };
                let label = match op {
                    "alias" => format!("Set alias {value}"),
                    "hotkey" => format!("Set hotkey {value}"),
                    "unalias" => "Remove alias".into(),
                    "unbind" => "Remove hotkey".into(),
                    _ => "Copy command key".into(),
                };
                let hint = if table == "hotkeys" && self.family == "linux" && !value.is_empty() {
                    format!("Bind aerocast run hotkey:{value} in desktop settings · ")
                } else {
                    String::new()
                };
                let subtitle = format!(
                    "{hint}{key} · Alias: {} · Hotkey: {}",
                    alias.map_or("—", String::as_str),
                    hotkey.map_or("—", String::as_str)
                );
                let mut result = row(
                    key,
                    format!("{label} · {title}"),
                    subtitle,
                    if table.is_empty() { "copy" } else { table },
                    &label,
                );
                result.payload.insert("key".into(), key.clone());
                result.payload.insert("value".into(), value.clone());
                result
            })
            .collect())
    }

    fn execute(
        &self,
        _: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
    ) -> PluginActionOutcome {
        let (Some(key), Some(value)) = (payload.get("key"), payload.get("value")) else {
            return PluginActionOutcome::Error(HELP.into());
        };
        if !self.targets.contains_key(key) {
            return PluginActionOutcome::Error("Unknown command".into());
        }
        match action {
            "copy" => PluginActionOutcome::CopyToClipboard {
                text: key.clone(),
                concealed: false,
                hud: Some("Copied command key".into()),
                hide_overlay: true,
            },
            "hotkeys" | "aliases" => config_edit::edit_config_for(self.profile, |doc| {
                write(doc, self.family, action, key, value)
            }),
            _ => PluginActionOutcome::Error(HELP.into()),
        }
    }
}

fn write(
    doc: &mut toml_edit::DocumentMut,
    family: &str,
    section: &str,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let override_exists = doc
        .get("os")
        .and_then(|os| os.get(family))
        .and_then(|os| os.get(section))
        .and_then(|t| t.get(key))
        .is_some();
    let root = if override_exists {
        &mut doc["os"][family]
    } else {
        doc.as_item_mut()
    };
    let root = root.as_table_like_mut().ok_or("Expected config table")?;
    if !root.contains_key(section) {
        root.insert(section, toml_edit::Item::Table(toml_edit::Table::new()));
    }
    let table = root
        .get_mut(section)
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or("Expected bindings table")?;
    let mut next = toml_edit::Value::from(value);
    if let Some(old) = table.get(key).and_then(toml_edit::Item::as_value) {
        *next.decor_mut() = old.decor().clone();
    }
    table.insert(key, toml_edit::Item::Value(next));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_live_target_and_updates_effective_layer() {
        let profile = cast_platform::OsProfile::Macos;
        let raw = "[os.macos.hotkeys]\n'builtin.files:search' = 'ctrl-b' # keep\n";
        let cfg = AeroCastConfig::parse_for_profile(raw, profile).unwrap();
        let mut editor = Editor {
            config: cfg,
            profile,
            family: profile.family(),
            targets: BTreeMap::new(),
        };
        let key = StableCommandKey::new("builtin.files", "search");
        editor.set_shortcut_targets(&mut [(&key, "Search Files")].into_iter());
        let mut doc = raw.parse().unwrap();
        for query in ["Hotkey Shift+Cmd+F files", "Alias ff files"] {
            let item = editor.search(query, 5, &|| false).unwrap().remove(0);
            assert_eq!(item.payload["key"], key.as_str());
            write(
                &mut doc,
                profile.family(),
                &item.actions[0].id.0,
                &item.payload["key"],
                &item.payload["value"],
            )
            .unwrap();
        }
        assert!(doc.to_string().contains("# keep"));
        let parsed = AeroCastConfig::parse_for_profile(&doc.to_string(), profile).unwrap();
        assert_eq!(parsed.hotkeys[key.as_str()], "mod-shift-f");
        assert_eq!(parsed.aliases[key.as_str()], "ff");
        assert!(
            editor.search("unbind files", 5, &|| false).unwrap()[0].payload["value"].is_empty()
        );
    }
}
