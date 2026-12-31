use super::*;
use cast_platform::hotkey::canonical;

pub fn shortcut_label(chord: &str, show_hyper: bool) -> String {
    if show_hyper
        && let Ok(normalized) = canonical(chord)
        && let Some(key) = normalized.strip_prefix("mod-ctrl-alt-shift-")
    {
        return format!("Hyper+{}", key.to_ascii_uppercase());
    }
    chord.to_owned()
}

impl AeroCastConfig {
    /// Empty brackets were invalid in the original syntax, so this escape
    /// cannot reinterpret any existing scope or action. Length is UTF-8 bytes.
    pub fn scoped_hotkey(scope: &str, action: &str) -> String {
        if scope.contains(']') {
            format!("context:[]{}:{scope}{action}", scope.len())
        } else {
            format!("context:[{scope}]{action}")
        }
    }

    /// `context:action` or `context:[provider-or-stable-key]action`.
    /// The action ID is opaque and may itself contain colons.
    pub fn context_hotkey(key: &str) -> Option<(Option<&str>, &str)> {
        let spec = key.strip_prefix("context:")?;
        let (scope, action) = if let Some(sized) = spec.strip_prefix("[]") {
            let (len, body) = sized.split_once(':')?;
            let n = len.parse::<usize>().ok()?;
            let (scope, action) = body.split_at_checked(n)?;
            if !scope.contains(']') || len != n.to_string() {
                return None;
            }
            (Some(scope), action)
        } else if let Some(scoped) = spec.strip_prefix('[') {
            let (scope, action) = scoped.split_once(']')?;
            if scope.trim().is_empty() {
                return None;
            }
            (Some(scope), action)
        } else {
            (None, spec)
        };
        (!action.trim().is_empty()).then_some((scope, action))
    }
}

pub(super) fn layer(
    cfg: &mut AeroCastConfig,
    table: &toml::map::Map<String, toml::Value>,
    errors: &mut Vec<String>,
) {
    for (name, values) in [("aliases", &mut cfg.aliases), ("hotkeys", &mut cfg.hotkeys)] {
        let Some(raw) = table.get(name) else { continue };
        let Some(bindings) = raw.as_table() else {
            errors.push(format!("{name} must be a table"));
            continue;
        };
        for (key, value) in bindings {
            let Some(text) = value.as_str() else {
                errors.push(format!(
                    "{name}.{key} must be a string (quote the command key)"
                ));
                continue;
            };
            if !key
                .split_once(':')
                .is_some_and(|(p, c)| !p.trim().is_empty() && !c.trim().is_empty())
                || key.chars().any(char::is_control)
                || (name == "hotkeys"
                    && key.starts_with("context:")
                    && AeroCastConfig::context_hotkey(key).is_none())
            {
                errors.push(format!("Invalid command key '{key}' in {name}"));
            } else if text.is_empty() {
                values.remove(key);
            } else {
                values.insert(key.clone(), text.to_owned());
            }
        }
    }
}

