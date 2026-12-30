use super::*;
use cast_protocol::{ListSection, SessionId, ViewGen};
use gpui::Div;
use theme::{Theme, readable};

pub(super) fn primary(
    item: &ListItem,
    session_id: SessionId,
    frame_id: FrameId,
    view_gen: ViewGen,
) -> Option<(&str, bool, UiIntent)> {
    let (first, alternatives) = item.actions.split_first()?;
    let target_item_id = item.id.clone();
    // Reset is available in Actions, but doesn't make a single value a picker.
    let title = match first.id.0.as_str() {
        "record-launcher" => "Record",
        "toggle-plugin" => &first.title,
        _ if alternatives.iter().any(|a| {
            !matches!(a.id.0.as_str(), "reset-setting" | "launcher:reset")
        }) => {
            return Some((
                "Choose Value",
                false,
                UiIntent::ToggleSelectionActionPanel {
                    session_id,
                    frame_id,
                    view_gen,
                    target_item_id,
                },
            ));
        }
        _ => &first.title,
    };
    Some((
        title,
        first.destructive,
        UiIntent::ActivateSelection {
            session_id,
            frame_id,
            view_gen,
            target_item_id,
            action_id: first.id.clone(),
        },
    ))
}

// Section offsets keep sidebar clicks and keyboard navigation in the same
// absolute index space as the launcher's selection and action validation.
fn groups(sections: &[ListSection]) -> impl Iterator<Item = (usize, &ListSection)> {
    sections.iter().scan(0, |offset, section| {
        let first = *offset;
        *offset += section.items.len();
        Some((first, section))
    })
}

impl LauncherView {
    pub(super) fn settings_key(&self, event: &KeyDownEvent, resolved: &str) -> bool {
        let (
            Some(session_id),
            Some(ViewNode::List {
                settings: true,
                sections,
                selected_index: Some(i),
                frame_id,
                view_gen,
                ..
            }),
        ) = (self.snapshot.session_id, &self.snapshot.active_view)
        else {
            return false;
        };
        let key = &event.keystroke;
        match resolved {
            "tab" | "left" | "right" => {
                let starts: Vec<_> = groups(sections).map(|(first, _)| first).collect();
                let next = starts.partition_point(|first| first <= i);
                let step = if resolved == "left" || (resolved == "tab" && key.modifiers.shift) {
                    starts.len() - 1
                } else {
                    1
                };
                self.mailbox.emit(UiIntent::SelectIndex {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    index: starts[(next - 1 + step) % starts.len()],
                });
            }
            "enter" => {
                let Some((_, _, intent)) = results::item_at(sections, *i)
                    .and_then(|item| primary(item, session_id, *frame_id, *view_gen))
                else {
                    return false;
                };
                // Leave modified Enter shortcuts for secondary actions to the list.
                if (key.modifiers.platform || key.modifiers.control)
                    && matches!(intent, UiIntent::ActivateSelection { .. })
                {
                    return false;
                }
                self.mailbox.emit(intent);
            }
            _ if quick_select_index(
                key.key.as_str(),
                key.modifiers.platform,
                key.modifiers.control,
                key.modifiers.alt,
                key.modifiers.shift,
                cfg!(target_os = "macos"),
            )
            .is_some() => {} // Number shortcuts must not activate hidden settings.
            _ => return false,
        }
        true
    }

