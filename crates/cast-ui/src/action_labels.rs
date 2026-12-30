use cast_protocol::{ActionPanelModel, SessionId, UiIntent};

pub(super) fn preset_id(action: &str) -> Option<&str> {
    let (field, id) = action.split_once(':')?;
    matches!(field, "preset" | "light-theme" | "dark-theme").then_some(id)
}

pub(super) fn enter(
    panel: &ActionPanelModel,
    session_id: SessionId,
    stroke: &gpui::Keystroke,
    mac: bool,
) -> Option<UiIntent> {
    let m = stroke.modifiers;
    if m.alt || m.function {
        return None;
    }
    if !m.control && !m.platform && !m.shift {
        return panel.run_selected(session_id);
    }
    if m.platform != mac || m.control == mac {
        return None;
    }
    let hint = if m.shift { "Mod+Shift+Enter" } else { "Mod+Enter" };
    let mut matches = panel.actions.iter().enumerate()
        .filter(|(_, action)| action.shortcut.as_deref() == Some(hint));
    let (index, action) = matches.next()?;
    // Never guess between duplicate accelerators or fall back to the focused row.
    if matches.next().is_some() {
        return None;
    }
    Some(UiIntent::ActionPanelClick {
        session_id,
        revision: panel.revision,
        index,
        action_id: action.id.clone(),
    })
}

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
    fn theme_picker_panel_enter_only_runs_the_matching_visible_action() {
        use cast_protocol::{ActionId, ActionNode};
        let action = |name: &str, key: &str| ActionNode {
            id: ActionId(name.into()),
            title: name.into(),
            shortcut: Some(key.into()),
            destructive: false,
            section: None,
        };
        let mut panel = ActionPanelModel {
            theme_picker: None,
            recorder: None,
            revision: 42,
            filter_query: String::new(),
            target_item_id: None,
            selected_index: Some(0),
            actions: vec![
                action("open", "Enter"),
                action("copy", "Mod+Enter"),
                action("paste", "Mod+Shift+Enter"),
            ],
        };
        let press = |panel: &ActionPanelModel, key: &'static str, mac| {
            enter(panel, SessionId(7), &gpui::Keystroke::parse(key).unwrap(), mac)
        };
        assert_eq!(press(&panel, "enter", false), panel.run_selected(SessionId(7)));
        for (key, mac, index) in [
            ("ctrl-enter", false, 1),
            ("cmd-enter", true, 1),
            ("ctrl-shift-enter", false, 2),
        ] {
            assert_eq!(press(&panel, key, mac), Some(UiIntent::ActionPanelClick {
                session_id: SessionId(7),
                revision: 42,
                index,
                action_id: panel.actions[index].id.clone(),
            }));
        }
        panel.actions.remove(1);
        for (key, mac) in [("ctrl-enter", false), ("ctrl-enter", true), ("alt-enter", false)] {
            assert!(press(&panel, key, mac).is_none());
        }
        panel.actions.push(action("duplicate", "Mod+Shift+Enter"));
        assert!(press(&panel, "ctrl-shift-enter", false).is_none());
    }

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
