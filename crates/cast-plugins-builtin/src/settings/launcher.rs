use super::*;
use cast_platform::hotkey::canonical;
use std::collections::BTreeSet;

const FALLBACK_TITLE: &str = "Fallback Commands";
const DISABLED_TITLE: &str = "Enable or Disable Commands";

pub(super) fn browse_mode(query: &str) -> Option<&str> {
    let mode = query.split_whitespace().next()?;
    match mode {
        "fallback" if exact_label(query, FALLBACK_TITLE) => None,
        "commands" | "fallback" => Some(mode),
        _ => None,
    }
}

const SUGGESTIONS: [(&str, &str, &str); 3] = [
    (
        "builtin.clipboard:history",
        "Clipboard History",
        "ctrl-alt-mod-c",
    ),
    (
        "builtin.todoist:quick-add",
        "Todoist Quick Add",
        "ctrl-alt-mod-t",
    ),
    ("builtin.files:search", "Search Files", "ctrl-alt-mod-f"),
];

pub(super) struct Controls {
    hotkey: String,
    show_hyper: bool,
    bindings: BTreeMap<String, String>,
    commands: BTreeMap<String, String>,
    disabled: BTreeSet<String>,
    fallbacks: Vec<String>,
}

fn row(group: &str, title: &str, hint: &str, key: &str, actions: Vec<ActionNode>) -> CatalogEntry {
    let mut item = entry(title, hint, actions);
    item.payload.insert("group".into(), group.into());
    item.payload.insert("setting".into(), key.into());
    item
}

pub(super) fn group_rows(rows: &mut [CatalogEntry]) {
    const ORDER: &[&str] = &[
        "General",
        "Launcher",
        "Shortcuts",
        "Keyboard",
        "Appearance",
        "Commands",
        "Plugins",
        "Sync",
        "Advanced",
    ];
    rows.sort_by(|a, b| {
        let group = |name: &str| ORDER.iter().position(|&v| v == name).unwrap_or(ORDER.len());
        let a = a.payload.get("group").map_or("", String::as_str);
        let b = b.payload.get("group").map_or("", String::as_str);
        group(a).cmp(&group(b)).then_with(|| a.cmp(b))
    });
}

impl Controls {
    pub(super) fn has_commands(&self, provider: &str) -> bool {
        let prefix = format!("{provider}:");
        self.commands
            .keys()
            .chain(&self.disabled)
            .any(|key| key.starts_with(&prefix))
    }

    pub(super) fn new(config: &AeroCastConfig) -> Self {
        Self {
            hotkey: config.general.hotkey.clone(),
            show_hyper: config.general.show_hyper,
            bindings: config.hotkeys.clone(),
            commands: BTreeMap::new(),
            disabled: config.search.disabled_commands.clone(),
            fallbacks: config.search.fallback_commands.clone(),
        }
    }

    pub(super) fn index(&mut self, targets: &mut dyn Iterator<Item = &CatalogEntry>) {
        self.commands = targets
            .filter(|entry| entry.plugin_id.as_str() != "builtin.settings")
            .map(|entry| (entry.stable_key.0.clone(), entry.title.clone()))
            .collect();
    }