pub(super) fn validate(cfg: &AeroCastConfig, errors: &mut Vec<String>) {
    let mut seen = BTreeMap::new();
    for (key, value) in std::iter::once(("general.hotkey", &cfg.general.hotkey))
        .chain(cfg.hotkeys.iter().map(|(k, v)| (k.as_str(), v)))
    {
        match canonical(value) {
            Ok(chord) if cast_platform::hotkey::is_double_tap(&chord) => {
                errors.push(format!(
                    "{key}: modifier-only double taps ('{value}') are not supported; include a non-modifier key, e.g. ctrl-space"
                ));
            }
            Ok(chord) => {
                if let Some(previous) = seen.insert(chord, key) {
                    errors.push(format!("Hotkey '{value}' conflicts: {key} and {previous}"));
                }
            }
            Err(e) => errors.push(format!("{key}: {e}")),
        }
    }
    let mut aliases = BTreeMap::new();
    for (key, alias) in &cfg.aliases {
        if alias.is_empty() || alias.chars().any(|c| c.is_whitespace() || c.is_control()) {
            errors.push(format!("Invalid alias for {key}"));
        } else if let Some(previous) = aliases.insert(alias.to_ascii_lowercase(), key) {
            errors.push(format!("Alias '{alias}' conflicts: {key} and {previous}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todoist_alias_respects_existing_aliases_and_explicit_removal() {
        let parse = |suffix: &str| {
            AeroCastConfig::parse_for_profile(
                &format!("[plugins.'builtin.todoist']\nenabled=true\n{suffix}"),
                OsProfile::Macos,
            )
            .unwrap()
            .aliases
        };
        let key = "builtin.todoist:search";
        assert_eq!(parse("")[key], "t");
        assert!(!parse("[aliases]\n'other:action'='T'").contains_key(key));
        assert!(!parse("[os.macos.aliases]\n'builtin.todoist:search'=''").contains_key(key));
    }
    #[test]
    fn scoped_shortcut_round_trip_preserves_opaque_ids() {
        for scope in ["example:one", "example:é]#[]", "provider]"] {
            let key = AeroCastConfig::scoped_hotkey(scope, "]copy:#]");
            assert_eq!(
                AeroCastConfig::context_hotkey(&key),
                Some((Some(scope), "]copy:#]"))
            );
            let raw = format!("[hotkeys]\n'{key}' = 'ctrl-shift-k'");
            let config = AeroCastConfig::parse_for_profile(&raw, OsProfile::Macos).unwrap();
            assert_eq!(config.hotkeys[&key], "ctrl-shift-k");
        }
        assert_eq!(
            AeroCastConfig::scoped_hotkey("files", "]open"),
            "context:[files]]open"
        );
        assert_eq!(
            AeroCastConfig::context_hotkey("context:copy]"),
            Some((None, "copy]"))
        );
        for bad in [
            "[]1:é]run",
            "[]9:x]run",
            "[]2:x]",
            "[]0:run",
            "[]02:x]run",
            "[]9999999999999999999999999:x]run",
        ] {
            assert!(AeroCastConfig::context_hotkey(&format!("context:{bad}")).is_none());
        }
    }
    #[test]
    fn action_hotkeys_keep_scopes_and_validate_chord_conflicts() {
        let parse = |s: &str| AeroCastConfig::parse_for_profile(s, OsProfile::Macos);
        let raw = r#"[hotkeys]
            "builtin.settings:search#open" = "mod-shift-o"
            "context:[builtin.settings:clipboard.enabled]set:true" = "ctrl-shift-e"
            "context:copy" = "ctrl-shift-c"
        "#;
        assert!(parse(raw).is_ok());
        assert!(parse(&format!("{raw}\"context:paste\" = 'Shift+Command+O'")).is_err());
        for invalid in ["context:[]run", "context:[provider]", "context:[provider"] {
            assert!(parse(&format!("[hotkeys]\n\"{invalid}\" = 'ctrl-shift-o'")).is_err());
        }
    }

    #[test]
    fn checks_effective_bindings_after_os_overrides() {
        let parse = |s: &str| AeroCastConfig::parse_for_profile(s, OsProfile::Macos);
        for chord in [
            "Space+Option",
            "Shift+Command+V",
            "cmd",
            "ctrl-c-d",
            "mod-super-t",
            "bad-key",
            "v",
        ] {
            assert!(parse(&format!("[hotkeys]\n\"builtin.files:search\" = '{chord}'")).is_err());
        }
        assert!(parse("[aliases]\n\"builtin.files:search\" = 'CB'").is_err());
        assert!(parse("[aliases]\n\"builtin.files:search\" = 'emoji foo'").is_err());
        let cfg = parse(
            r#"
            [hotkeys]
            "builtin.files:search" = "Shift+Command+V"
            [os.macos.hotkeys]
            "builtin.clipboard:history" = ""
        "#,
        )
        .unwrap();
        assert_eq!(cfg.hotkeys.len(), 1);
        assert_eq!(cfg.hotkeys["builtin.files:search"], "Shift+Command+V");
    }
}
