//! Edit bindings by searching the same active catalog that handles activation.
use super::*;
use cast_platform::hotkey::canonical;

const ID: &str = "builtin.shortcuts";
const TITLE: &str = "Manage Aliases & Hotkeys";
const HELP: &str =
    "Search commands, keys or aliases · list for assigned · disabled for repairs";

#[derive(Default)]
struct Target {
    title: String,
    primary: bool,
    collision: Option<String>,
    action_id: String,
}

struct Editor {
    config: AeroCastConfig,
    profile: cast_platform::OsProfile,
    family: &'static str,
    targets: BTreeMap<String, Target>,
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

    fn set_shortcut_targets(&mut self, targets: &mut dyn Iterator<Item = &CatalogEntry>) {
        self.targets.clear();
        // Match the resolver: exact commands first, then longest command
        // prefix. A shorter, shadowed action must never edit the winner.
        let mut entries: Vec<_> = targets
            .filter(|entry| !entry.stable_key.as_str().starts_with("builtin.settings:setting:"))
            .collect();
        entries.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.stable_key.0.len()));
        let mirrors: BTreeMap<_, _> = entries.iter().copied()
            .filter(|entry| entry.payload.contains_key("app_command"))
            .map(|entry| (entry.stable_key.as_str(), entry))
            .collect();
        for entry in entries {
            for (index, action) in entry.actions.iter().enumerate() {
                let mut key = entry.stable_key.0.clone();
                if index > 0 {
                    key.push('#');
                    key.push_str(&action.id.0);
                    if mirrors.get(key.as_str()).is_some_and(|cmd| cmd.mirrors_app_action(entry, &action.id)) {
                        continue;
                    }
                }
                let title = if entry.title == action.title {
                    entry.title.clone()
                } else {
                    format!("{} · {}", entry.title, action.title)
                };
                let mut target = Target {
                    title,
                    primary: index == 0,
                    action_id: action.id.0.clone(),
                    collision: None,
                };
                if index > 0 && self.targets.contains_key(&key) {
                    target.collision = Some(key);
                    key = AeroCastConfig::scoped_hotkey(entry.stable_key.as_str(), &action.id.0);
                }
                self.targets.insert(key, target);
            }
        }
        // Allow stale bindings (removed apps, disabled providers) to be cleared.
        for key in self.config.hotkeys.keys().chain(self.config.aliases.keys()) {
            self.targets.entry(key.clone()).or_insert_with(|| Target {
                title: key.strip_prefix("context:").unwrap_or_default().to_owned(),
                ..Target::default()
            });
        }
    }

    fn search_on_empty(&self) -> bool {
        true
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
        let (op, table, value) = match op.as_str() {
            "alias" if words.clone().next().is_some() => (
                "alias",
                "aliases",
                words.next().unwrap_or_default().to_owned(),
            ),
            "hotkey" if words.clone().next().is_some() => (
                "hotkey",
                "hotkeys",
                canonical(words.next().unwrap_or_default())?,
            ),
            "unalias" => ("unalias", "aliases", String::new()),
            "unbind" => ("unbind", "hotkeys", String::new()),
            "list" => ("list", "", String::new()),
            _ => {
                words = query.split_whitespace();
                ("browse", "", String::new())
            }
        };
        let needle = words.collect::<Vec<_>>().join(" ").to_lowercase();
        let mut matches = Vec::new();
        let mut repairs_first = false;
        for (key, target) in &self.targets {
            if cancelled() {
                return Ok(vec![]);
            }
            let alias = self.config.aliases.get(key);
            let hotkey = self.config.hotkeys.get(key);
            let title = &target.title;
            if (title.is_empty() && !value.is_empty())
                || (op == "alias" && !target.primary)
                || (op == "unalias" && alias.is_none())
                || (op == "unbind" && hotkey.is_none())
                || (op == "list" && needle.is_empty() && alias.is_none() && hotkey.is_none())
            {
                continue;
            }
            let name = title.to_lowercase();
            let id = key.to_lowercase();
            let status = if target.collision.is_some() {
                "Key collision · Context only"
            } else if title.is_empty() {
                "Unavailable"
            } else if key.starts_with("context:") {
                "Contextual"
            } else if hotkey.is_some() {
                "Assigned"
            } else {
                "Unassigned"
            };
            let chord = hotkey.and_then(|s| canonical(s).ok()).unwrap_or_default();
            let text = format!(
                "{name} {id} {} {chord} {} {} {}",
                alias.map_or("", String::as_str).to_lowercase(),
                status.to_lowercase(),
                target.action_id.to_lowercase(),
                target
                    .collision
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase(),
            );
            if !needle.split_whitespace().all(|word| match word {
                "assigned" => hotkey.is_some(),
                "unassigned" => hotkey.is_none(),
                "disabled" => title.is_empty(),
                "repair" | "repairs" if title.is_empty() => true,
                _ => text.contains(word),
            }) {
                continue;
            }
            // Promote the whole section so an exact ID survives truncation
            // without splitting repairs around the available commands.
            repairs_first |= title.is_empty() && !needle.is_empty() && id == needle;
            matches.push((
                (
                    id != needle && name != needle,
                    !name.starts_with(&needle),
                    !target.primary,
                    title,
                    key,
                ),
                alias,
                hotkey,
                status,
            ));
        }
        matches.sort_unstable_by_key(|&(rank, alias, hotkey, _)| {
            let missing = rank.3.is_empty();
            let unassigned = needle.is_empty() && alias.is_none() && hotkey.is_none();
            (missing != repairs_first, unassigned, rank)
        });
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|((_, _, secondary, title, key), alias, hotkey, status)| {
                let missing = title.is_empty();
                let browse = op == "browse" && !missing;
                let title = if missing {
                    match alias {
                        Some(alias) => format!("Alias {alias} · {key}"),
                        None => key.clone(),
                    }
                } else {
                    title.clone()
                };
                let label = match op {
                    "alias" => format!("Set alias {value}"),
                    "hotkey" => format!("Set hotkey {value}"),
                    "unalias" => "Remove alias".into(),
                    "unbind" => "Remove hotkey".into(),
                    _ if browse => "Assign Shortcut".into(),
                    _ => "Copy command key".into(),
                };
                let mut subtitle = status.to_owned();
                if let Some(chord) = hotkey {
                    let chord = cast_config::shortcut_label(chord, self.config.general.show_hyper);
                    subtitle.push_str(&format!(" · {chord}"));
                }
                if !missing {
                    if let Some(alias) = alias {
                        subtitle.push_str(&format!(" · Alias: {alias}"));
                    }
                    subtitle.push_str(&format!(" · {key}"));
                }
                let mut result = row(
                    key,
                    if table.is_empty() {
                        title
                    } else {
                        format!("{label} · {title}")
                    },
                    subtitle,
                    if browse {
                        "record"
                    } else if table.is_empty() {
                        "copy"
                    } else {
                        table
                    },
                    &label,
                );
                let mut add = |id: &str, title: &str| {
                    result.actions.push(ActionNode {
                        id: ActionId(id.into()),
                        title: title.into(),
                        shortcut: None,
                        destructive: matches!(id, "remove-hotkey" | "remove-alias"),
                        section: None,
                    })
                };
                if table.is_empty() {
                    if !browse && !missing {
                        add("record", "Assign Shortcut");
                    }
                    if !missing && !secondary {
                        add("edit-alias", "Edit Alias");
                    }
                    if hotkey.is_some() {
                        add("copy-hotkey", "Copy Shortcut");
                        add("remove-hotkey", "Remove Shortcut");
                    }
                    add("reset-hotkey", "Reset Shortcut to Inherited Value");
                    if alias.is_some() {
                        add("copy-alias", "Copy Alias");
                        add("remove-alias", "Remove Alias");
                    }
                    if !secondary {
                        add("reset-alias", "Reset Alias to Inherited Value");
                    }
                    if browse {
                        add("copy", "Copy Command Key");
                    }
                }
                if missing {
                    result
                        .payload
                        .insert("group".into(), "Repair unavailable bindings".into());
                } else if repairs_first {
                    result
                        .payload
                        .insert("group".into(), "Available commands".into());
                }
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
        if !self.targets.contains_key(key) && !(action == "hotkeys" && key.starts_with("context:"))
        {
            return PluginActionOutcome::Error("Unknown command".into());
        }
        let action = match action {
            "remove-hotkey" => "hotkeys",
            "remove-alias" => "aliases",
            other => other,
        };
        match action {
            "copy-hotkey" | "copy-alias" => {
                let (bindings, hud) = if action == "copy-hotkey" {
                    (&self.config.hotkeys, "Copied shortcut")
                } else {
                    (&self.config.aliases, "Copied alias")
                };
                bindings
                    .get(key)
                    .map(|binding| settings::copy_text(binding, hud))
                    .unwrap_or_else(|| PluginActionOutcome::Error("Binding not found".into()))
            }
            "copy" => PluginActionOutcome::CopyToClipboard {
                text: key.clone(),
                concealed: false,
                hud: Some("Copied command key".into()),
                hide_overlay: true,
            },
            "hotkeys" | "aliases" => config_edit::edit_config_for(self.profile, |doc| {
                write(doc, self.family, action, key, value)
            }),
            "reset-hotkey" | "reset-alias" => config_edit::edit_config_for(self.profile, |doc| {
                let section = if action == "reset-hotkey" {
                    "hotkeys"
                } else {
                    "aliases"
                };
                reset(doc, self.family, section, key)
            }),
            _ => PluginActionOutcome::Error(HELP.into()),
        }
    }
}

