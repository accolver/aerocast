//! Shared by config validation, desktop shortcut dispatch and Carbon.
//! Supports standard chords (`mod-shift-v`), Hyperkey (`hyper-k` -> `mod-ctrl-alt-shift-k`),
//! Meh (`meh-k` -> `ctrl-alt-shift-k`), and double-tap modifier triggers (`double-shift`,
//! `double-mod`, `double-alt`, `double-ctrl`).

pub fn is_double_tap(canonical_spec: &str) -> bool {
    matches!(
        canonical_spec,
        "double-mod" | "double-ctrl" | "double-alt" | "double-shift"
    )
}

pub fn canonical(spec: &str) -> Result<String, String> {
    let trimmed = spec.trim();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("double-")
        .or_else(|| lower.strip_prefix("double+"))
    {
        let modifier = match rest.trim() {
            "cmd" | "command" | "super" | "mod" => "mod",
            "ctrl" | "control" => "ctrl",
            "alt" | "opt" | "option" => "alt",
            "shift" => "shift",
            _ => {
                return Err(format!(
                    "Unsupported double-tap modifier in '{spec}'; use double-shift, double-mod, double-alt or double-ctrl"
                ));
            }
        };
        return Ok(format!("double-{modifier}"));
    }

    let mut modifiers = [false; 4];
    let mut key = None;
    for part in lower.split(['-', '+']).map(str::trim) {
        match part {
            "hyper" => {
                if modifiers.iter().any(|&set| set) {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
                modifiers = [true, true, true, true];
            }
            "meh" => {
                if modifiers[1] || modifiers[2] || modifiers[3] {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
                modifiers[1] = true;
                modifiers[2] = true;
                modifiers[3] = true;
            }
            "cmd" | "command" | "super" | "mod" => {
                if std::mem::replace(&mut modifiers[0], true) {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
            }
            "ctrl" | "control" => {
                if std::mem::replace(&mut modifiers[1], true) {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
            }
            "alt" | "opt" | "option" => {
                if std::mem::replace(&mut modifiers[2], true) {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
            }
            "shift" => {
                if std::mem::replace(&mut modifiers[3], true) {
                    return Err(format!("Repeated modifier in '{spec}'"));
                }
            }
            other => {
                let name = match other {
                    "return" => "enter",
                    "space" | "enter" | "tab" => other,
                    s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => s,
                    _ => return Err(format!("Unsupported key in '{spec}'")),
                };
                if key.replace(name).is_some() {
                    return Err(format!("Only one key allowed in '{spec}'"));
                }
            }
        }
    }
    if !modifiers.contains(&true) || key.is_none() {
        return Err(format!(
            "Expected modifier and key, e.g. mod-shift-v, hyper-k or double-shift, got '{spec}'"
        ));
    }
    Ok(["mod", "ctrl", "alt", "shift"]
        .into_iter()
        .zip(modifiers)
        .filter_map(|(name, set)| set.then_some(name))
        .chain(key)
        .collect::<Vec<_>>()
        .join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonicalizes_hyper_meh_and_double_tap_triggers() {
        assert_eq!(canonical("hyper-k").unwrap(), "mod-ctrl-alt-shift-k");
        assert_eq!(canonical("Hyper+Space").unwrap(), "mod-ctrl-alt-shift-space");
        assert_eq!(canonical("meh-t").unwrap(), "ctrl-alt-shift-t");
        assert_eq!(canonical("double-shift").unwrap(), "double-shift");
        assert_eq!(canonical("Double+Command").unwrap(), "double-mod");
        assert!(is_double_tap("double-shift"));
        assert!(!is_double_tap("mod-shift-v"));
        assert!(canonical("double-a").is_err());
        assert!(canonical("hyper-cmd-k").is_err());
    }
}
