use super::*;
use cast_protocol::{ListSection, SessionId, ViewGen};
use gpui::Div;
use theme::{Theme, readable};

impl UiMailbox {
    pub fn show_first_run_hint(&self, hotkey: &str) {
        let mac = cfg!(target_os = "macos");
        let key = action_labels::shortcut(hotkey, mac);
        let settings = if mac { "⌘," } else { "Ctrl+," };
        let hint = format!("Type an app name · Hotkey: {key} · {settings} for setup");
        let mut state = self.latest.lock().expect("mailbox lock");
        if first_run_hint(&mut state.snapshot, false, &hint) {
            state.first_run_hint = Some(hint);
        }
    }
}

// A hidden startup can precede the first search. Stop as soon as the user
// types, navigates away or hides the launcher, even if they clear the query.
pub(super) fn first_run_hint(snapshot: &mut UiSnapshot, was_visible: bool, hint: &str) -> bool {
    if !snapshot.visible {
        return !was_visible;
    }
    if snapshot.breadcrumbs == ["core.root"]
        && let Some(ViewNode::List {
            search_placeholder, query, ..
        }) = &mut snapshot.active_view
        && query.is_empty()
    {
        *search_placeholder = hint.into();
        return true;
    }
    false
}

pub(super) fn detail(snapshot: &UiSnapshot) -> bool {
    matches!(snapshot.active_view, Some(ViewNode::Detail { .. }))
        && snapshot.breadcrumbs.last().is_some_and(|id| id == "builtin.settings")
}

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
        // A single search match still needs the picker's guard for custom/system themes.
        _ if action_labels::preset_id(&first.id.0).is_some() || alternatives.iter().any(|a| {
            !matches!(a.id.0.as_str(), "reset-setting" | "launcher:reset")
        }) => {
            let label = match first.id.0.as_str() {
                // Reordering fallbacks and managing exclusions are command menus.
                "launcher:remove" | "open" => "Actions",
                _ => "Choose Value",
            };
            return Some((
                label,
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
    pub(super) fn settings_key(&mut self, event: &KeyDownEvent, resolved: &str, cx: &mut Context<Self>) -> bool {
        if detail(&self.snapshot) {
            // The single-body scroll handle resets on every frame transition.
            let scroll = &self.form_scroll;
            let page = (scroll.bounds().size.height - px(64.)).max(px(40.));
            let mut offset = scroll.offset();
            offset.y += match resolved {
                "up" => px(40.),
                "down" => -px(40.),
                "pageup" => page,
                "pagedown" => -page,
                _ => return false,
            };
            offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.));
            scroll.set_offset(offset);
            cx.notify();
            return true;
        }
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
                self.editor.navigate_results();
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
            "enter"
                if action_labels::local_enter(key, cfg!(target_os = "macos"))
                    == Some(LocalEnter::Plain) =>
            {
                let Some((_, _, intent)) = results::item_at(sections, *i)
                    .and_then(|item| primary(item, session_id, *frame_id, *view_gen))
                else {
                    return false;
                };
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
                    .role(gpui::Role::Button)
                    .aria_label(if query.is_empty() { "Back" } else { "Clear search" })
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
            .child(self.search_field("Search settings", query, selected_index.is_none())
                .flex_1().overflow_hidden().whitespace_nowrap().child(
                self.input_line(cx, None,
                    query,
                    "Search settings…",
                    focused,
                    rgb(t.text),
                    rgb(t.muted),
                    t.focus_on(t.bg),
                    18.,
                ),
            ));
        let mut sidebar = div()
            .id("settings-nav")
            .role(gpui::Role::ListBox)
            .aria_label("Settings sections")
            .w(px(218.))
            .flex_shrink_0()
            .bg(t.translucent_panel())
            .border_r_1()
            .border_color(rgb(t.border))
            .p(px(10.))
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
                    .id(format!("settings-group-{title}"))
                    .when(active, |d| d.child(focus::mark(t, bg)))
                    .option(title, active, false, None, None)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(7.))
                    .px(px(10.))
                    .py(px(8.))
                    .mb(px(3.))
                    .text_color(rgb(fg))
                    .on_click(cx.listener(move |view, _, _, _| {
                        view.editor.navigate_results();
                        mb.emit(UiIntent::SelectIndex {
                            session_id,
                            frame_id,
                            view_gen,
                            index: first,
                        })
                    }))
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
                "settings-group",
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
            let rows = gpui::uniform_list(
                "settings-rows",
                count,
                cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|row| {
                            view.setting_row(first + row, &theme, cx)
                                .map(IntoElement::into_any_element)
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
                                        Vim => "Ctrl + H J K L   ·   Esc ↓ ↑ Actions",
                                        Emacs => "Ctrl + B N P F   ·   Esc ↓ ↑ Actions",
                                        Both => "Ctrl + H J K L  /  B N P F   ·   Esc ↓ ↑ Actions",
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
            pane = pane.items_center().justify_center().child(empty.title.clone()).child(
                div()
                    .text_sm()
                    .text_color(rgb(t.muted))
                    .child(empty.description.clone()),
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

    fn setting_row(&self, index: usize, t: &Theme, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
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
            Some(hex) if theme::color(hex).is_some() => {
                let color = theme::color(hex)?;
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
            None if matches!(action, UiIntent::ToggleSelectionActionPanel { .. }) => {
                div().text_sm().child(format!("{title}   ▾"))
            }
            None => div().child("↗"),
        };
        let hover = t.translucent_selection();
        Some(motion::hover(
            div()
                .id(SharedString::from(format!("setting-{}", item.id.0)))
                .setting(&item.title, current, selected && self.results_foreground() && !self.editor.search_requested)
                .when_some(item.subtitle.clone(), |d, hint| d.aria_description(hint))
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
                .on_click(cx.listener(move |view, _, _, _| {
                    view.editor.navigate_results();
                    mb.emit(UiIntent::SelectIndex {
                        session_id,
                        frame_id,
                        view_gen,
                        index,
                    });
                    mb.emit(action.clone());
                }))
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
            "setting-row",
            row_fill,
            hover,
        ))
    }
}