    pub(super) fn rows(&self, query: &str, family: &str, limit: usize) -> Vec<CatalogEntry> {
        let mut rows = Vec::new();
        let matches = |label: &str| query.split_whitespace().all(|word| label.contains(word));
        if self.commands.contains_key("builtin.shortcuts:manage")
            && matches("shortcuts manage aliases & hotkeys keyboard bindings actions")
        {
            rows.push(row(
                "Shortcuts",
                "Manage Aliases & Hotkeys",
                "Search commands and assign a shortcut to any action.",
                "shortcuts.manage",
                vec![action("manage-shortcuts", "Manage Shortcuts")],
            ));
        }
        let custom = query
            .strip_prefix("launcher hotkey ")
            .and_then(|s| canonical(s).ok());
        if custom.is_some() || matches("general.hotkey launcher hotkey") {
            let mut actions = Vec::new();
            if let Some(chord) = custom {
                actions.push(action(
                    &format!("launcher:hotkey:{chord}"),
                    &format!(
                        "Set to {}",
                        cast_config::shortcut_label(&chord, self.show_hyper)
                    ),
                ));
            } else {
                actions.push(action("record-launcher", "Record Launcher Hotkey"));
                for chord in ["alt-space", "mod-space", "mod-alt-space", "ctrl-space"] {
                    if canonical(&self.hotkey).ok() != canonical(chord).ok() {
                        let label = format!("Set to {chord}");
                        actions.push(action(&format!("launcher:hotkey:{chord}"), &label));
                    }
                }
            }
            actions.push(action("launcher:reset", "Reset Launcher Hotkey"));
            let mut item = row(
                "General",
                "Launcher Hotkey",
                if family == "macos" {
                    "Restart to apply changes."
                } else {
                    "Show or hide AeroCast."
                },
                "general.hotkey",
                actions,
            );
            item.payload.insert(
                "current".into(),
                cast_config::shortcut_label(&self.hotkey, self.show_hyper),
            );
            rows.push(item);
        }
        if family == "macos" {
            for (key, title, chord) in SUGGESTIONS {
                if !self.commands.contains_key(key)
                    || !matches(&format!("shortcuts suggested hotkey {title} {key}").to_lowercase())
                    || self
                        .bindings
                        .get(key)
                        .is_some_and(|value| canonical(value).ok() == canonical(chord).ok())
                {
                    continue;
                }
                let letter = chord.chars().last().unwrap().to_ascii_uppercase();
                rows.push(row(
                    "Shortcuts",
                    &format!("{title}   ⌃⌥⌘{letter}"),
                    "Use this global shortcut instead of the current binding.",
                    key,
                    vec![action("launcher:suggest", &format!("Assign ⌃⌥⌘{letter}"))],
                ));
            }
        }
        let mode = browse_mode(query);
        let command_matches = |group: &str, title: &str, key: &str| {
            mode.is_none() && matches(&format!("{group} {title} {key}").to_ascii_lowercase())
        };
        if command_matches("Launcher", FALLBACK_TITLE, "search.fallback-commands") {
            let mut item = row(
                "Launcher",
                FALLBACK_TITLE,
                "Type “fallback” and a command name to add it or change the order.",
                "search.fallback-commands",
                vec![action("find-fallback", "Browse Commands")],
            );
            item.payload
                .insert("current".into(), self.fallbacks.len().to_string());
            rows.push(item);
        }
        if command_matches("Commands", DISABLED_TITLE, "search.disabled-commands") {
            rows.push(row(
                "Commands",
                DISABLED_TITLE,
                "Hide individual commands and release their hotkeys without losing assignments.",
                "search.disabled-commands",
                vec![action("find-commands", "Browse Commands")],
            ));
        }
        let Some(mode) = mode else {
            return rows;
        };
        rows.clear();
        let fallback = mode == "fallback";
        let terms: Vec<_> = query.split_whitespace().skip(1).collect();
        let extras: BTreeSet<_> = if fallback {
            self.fallbacks.iter().collect()
        } else {
            self.disabled.iter().collect()
        };
        let mut targets: Vec<_> = self
            .commands
            .keys()
            .chain(
                extras
                    .into_iter()
                    .filter(|key| !self.commands.contains_key(*key)),
            )
            .collect();
        targets.sort_by_cached_key(|key| {
            let index = if fallback {
                self.fallbacks.iter().position(|k| k == *key)
            } else {
                None
            };
            (
                index.unwrap_or(usize::MAX),
                self.commands.get(*key).unwrap_or(key).to_lowercase(),
            )
        });
        for key in targets {
            if rows.len() >= limit {
                break;
            }
            let title = self.commands.get(key).unwrap_or(key);
            let label = format!("{title} {key}").to_lowercase();
            if !terms.iter().all(|word| {
                label.contains(word) || (*word == "disabled" && self.disabled.contains(key))
            }) {
                continue;
            }
            let mut item = if fallback {
                let (name, actions) = if let Some(i) = self.fallbacks.iter().position(|k| k == key)
                {
                    let mut actions = vec![action("launcher:remove", "Remove Fallback")];
                    if i > 0 {
                        actions.push(action("launcher:up", "Move Up"));
                    }
                    if i + 1 < self.fallbacks.len() {
                        actions.push(action("launcher:down", "Move Down"));
                    }
                    (format!("{}. {title}", i + 1), actions)
                } else {
                    (title.clone(), vec![action("launcher:add", "Add Fallback")])
                };
                row(FALLBACK_TITLE, &name, key, key, actions)
            } else {
                let enabled = !self.disabled.contains(key);
                let mut item = row(
                    "Commands",
                    title,
                    key,
                    key,
                    vec![action(
                        "launcher:toggle",
                        if enabled { "Disable" } else { "Enable" },
                    )],
                );
                item.payload
                    .insert("current".into(), if enabled { "On" } else { "Off" }.into());
                item
            };
            item.payload.insert("command".into(), key.clone());
            rows.push(item);
        }
        rows
    }

