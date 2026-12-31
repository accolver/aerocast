use cast_protocol::{ActionPanelModel, LocalEnter, SessionId, UiIntent};

pub(super) fn preset_id(action: &str) -> Option<&str> {
    let (field, id) = action.split_once(':')?;
    matches!(field, "preset" | "light-theme" | "dark-theme").then_some(id)
}

pub(super) fn local_enter(stroke: &gpui::Keystroke, mac: bool) -> Option<LocalEnter> {
    let m = stroke.modifiers;
    if stroke.key != "enter" || m.alt || m.function {
        return None;
    }
    if !m.control && !m.platform && !m.shift {
        return Some(LocalEnter::Plain);
    }
    if m.platform != mac || m.control == mac {
        return None;
    }
    Some(if m.shift {
        LocalEnter::ModShift
    } else {
        LocalEnter::Mod
    })
}

pub(super) fn enter(
    panel: &ActionPanelModel,
    session_id: SessionId,
    stroke: &gpui::Keystroke,
    mac: bool,
) -> Option<UiIntent> {
    let key = local_enter(stroke, mac)?;
    if key == LocalEnter::Plain {
        return panel.run_selected(session_id);
    }
    let (index, action) = key.resolve(&panel.actions)?;
    Some(UiIntent::ActionPanelClick {
        session_id,
        revision: panel.revision,
        index,
        action_id: action.id.clone(),
    })
}

pub(super) fn shortcut(value: &str, profile: cast_platform::OsProfile) -> String {
    let mac = profile == cast_platform::OsProfile::Macos;
    // Local accelerators use Ctrl outside macOS; global chords use the system key.
    match value {
        "Enter" => return if mac { "↵" } else { "Enter" }.into(),
        "Mod+Enter" => return if mac { "⌘↵" } else { "Ctrl+Enter" }.into(),
        "Mod+Shift+Enter" => return if mac { "⌘⇧↵" } else { "Ctrl+Shift+Enter" }.into(),
        _ => {}
    }
    cast_platform::hotkey::display(value, profile)
}

pub(super) fn placeholder(themes: bool) -> &'static str {
    if themes { "Filter themes…" } else { "Search for actions…" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_enter_requires_exact_platform_modifiers() {
        for (key, mac) in [
            ("shift-enter", false),
            ("cmd-enter", false),
            ("ctrl-enter", true),
            ("ctrl-alt-enter", false),
            ("cmd-shift-alt-enter", true),
            ("cmd-ctrl-enter", true),
        ] {
            let stroke = gpui::Keystroke::parse(key).unwrap();
            assert_eq!(local_enter(&stroke, mac), None, "{key}");
        }
        let mut stroke = gpui::Keystroke::parse("cmd-shift-enter").unwrap();
        assert_eq!(local_enter(&stroke, true), Some(LocalEnter::ModShift));
        stroke.modifiers.function = true;
        assert_eq!(local_enter(&stroke, true), None);
    }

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
        panel.selected_index = Some(1);
        assert_eq!(press(&panel, "enter", false), panel.run_selected(SessionId(7)));
        assert!(matches!(
            press(&panel, "ctrl-shift-enter", false),
            Some(UiIntent::ActionPanelClick { index: 1, .. })
        ));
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
        use cast_platform::OsProfile::{LinuxX11, Macos, Windows};
        assert_eq!(shortcut("Mod+Shift+Enter", LinuxX11), "Ctrl+Shift+Enter");
        assert_eq!(shortcut("Mod+Shift+Enter", Windows), "Ctrl+Shift+Enter");
        assert_eq!(shortcut("Mod+Shift+Enter", Macos), "⌘⇧↵");
        assert_eq!(shortcut("mod-alt-k", Macos), "⌘⌥K");
        assert_eq!(shortcut("mod-alt-k", LinuxX11), "Super+Alt+K");
        assert_eq!(shortcut("mod-alt-k", Windows), "Win+Alt+K");
        assert_eq!(shortcut("Hyper+K", LinuxX11), "Hyper+K");
        assert_eq!(shortcut("double-mod", LinuxX11), "Double Super");
        assert_eq!(shortcut("F2", Macos), "F2");
    }
}
