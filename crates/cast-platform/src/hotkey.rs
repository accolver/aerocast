//! Shared by config validation and desktop shortcut dispatch.
//! Normalize standard chords, Hyper (`mod-ctrl-alt-shift`) and Meh (`ctrl-alt-shift`).
//! Recognize modifier-only double taps so validation can explain why they are unsupported.

/// A desktop that can acquire and release individual chords. Calls run on
/// the thread owning the native handles. Command identities never cross here.
pub trait Registrar {
    fn register(&mut self, chord: &str) -> Result<(), String>;
    fn unregister(&mut self, chord: &str) -> Result<(), String>;
}

/// Registered chords use the system modifier, unlike local Ctrl shortcuts.
pub fn display(value: &str, profile: crate::OsProfile) -> String {
    use crate::OsProfile;
    if value.starts_with("Hyper+") {
        return value.into();
    }
    let Ok(chord) = canonical(value) else {
        return value.into();
    };
    let mac = profile == OsProfile::Macos;
    let mut label = String::new();
    for part in chord.split('-') {
        if !mac && !label.is_empty() && !label.ends_with(' ') {
            label.push('+');
        }
        label.push_str(match (part, mac) {
            ("double", _) => "Double ",
            ("mod", true) => "⌘",
            ("mod", false) if profile == OsProfile::Windows => "Win",
            ("mod", false) => "Super",
            ("ctrl", true) => "⌃",
            ("ctrl", false) => "Ctrl",
            ("alt", true) => "⌥",
            ("alt", false) => "Alt",
            ("shift", true) => "⇧",
            ("shift", false) => "Shift",
            ("enter", true) => "↵",
            ("enter", false) => "Enter",
            ("tab", _) => "Tab",
            ("space", _) => "Space",
            _ => {
                label.push_str(&part.to_ascii_uppercase());
                continue;
            }
        });
    }
    label
}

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
                    "Unsupported double-tap modifier in '{spec}'; use a chord such as ctrl-space"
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
            "Expected modifier and key, e.g. mod-shift-v or hyper-k, got '{spec}'"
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
        assert_eq!(
            canonical("Hyper+Space").unwrap(),
            "mod-ctrl-alt-shift-space"
        );
        assert_eq!(canonical("meh-t").unwrap(), "ctrl-alt-shift-t");
        assert_eq!(canonical("double-shift").unwrap(), "double-shift");
        assert_eq!(canonical("Double+Command").unwrap(), "double-mod");
        assert!(is_double_tap("double-shift"));
        assert!(!is_double_tap("mod-shift-v"));
        assert!(canonical("double-a").is_err());
        assert!(canonical("hyper-cmd-k").is_err());
    }
}