    pub(super) fn write(
        &self,
        doc: &mut DocumentMut,
        family: &str,
        op: &str,
        payload: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let key = payload.get("setting").ok_or("Missing setting")?;
        if key == "general.hotkey" && op == "reset" {
            return shortcuts::reset(doc, family, "general", "hotkey");
        }
        if key == "general.hotkey"
            && let Some(raw) = op.strip_prefix("hotkey:")
        {
            let chord = canonical(raw)?;
            if cast_platform::hotkey::is_double_tap(&chord) {
                return Err("Choose a shortcut with a non-modifier key".into());
            }
            return shortcuts::write(doc, family, "general", "hotkey", &chord);
        }
        if op == "suggest"
            && family == "macos"
            && self.commands.contains_key(key)
            && let Some((_, _, chord)) = SUGGESTIONS.iter().find(|(id, ..)| id == key)
        {
            return shortcuts::write(doc, family, "hotkeys", key, chord);
        }
        if payload.get("command") != Some(key)
            || !(self.commands.contains_key(key)
                || self.disabled.contains(key)
                || (op != "toggle" && self.fallbacks.contains(key)))
        {
            return Err("Unknown command".into());
        }
        let (path, values) = if op == "toggle" {
            let mut disabled = self.disabled.clone();
            if !disabled.remove(key) {
                disabled.insert(key.clone());
            }
            (
                "search.disabled-commands",
                disabled.into_iter().collect::<Vec<_>>(),
            )
        } else {
            let mut list = self.fallbacks.clone();
            match (op, list.iter().position(|k| k == key)) {
                ("add", None) if self.commands.contains_key(key) => list.push(key.clone()),
                ("remove", Some(_)) => list.retain(|k| k != key),
                ("up", Some(i)) if i > 0 => list.swap(i, i - 1),
                ("down", Some(i)) if i + 1 < list.len() => list.swap(i, i + 1),
                _ => return Err("Invalid fallback change".into()),
            }
            ("search.fallback-commands", list)
        };
        let list = values.into_iter().collect::<toml_edit::Array>();
        write_preference(doc, family, path, Value::Array(list))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;

    #[test]
    fn disabled_commands_and_ordered_fallbacks_edit_the_effective_layer() {
        let mut doc: DocumentMut = r#"
[search]
disabled-commands = ["builtin.files:search"]
[os.macos.search]
fallback-commands = ["builtin.quicklinks:web-search", "builtin.files:search"] # local
"#
        .parse()
        .unwrap();
        let load = |doc: &DocumentMut| {
            AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::Macos).unwrap()
        };
        let controls = Controls::new(&load(&doc));
        let command = controls.rows("commands disabled", "macos", 10).remove(0);
        controls
            .write(&mut doc, "macos", "toggle", &command.payload)
            .unwrap();
        assert!(load(&doc).search.disabled_commands.is_empty());
        let fallback = controls.rows("fallback files", "macos", 10).remove(0);
        controls
            .write(&mut doc, "macos", "up", &fallback.payload)
            .unwrap();
        assert_eq!(
            load(&doc).search.fallback_commands[0],
            "builtin.files:search"
        );
        assert!(doc.to_string().contains("# local"));
        assert!(doc["search"].get("fallback-commands").is_none());
    }

    #[test]
    fn suggestions_use_exact_command_and_respect_conflicts() {
        let profile = OsProfile::Macos;
        let mut controls = Controls::new(&AeroCastConfig::default_for_profile(profile));
        controls
            .commands
            .insert("builtin.todoist:quick-add".into(), "Quick Add".into());
        let row = controls.rows("todoist", "macos", 10).remove(0);
        let mut doc = DocumentMut::new();
        controls
            .write(&mut doc, "macos", "suggest", &row.payload)
            .unwrap();
        let cfg = AeroCastConfig::parse_for_profile(&doc.to_string(), profile).unwrap();
        assert_eq!(
            canonical(&cfg.hotkeys["builtin.todoist:quick-add"]),
            canonical("cmd+opt+ctrl+t")
        );
        doc["hotkeys"]["other:command"] = toml_edit::value("cmd+opt+ctrl+t");
        assert!(AeroCastConfig::parse_for_profile(&doc.to_string(), profile).is_err());
    }
}
