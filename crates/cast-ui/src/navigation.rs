//! Resolve launcher shortcuts before routing to the focused surface. Never
//! change key_char: text fields and IMEs own the original printable input.
use super::UiMailbox;
use cast_config::NavigationMode;
use gpui::Keystroke;

impl UiMailbox {
    pub fn set_keyboard_preferences(&self, general: &cast_config::GeneralConfig) {
        let mut state = self.latest.lock().expect("mailbox lock");
        state.show_hyper = general.show_hyper;
        #[cfg(target_os = "macos")]
        {
            state.auto_switch_input_source = general.auto_switch_input_source;
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn auto_switch_input_source(&self) -> bool {
        self.latest.lock().expect("mailbox lock").auto_switch_input_source
    }

    pub fn set_navigation(&self, mode: NavigationMode, page_navigation: bool) {
        let mut state = self.latest.lock().expect("mailbox lock");
        state.navigation_mode = mode;
        state.page_navigation = page_navigation;
    }

    pub(super) fn navigation_mode(&self) -> NavigationMode {
        self.latest.lock().expect("mailbox lock").navigation_mode
    }
}

pub(super) fn vim(mode: NavigationMode) -> bool {
    matches!(mode, NavigationMode::Vim | NavigationMode::Both)
}

pub(super) fn resolve(mode: NavigationMode, stroke: &Keystroke) -> &str {
    resolve_for_platform(mode, stroke, cfg!(target_os = "macos"))
}

pub(super) fn resolve_for_platform(
    mode: NavigationMode,
    stroke: &Keystroke,
    is_macos: bool,
) -> &str {
    let key = stroke.key.as_str();
    let m = stroke.modifiers;
    if m.function || m.alt || m.control == m.platform {
        return key;
    }
    if key == "k" {
        if is_macos {
            // On macOS, only Cmd+K opens Actions. Ctrl+K is reserved for Vim up
            // (or ignored outside Vim) and must never open Actions.
            if m.platform && !m.shift {
                return "actions";
            }
        } else {
            // On Windows/Linux, Ctrl+K opens Actions unless Vim claims Ctrl+K for up,
            // in which case Ctrl+Shift+K opens Actions.
            let action_shift = vim(mode);
            if m.control && m.shift == action_shift {
                return "actions";
            }
        }
    }
    if !m.control || m.shift {
        return key;
    }
    match key {
        "h" if vim(mode) => "escape",
        "j" if vim(mode) => "down",
        "k" if vim(mode) => "up",
        "l" if vim(mode) => "actions",
        "b" if matches!(mode, NavigationMode::Emacs | NavigationMode::Both) => "escape",
        "f" if matches!(mode, NavigationMode::Emacs | NavigationMode::Both) => "actions",
        // Default retains the launcher's original previous/next bindings.
        "p" if mode != NavigationMode::Vim => "up",
        "n" if mode != NavigationMode::Vim => "down",
        _ => key,
    }
}

pub(super) fn panel_rows(size: f32, height: f32) -> usize {
    // Allow two section headings, filter, shortcut assignment and outer insets.
    let available = height - crate::footer::HEIGHT - 92. - 2.8 * size;
    (available / (14. + 1.4 * size)).floor().clamp(1., 8.) as usize
}

#[test]
fn compact_picker_keeps_section_title_above_its_rows() {
    // Native small profile: 34 px options, two section titles, filter and assignment.
    assert!(panel_rows(14.4, 423.) * 34 + 40 + 92 + 50 <= 423);
}

// Single-step list movement wraps in core. Pages stop at the first/last
// item instead, including when the entire result set fits on one page.
pub(super) fn page_delta(key: &str, selected: Option<usize>, count: usize, rows: usize) -> i32 {
    let current = selected.unwrap_or(0);
    if key == "pageup" {
        -(current.min(rows) as i32)
    } else {
        count.saturating_sub(1).saturating_sub(current).min(rows) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NavigationMode::*;

    #[test]
    fn pages_stop_at_edges() {
        assert_eq!(page_delta("pagedown", Some(3), 5, 8), 1);
        assert_eq!(page_delta("pageup", Some(3), 5, 8), -3);
        assert_eq!(page_delta("pagedown", None, 0, 8), 0);
        assert_eq!(page_delta("pageup", Some(12), 20, 8), -8);
    }

    #[test]
    fn navigation_modes_and_action_conflict_linux_windows() {
        for (mode, expected) in [
            (Default, ["h", "j", "actions", "l", "b", "f", "up", "down"]),
            (Vim, ["escape", "down", "up", "actions", "b", "f", "p", "n"]),
            (
                Emacs,
                ["h", "j", "actions", "l", "escape", "actions", "up", "down"],
            ),
            (
                Both,
                ["escape", "down", "up", "actions", "escape", "actions", "up", "down"],
            ),
        ] {
            for (key, direction) in ["h", "j", "k", "l", "b", "f", "p", "n"]
                .into_iter()
                .zip(expected)
            {
                let mut stroke = Keystroke::parse(key).unwrap();
                stroke.modifiers.control = true;
                assert_eq!(resolve_for_platform(mode, &stroke, false), direction);
            }
            let alternate = Keystroke::parse("ctrl-shift-k").unwrap();
            assert_eq!(
                resolve_for_platform(mode, &alternate, false) == "actions",
                vim(mode)
            );
        }
    }

    #[test]
    fn macos_navigation_and_cmd_k_actions() {
        for (mode, expected) in [
            (Default, ["h", "j", "k", "l", "b", "f", "up", "down"]),
            (Vim, ["escape", "down", "up", "actions", "b", "f", "p", "n"]),
            (Emacs, ["h", "j", "k", "l", "escape", "actions", "up", "down"]),
            (
                Both,
                ["escape", "down", "up", "actions", "escape", "actions", "up", "down"],
            ),
        ] {
            for (key, direction) in ["h", "j", "k", "l", "b", "f", "p", "n"]
                .into_iter()
                .zip(expected)
            {
                let mut stroke = Keystroke::parse(key).unwrap();
                stroke.modifiers.control = true;
                assert_eq!(resolve_for_platform(mode, &stroke, true), direction);
            }
            let mut cmd_k = Keystroke::parse("k").unwrap();
            cmd_k.modifiers.platform = true;
            assert_eq!(resolve_for_platform(mode, &cmd_k, true), "actions");

            let mut cmd_shift_k = Keystroke::parse("k").unwrap();
            cmd_shift_k.modifiers.platform = true;
            cmd_shift_k.modifiers.shift = true;
            assert_eq!(resolve_for_platform(mode, &cmd_shift_k, true), "k");

            let mut super_k = Keystroke::parse("k").unwrap();
            super_k.modifiers.platform = true;
            assert_eq!(resolve_for_platform(mode, &super_k, false), "k");

            let ctrl_shift_k = Keystroke::parse("ctrl-shift-k").unwrap();
            assert_eq!(resolve_for_platform(mode, &ctrl_shift_k, true), "k");
        }
    }

    #[test]
    fn letters_and_extra_modifiers_do_not_move_selection() {
        for is_macos in [false, true] {
            for key in ["h", "j", "k", "l", "b", "f", "p", "n"] {
                for prefix in ["", "shift-", "ctrl-alt-", "ctrl-shift-"] {
                    let mut stroke = Keystroke::parse(key).unwrap();
                    stroke.modifiers.control = prefix.contains("ctrl");
                    stroke.modifiers.shift = prefix.contains("shift");
                    stroke.modifiers.alt = prefix.contains("alt");
                    if is_macos || prefix != "ctrl-shift-" || key != "k" {
                        assert_eq!(resolve_for_platform(Both, &stroke, is_macos), key);
                    }
                    stroke.modifiers.control = true;
                    stroke.modifiers.platform = true;
                    assert_eq!(resolve_for_platform(Both, &stroke, is_macos), key);
                    stroke.modifiers.platform = false;
                    stroke.modifiers.function = true;
                    assert_eq!(resolve_for_platform(Both, &stroke, is_macos), key);
                }
            }
        }
    }
}