/// Remove one override, including an explicit unbind. An empty string would
/// suppress the parent layer rather than restore it.
pub(super) fn reset(
    doc: &mut toml_edit::DocumentMut,
    family: &str,
    section: &str,
    key: &str,
) -> Result<(), String> {
    let local = doc
        .get_mut("os")
        .and_then(|os| os.get_mut(family))
        .and_then(|os| os.get_mut(section))
        .and_then(toml_edit::Item::as_table_like_mut);
    if local.is_some_and(|table| table.remove(key).is_some()) {
        return Ok(());
    }
    if let Some(shared) = doc
        .get_mut(section)
        .and_then(toml_edit::Item::as_table_like_mut)
    {
        shared.remove(key);
    }
    Ok(())
}

pub(super) fn write(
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
    #[test]
    fn reset_unbind_restores_shared_then_default_shortcut() {
        let key = "builtin.clipboard:history";
        let mut doc = format!("[hotkeys]\n'{key}'='ctrl-alt-c'\n[os.macos.hotkeys]\n'{key}'=''")
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        for expected in ["ctrl-alt-c", "mod-shift-v"] {
            super::reset(&mut doc, "macos", "hotkeys", key).unwrap();
            let cfg = cast_config::AeroCastConfig::parse_for_profile(
                &doc.to_string(),
                cast_platform::OsProfile::Macos,
            )
            .unwrap();
            assert_eq!(cfg.hotkeys[key], expected);
        }
    }

    use super::*;
    #[test]
    fn shortcut_manager_exact_missing_id_beats_active_prefix_before_limit() {
        let profile = cast_platform::OsProfile::Macos;
        let mut config = AeroCastConfig::default_for_profile(profile);
        config.aliases = BTreeMap::from([
            ("demo:foo".into(), "old".into()),
            ("demo:food".into(), "other".into()),
        ]);
        config.hotkeys.clear();
        let mut editor = Editor {
            config,
            profile,
            family: profile.family(),
            targets: BTreeMap::new(),
        };
        let mut active = row("foobar", "Foobar".into(), String::new(), "run", "Run");
        active.stable_key = StableCommandKey::new("demo", "foobar");
        editor.set_shortcut_targets(&mut [&active].into_iter());
        let find = |query, limit| editor.search(query, limit, &|| false).unwrap();
        assert_eq!(find("", 1)[0].payload["key"], "demo:foobar");
        let exact = find("demo:foo", 1);
        assert_eq!(exact[0].payload["key"], "demo:foo");
        assert_eq!(exact[0].actions[0].id.0, "copy");
        assert_eq!(exact[0].payload["group"], "Repair unavailable bindings");
        let rows = find("DEMO:FOO", 3);
        assert_eq!(rows[0].payload, exact[0].payload);
        assert_eq!(rows[1].payload["group"], rows[0].payload["group"]);
        assert_eq!(rows[1].payload["key"], "demo:food");
        assert_eq!(rows[2].payload["key"], "demo:foobar");
        assert_eq!(rows[2].payload["group"], "Available commands");
        assert_eq!(rows[2].actions[0].id.0, "record");
    }

    #[test]
    fn shortcut_manager_prioritizes_assigned_then_active_then_repairs() {
        let profile = cast_platform::OsProfile::Macos;
        let mut config = AeroCastConfig::default_for_profile(profile);
        config.aliases = BTreeMap::from([
            ("builtin.shortcuts:z".into(), "zoom".into()),
            ("gone:one".into(), "old".into()),
        ]);
        config.hotkeys = BTreeMap::from([
            ("builtin.shortcuts:y".into(), "ctrl-y".into()),
            ("gone:two".into(), "ctrl-g".into()),
        ]);
        let mut editor = Editor {
            config,
            profile,
            family: profile.family(),
            targets: BTreeMap::new(),
        };
        let commands = ["a", "y", "z"].map(|id| row(id, id.into(), String::new(), "run", id));
        editor.set_shortcut_targets(&mut commands.iter());
        let find = |q| editor.search(q, 10, &|| false).unwrap();
        let rows = find("");
        assert_eq!(rows[0].actions[0].id.0, "record");
        assert_eq!(
            rows[..3].iter().map(|r| r.title.as_str()).collect::<Vec<_>>(),
            ["y", "z", "a"]
        );
        assert!(rows[..3].iter().all(|r| !r.payload.contains_key("group")));
        let repairs = find("disabled");
        assert_eq!(repairs.len(), 2);
        for (row, repair) in rows[3..].iter().zip(&repairs) {
            assert_eq!(row.payload["group"], "Repair unavailable bindings");
            assert_eq!(row.title, repair.title);
            assert_eq!(row.actions[0].id.0, "copy");
            assert_eq!(find(&row.payload["key"])[0].title, row.title);
        }
        assert!(find("old")[0].title.contains("old"));
        assert!(find("ctrl-g")[0].title.contains("gone:two"));
        let hint = editor
            .search_placeholder(&StableCommandKey::new(ID, "manage"), "manage")
            .unwrap();
        assert!(!hint.contains("Enter to record"));
    }

    #[test]
    fn browses_each_action_and_keeps_context_and_stale_bindings_manageable() {
        let profile = cast_platform::OsProfile::Macos;
        let config = AeroCastConfig::parse_for_profile(
            "[hotkeys]\n'context:[builtin.files]copy' = 'ctrl-y'\n'gone:app' = 'ctrl-g'\n'example:tool#change' = 'ctrl-t'",
            profile,
        ).unwrap();
        let mut editor = Editor {
            config,
            profile,
            family: profile.family(),
            targets: BTreeMap::new(),
        };
        let mut entry = row("tool", "Example".into(), String::new(), "run", "Run");
        entry.stable_key = StableCommandKey::new("example", "tool");
        let mut other = entry.actions[0].clone();
        other.id = ActionId("change".into());
        other.title = "Edit Item".into();
        entry.actions.push(other);
        editor.set_shortcut_targets(&mut [&entry].into_iter());
        let find = |q| editor.search(q, 4096, &|| false).unwrap();
        assert!(editor.search_on_empty());
        let all = find("");
        assert!(
            all.iter()
                .any(|r| r.payload["key"] == "context:[builtin.files]copy")
        );
        let tool = find("example:tool");
        assert_eq!(tool.len(), 2);
        assert_eq!(tool[0].payload["key"], "example:tool");
        assert_eq!(tool[1].payload["key"], "example:tool#change");
        assert_eq!(find("edit ctrl-t")[0].actions[0].id.0, "record");
        let assigned = find("list example:tool#change").remove(0);
        assert!(assigned.actions.iter().any(|a| a.id.0 == "record"));
        assert!(!assigned.actions.iter().any(|a| a.id.0 == "edit-alias"));
        assert!(
            matches!(editor.execute(&assigned.stable_key, "copy-hotkey", &assigned.payload, None),
            PluginActionOutcome::CopyToClipboard { text, .. } if text == "ctrl-t")
        );
        assert_eq!(find("alias ex example:tool").len(), 1);
        assert_eq!(find("gone:app")[0].actions[0].id.0, "copy");
        assert_eq!(find("unbind gone:app")[0].actions[0].id.0, "hotkeys");

        let mut exact = row("other", "Exact".into(), String::new(), "run", "Run");
        exact.stable_key = StableCommandKey::new("example", "tool#change");
        for pair in [[&entry, &exact], [&exact, &entry]] {
            editor.set_shortcut_targets(&mut pair.into_iter());
            let rows = editor.search("example:tool#change", 5, &|| false).unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].payload["key"], "example:tool#change");
            assert_eq!(rows[1].payload["key"], "context:[example:tool]change");
            assert!(
                rows[1]
                    .subtitle
                    .as_deref()
                    .unwrap()
                    .contains("Key collision")
            );
            assert!(!rows[1].subtitle.as_deref().unwrap().contains("ctrl-t"));
        }
        entry.stable_key = StableCommandKey::new("example", "tool]");
        exact.stable_key = StableCommandKey::new("example", "tool]#change");
        editor.set_shortcut_targets(&mut [&entry, &exact].into_iter());
        let rows = editor.search("example:tool]#change", 5, &|| false).unwrap();
        assert_eq!(rows[0].payload["key"], "example:tool]#change");
        assert_eq!(rows[1].actions[0].id.0, "record");
        assert_eq!(rows[1].payload["key"], "context:[]13:example:tool]change");
    }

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
        let mut entry = row(
            "search",
            "Search Files".into(),
            String::new(),
            "open",
            "Open",
        );
        entry.stable_key = key.clone();
        editor.set_shortcut_targets(&mut [&entry].into_iter());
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
