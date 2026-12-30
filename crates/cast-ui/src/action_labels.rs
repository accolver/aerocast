pub(super) fn shortcut(value: &str, mac: bool) -> String {
    // Local launcher accelerators use Ctrl on Linux. Registered hotkeys use
    // the platform key (Super) for `mod`, independently of launcher shortcuts.
    match value {
        "Enter" => return if mac { "↵" } else { "Enter" }.into(),
        "Mod+Enter" => return if mac { "⌘↵" } else { "Ctrl+Enter" }.into(),
        "Mod+Shift+Enter" => return if mac { "⌘⇧↵" } else { "Ctrl+Shift+Enter" }.into(),
        _ if value.starts_with("Hyper+") => return value.into(),
        _ => {}
    }
    let Ok(chord) = cast_platform::hotkey::canonical(value) else {
        return value.into();
    };
    let mut label = String::new();
    for part in chord.split('-') {
        if !mac && !label.is_empty() && !label.ends_with(' ') {
            label.push('+');
        }
        let token = match (part, mac) {
            ("double", _) => "Double ",
            ("mod", true) => "⌘",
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
        };
        label.push_str(token);
    }
    label
}

pub(super) fn placeholder(themes: bool) -> &'static str {
    if themes { "Filter themes…" } else { "Search for actions…" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_picker_and_actions_have_distinct_filter_hints() {
        assert_eq!(placeholder(true), "Filter themes…");
        assert_eq!(placeholder(false), "Search for actions…");
    }

    #[test]
    fn theme_picker_and_general_shortcuts_use_native_labels() {
        assert_eq!(shortcut("Mod+Shift+Enter", false), "Ctrl+Shift+Enter");
        assert_eq!(shortcut("Mod+Shift+Enter", true), "⌘⇧↵");
        assert_eq!(shortcut("mod-alt-k", true), "⌘⌥K");
        assert_eq!(shortcut("mod-alt-k", false), "Super+Alt+K");
        assert_eq!(shortcut("Hyper+K", false), "Hyper+K");
        assert_eq!(shortcut("double-mod", false), "Double Super");
        assert_eq!(shortcut("F2", true), "F2");
    }
}
