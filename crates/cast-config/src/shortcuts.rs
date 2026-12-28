use super::*;
use cast_platform::hotkey::canonical;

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
        if alias.is_empty()
            || alias.chars().any(|c| c.is_whitespace() || c.is_control())
        {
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