    pub(super) fn settings_panel(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let (
            Some(session_id),
            Some(ViewNode::List {
                frame_id,
                view_gen,
                sections,
                selected_index,
                query,
                empty_state,
                ..
            }),
        ) = (self.snapshot.session_id, &self.snapshot.active_view)
        else {
            return div();
        };
        let (frame_id, view_gen) = (*frame_id, *view_gen);
        let focused = self.app_menu.is_none()
            && self.snapshot.action_panel.is_none()
            && self.snapshot.confirmation.is_none();
        let mb = self.mailbox.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .px(px(16.))
            .h(px(58.))
            .border_b_1()
            .border_color(rgb(t.border))
            .flex_shrink_0()
            .child(
                div()
                    .id("settings-back")
                    .cursor_pointer()
                    .rounded(px(6.))
                    .bg(t.translucent_panel())
                    .px(px(10.))
                    .py(px(4.))
                    .text_color(rgb(readable(t.text, t.effective_panel())))
                    .on_click(move |_, _, _| mb.emit(UiIntent::Escape { session_id }))
                    .child(if query.is_empty() {
                        "‹  Settings"
                    } else {
                        "Clear"
                    }),
            )
            .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(
                render_editable_text(
                    query,
                    "Search settings…",
                    focused,
                    self.cursor_visible,
                    rgb(t.text),
                    rgb(t.muted),
                    focus::stroke(t, t.bg),
                    18.,
                ),
            ));
        let mut sidebar = div()
            .id("settings-nav")
            .w(px(218.))
            .flex_shrink_0()
            .bg(t.translucent_panel())
            .border_r_1()
            .border_color(rgb(t.border))
            .p(px(10.))
            .pb(px(52.))
            .track_scroll(&self.settings_nav)
            .overflow_y_scroll();
        let mut pane = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .p(px(20.))
            .gap(px(14.));
        for (group_index, (first, section)) in groups(sections).enumerate() {
            let active =
                selected_index.is_some_and(|i| (first..first + section.items.len()).contains(&i));
            let title = section.title.as_deref().unwrap_or("Settings");
            let icon = match title {
                "General" => "settings",
                "Appearance" => "palette",
                "Launcher" => "search",
                "Calculator" => "calculator",
                "Shortcuts" => "command",
                "Keyboard" => "keyboard",
                "Commands" => "terminal",
                "Calendar" => "calendar",
                "Widgets" => "layout-grid",
                "File Search" => "folder",
                "Emoji & Symbols" => "smile",
                "Screenshots" => "scan",
                "Snippets" => "scissors",
                "Sync" | "Sync & Backup" => "refresh-cw",
                "Advanced" => "sliders",
                "Clipboard" => "clipboard",
                "Plugins" => "puzzle",
                _ => "settings",
            };
            let mb = self.mailbox.clone();
            let bg = if active {
                t.effective_selection()
            } else {
                t.effective_panel()
            };
            let fg = readable(t.text, bg);
            let hover = t.translucent_selection();
            sidebar = sidebar.child(motion::hover(
                div()
                    .id(("settings-group", first))
                    .when(active, |d| d.child(focus::mark(t, bg)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(7.))
                    .px(px(10.))
                    .py(px(8.))
                    .mb(px(3.))
                    .text_color(rgb(fg))
                    .on_click(move |_, _, _| {
                        mb.emit(UiIntent::SelectIndex {
                            session_id,
                            frame_id,
                            view_gen,
                            index: first,
                        })
                    })
                    .child(super::vector_icons::render_sidebar_icon(icon, 16., fg))
                    .child(div().flex_1().truncate().text_sm().child(title.to_owned()))
                    .when(!query.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(rgb(readable(t.muted, bg)))
                                .child(section.items.len().to_string()),
                        )
                    }),
                format!("settings-group-{first}"),
                if active { hover } else { hover.alpha(0.0) },
                hover,
            ));
            if !active {
                continue;
            }
            if self.settings_group != Some(group_index) {
                self.settings_nav.scroll_to_item(group_index);
                self.settings_group = Some(group_index);
            }
            self.scroll
                .follow(*selected_index, selected_index.map(|i| i - first));
            let theme = t.clone();
            let count = section.items.len();
            let row_height = (t.size * 3.8).max(58.);
            let rows = gpui::uniform_list(
                "settings-rows",
                count + 1,
                cx.processor(move |view, range: std::ops::Range<usize>, _, _| {
                    range
                        .filter_map(|row| {
                            if row >= count {
                                Some(div().h(px(row_height)).into_any_element())
                            } else {
                                view.setting_row(first + row, &theme)
                                    .map(IntoElement::into_any_element)
                            }
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.scroll.handle)
            .flex_1();
            pane = pane
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(readable(t.muted, t.bg)))
                                .child(if title == "Keyboard" {
                                    use cast_config::NavigationMode::*;
                                    match self.mailbox.navigation_mode() {
                                        Vim => "Ctrl + H J K L   ·   ← ↓ ↑ →",
                                        Emacs => "Ctrl + B N P F   ·   ← ↓ ↑ →",
                                        Both => "Ctrl + H J K L  /  B N P F   ·   ← ↓ ↑ →",
                                        _ => "Ctrl + N P   ·   ↓ ↑",
                                    }
                                } else {
                                    "Tab  Switch section   ·   ↵  Select"
                                }),
                        ),
                )
                .child(rows);
        }
        if sections.is_empty()
            && let Some(empty) = empty_state
        {
            let edit = query.split_once(' ').and_then(|(field, _)| {
                if cast_protocol::appearance::COLORS.contains(&field) {
                    Some((
                        format!("Edit {field}"),
                        "Enter six hex digits, for example #7AA2F7.",
                    ))
                } else if field == "opacity" {
                    Some((
                        "Background opacity".into(),
                        "Enter a percentage from 40 to 100.",
                    ))
                } else {
                    None
                }
            });
            let (heading, hint) = edit.unwrap_or_else(|| (empty.title.clone(), &empty.description));
            pane = pane.items_center().justify_center().child(heading).child(
                div()
                    .text_sm()
                    .text_color(rgb(t.muted))
                    .child(hint.to_owned()),
            );
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_color(rgb(t.text))
            .child(header)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(sidebar)
                    .child(pane),
            )
    }

    fn setting_row(&self, index: usize, t: &Theme) -> Option<impl IntoElement + use<>> {
        let session_id = self.snapshot.session_id?;
        let ViewNode::List {
            frame_id,
            view_gen,
            sections,
            selected_index,
            ..
        } = self.snapshot.active_view.as_ref()?
        else {
            return None;
        };
        let item = results::item_at(sections, index)?;
        let (first, group) = groups(sections)
            .find(|(first, group)| (*first..*first + group.items.len()).contains(&index))?;
        let last = index + 1 == first + group.items.len();
        let (frame_id, view_gen) = (*frame_id, *view_gen);
        let mb = self.mailbox.clone();
        let (title, _, action) = primary(item, session_id, frame_id, view_gen)?;
        let selected = *selected_index == Some(index);
        let bg = if selected {
            t.effective_selection()
        } else {
            t.effective_panel()
        };
        let row_fill = if selected {
            t.translucent_selection()
        } else {
            t.translucent_panel()
        };
        let current = item.accessories.first().map(|a| a.text.as_str());
        let control = match current {
            Some(value @ ("On" | "Off")) => {
                let on = value == "On";
                let track = if on { t.accent } else { t.border };
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .text_sm()
                    .child(value.to_owned())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w(px(36.))
                            .h(px(20.))
                            .rounded(px(10.))
                            .p(px(3.))
                            .bg(rgb(track))
                            .when(on, |d| d.justify_end())
                            .child(
                                div()
                                    .size(px(14.))
                                    .rounded(px(7.))
                                    .bg(rgb(theme::icon_fg(track))),
                            ),
                    )
            }
            Some(value) if theme::color(value).is_some() => {
                let next = item
                    .actions
                    .first()?
                    .id
                    .0
                    .split_once(':')
                    .and_then(|(_, hex)| theme::color(hex).map(|color| (hex, color)));
                let (hex, color) = next.unwrap_or((value, theme::color(value)?));
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_sm()
                    .child(
                        div()
                            .size(px(20.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(t.border))
                            .bg(rgb(color)),
                    )
                    .child(hex.to_owned())
            }
            Some(value) => div()
                .max_w(px(252.))
                .truncate()
                .rounded(px(6.))
                .px(px(10.))
                .py(px(4.))
                .text_sm()
                .bg(rgb(t.bg))
                .text_color(rgb(t.text))
                .child(if matches!(action, UiIntent::ToggleSelectionActionPanel { .. }) {
                    format!("{value}   ▾")
                } else {
                    format!("{value}  →  {}", title.trim_start_matches("Set to "))
                }),
            None => div().child("↗"),
        };
        let hover = t.translucent_selection();
        Some(motion::hover(
            div()
                .id(("setting", index))
                .when(selected, |d| d.child(focus::mark(t, bg)))
                .w_full()
                .h(px((t.size * 3.8).max(58.)))
                .flex()
                .items_center()
                .px(px(14.))
                .gap(px(12.))
                .cursor_pointer()
                .when(index == first, |d| d.rounded_t(px(10.)))
                .when(last, |d| d.rounded_b(px(10.)))
                .when(!last, |d| d.border_b_1())
                .border_color(rgb(t.border))
                .text_color(rgb(readable(t.text, bg)))
                .on_click(move |_, _, _| {
                    mb.emit(UiIntent::SelectIndex {
                        session_id,
                        frame_id,
                        view_gen,
                        index,
                    });
                    mb.emit(action.clone());
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(item.title.clone()))
                        .when_some(item.subtitle.clone(), |d, hint| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .text_color(rgb(readable(t.muted, bg)))
                                    .child(hint),
                            )
                        }),
                )
                .child(control.flex_shrink_0()),
            format!("setting-row-{index}"),
            row_fill,
            hover,
        ))
    }
}
