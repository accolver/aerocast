//! Capture raw keystrokes before navigation remapping. The core owns the
//! draft and its revision, including cancellation on hide, lock or reload.
use super::*;
use cast_protocol::{SessionId, ShortcutEdit, ShortcutRecorder};

fn start(panel: &ActionPanelModel, session_id: SessionId) -> Option<UiIntent> {
    let action = panel.actions.get(panel.selected_index?)?;
    Some(UiIntent::EditShortcut {
        session_id,
        revision: panel.revision,
        edit: ShortcutEdit::Start(action.id.clone()),
    })
}

pub(super) fn consume(
    panel: &ActionPanelModel,
    session_id: SessionId,
    event: &KeyDownEvent,
    mailbox: &UiMailbox,
) -> bool {
    let stroke = &event.keystroke;
    let key = stroke.key.as_str();
    let Some(recorder) = &panel.recorder else {
        if key == "f2"
            && let Some(intent) = start(panel, session_id)
        {
            mailbox.emit(intent);
            return true;
        }
        return false;
    };
    let mods = &stroke.modifiers;
    let plain = !(mods.platform || mods.control || mods.alt || mods.shift);
    let edit = match key {
        "escape" => {
            mailbox.emit(UiIntent::Escape { session_id });
            return true;
        }
        "enter" if plain => ShortcutEdit::Save,
        "backspace" | "delete" if plain => ShortcutEdit::Backspace,
        _ if recorder.alias => {
            let Some(ch) = &stroke.key_char else {
                return true;
            };
            if mods.platform || mods.control {
                return true;
            }
            ShortcutEdit::Input(ch.to_string())
        }
        _ => {
            let mut parts = Vec::new();
            if mods.platform {
                parts.push("mod");
            }
            if mods.control {
                parts.push("ctrl");
            }
            if mods.alt {
                parts.push("alt");
            }
            if mods.shift {
                parts.push("shift");
            }
            parts.push(key);
            ShortcutEdit::Input(parts.join("-"))
        }
    };
    mailbox.emit(UiIntent::EditShortcut {
        session_id,
        revision: panel.revision,
        edit,
    });
    true
}

pub(super) fn assign(
    panel: &ActionPanelModel,
    session_id: SessionId,
    theme: &theme::Theme,
    mailbox: UiMailbox,
) -> Option<gpui::Stateful<gpui::Div>> {
    let intent = start(panel, session_id)?;
    let hover = rgb(theme.selection);
    Some(
        div()
            .id("assign-shortcut")
            .clickable(gpui::Role::MenuItem, "Assign Shortcut")
            .flex()
            .justify_between()
            .px(px(9.))
            .py(px(6.))
            .rounded(px(7.))
            .text_sm()
            .text_color(rgb(theme::readable(
                if panel.theme_picker.is_some() { theme.muted } else { theme.accent },
                theme.panel,
            )))
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, _| {
                mailbox.emit(intent.clone())
            })
            .child("Assign Shortcut")
            .child("F2"),
    )
}

pub(super) fn render(
    draft: &ShortcutRecorder,
    revision: u64,
    session_id: SessionId,
    theme: &theme::Theme,
    mailbox: UiMailbox,
) -> gpui::Div {
    let button = |label: &'static str, intent: UiIntent, primary: bool| {
        let mb = mailbox.clone();
        let bg = if primary { theme.accent } else { theme.bg };
        div()
            .id(label)
            .clickable(gpui::Role::Button, label)
            .rounded(px(6.))
            .px(px(12.))
            .py(px(6.))
            .cursor_pointer()
            .bg(rgb(bg))
            .text_color(rgb(theme::readable(theme.text, bg)))
            .on_mouse_down(gpui::MouseButton::Left, move |_, _, _| {
                mb.emit(intent.clone())
            })
            .child(label)
    };
    let edit = |edit| UiIntent::EditShortcut {
        session_id,
        revision,
        edit,
    };
    let prompt = if draft.alias {
        "Type a new alias"
    } else {
        "Press a shortcut"
    };
    let show_hyper = !draft.alias && mailbox.latest.lock().expect("mailbox lock").show_hyper;
    let value = match draft.candidate.as_deref() {
        None => prompt,
        Some("") => "Remove binding",
        Some(s) => s,
    };
    let muted = rgb(theme::readable(theme.muted, theme.panel));
    let help = if draft.alias {
        "Use one word without spaces."
    } else if draft.key.starts_with("context:") {
        "Runs on the current selection when this action is available."
    } else {
        "Use a modifier with a letter, number, Space, Enter or Tab."
    };
    let can_save = draft.error.is_none()
        && draft
            .candidate
            .as_ref()
            .is_some_and(|s| !s.is_empty() || draft.current.is_some());
    div()
        .occlude()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(460.))
                .p(px(18.))
                .rounded(px(12.))
                .shadow_md()
                .bg(rgb(theme.panel))
                .border_1()
                .border_color(rgb(theme.border))
                .flex()
                .flex_col()
                .gap(px(10.))
                .text_sm()
                .text_color(rgb(theme::readable(theme.text, theme.panel)))
                .child(
                    div()
                        .truncate()
                        .text_base()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(SharedString::from(draft.title.clone())),
                )
                .child(
                    div()
                        .truncate()
                        .text_color(muted)
                        .child(SharedString::from(format!(
                            "Current: {} · {}",
                            cast_config::shortcut_label(draft.current.as_deref().unwrap_or("None"), show_hyper),
                            draft.key
                        ))),
                )
                .child(
                    div()
                        .px(px(14.))
                        .py(px(14.))
                        .rounded(px(8.))
                        .border_2()
                        .border_color(rgb(theme.focus_on(theme.bg)))
                        .bg(rgb(theme.bg))
                        .text_color(rgb(theme::readable(theme.text, theme.bg)))
                        .text_base()
                        .truncate()
                        .child(SharedString::from(cast_config::shortcut_label(value, show_hyper))),
                )
                .child(
                    div()
                        .id("shortcut-help")
                        .when_some(draft.error.clone(), |d, error| d.live(gpui::Role::Alert, error))
                        .text_color(if draft.error.is_some() {
                            rgb(theme::readable(theme.error, theme.panel))
                        } else {
                            muted
                        })
                        .child(SharedString::from(
                            draft.error.as_deref().unwrap_or(help).to_owned(),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .when(draft.current.is_some(), |d| {
                            d.child(button("Clear", edit(ShortcutEdit::Clear), false))
                        })
                        .child(button(
                            "Cancel · Esc",
                            UiIntent::Escape { session_id },
                            false,
                        ))
                        .when(can_save, |d| {
                            d.child(button("Save · Enter", edit(ShortcutEdit::Save), true))
                        }),
                ),
        )
}
