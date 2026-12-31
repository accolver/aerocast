use super::*;
use gpui::{Div, MouseButton};
use theme::Theme;

use cast_protocol::AppMenuEntry as Entry;

#[derive(Default)]
pub(super) struct Menu {
    pub(super) query: String,
    index: usize,
}

impl Menu {
    fn entries(&self) -> impl Iterator<Item = Entry> + '_ {
        let query = self.query.to_lowercase();
        Entry::LINKS
            .into_iter()
            .chain([Entry::Settings])
            .filter(move |e| e.label().to_lowercase().contains(&query))
    }
    fn selected(&self) -> Option<Entry> {
        self.entries().nth(self.index)
    }
    pub(super) fn search(&mut self, query: String) {
        self.query = query;
        self.index = 0;
    }
    fn move_by(&mut self, delta: isize) {
        self.index = self
            .index
            .saturating_add_signed(delta)
            .min(self.entries().count().saturating_sub(1));
    }
}

fn surface(t: &Theme) -> Div {
    div()
        .occlude()
        .bg(rgba((t.panel << 8) | 0xf4))
        .border_1()
        .border_color(rgb(t.border))
        .rounded(px(18.))
        .shadow_md()
        .text_sm()
        .text_color(rgb(theme::readable(t.text, t.panel)))
}

fn pill_surface(t: &Theme) -> Div {
    div()
        .occlude()
        .bg(rgba((t.panel << 8) | 0xd8))
        .border_1()
        .border_color(rgb(t.border))
        .rounded(px(18.))
        .shadow_md()
        .text_sm()
        .text_color(rgb(theme::readable(t.text, t.panel)))
}

impl LauncherView {
    pub(super) fn panel_search(&self, query: &str, placeholder: &str, t: &Theme, cx: &mut Context<Self>) -> Div {
        div()
            .border_t_1()
            .border_color(rgb(t.border))
            .mt(px(4.))
            .p(px(9.))
            .child(self.input_line(cx, None, query, placeholder, true,
                rgb(theme::readable(t.text, t.panel)), rgb(theme::readable(t.muted, t.panel)),
                t.focus_on(t.panel), 15.))
    }
}

fn keycap(key: &'static str, t: &Theme) -> Div {
    div()
        .flex_shrink_0()
        .px(px(4.))
        .text_xs()
        .border_1()
        .border_color(rgb(t.border))
        .rounded(px(5.))
        .child(key)
}

/// Save control for checklist lists: `Some(None)` renders a disabled hint,
/// `Some(Some(intent))` an enabled Save button bound to the selected row's ⌘↵ action.
fn checklist_save(s: &UiSnapshot) -> Option<Option<UiIntent>> {
    let session_id = s.session_id?;
    let Some(ViewNode::List {
        checklist: Some(c),
        sections,
        selected_index,
        frame_id,
        view_gen,
        ..
    }) = &s.active_view
    else {
        return None;
    };
    if c.selected == 0 {
        return Some(None);
    }
    let item = selected_index.and_then(|i| results::item_at(sections, i))?;
    item.actions
        .iter()
        .find(|a| a.id.0 == "secondary")
        .map(|a| {
            Some(UiIntent::ActivateSelection {
                session_id,
                frame_id: *frame_id,
                view_gen: *view_gen,
                target_item_id: item.id.clone(),
                action_id: a.id.clone(),
            })
        })
}

fn primary(s: &UiSnapshot) -> Option<(String, bool, UiIntent)> {
    let session_id = s.session_id?;
    match s.active_view.as_ref()? {
        ViewNode::List {
            settings: true,
            sections,
            selected_index,
            frame_id,
            view_gen,
            ..
        } => {
            let item = results::item_at(sections, (*selected_index)?)?;
            let (title, destructive, intent) =
                settings::primary(item, session_id, *frame_id, *view_gen)?;
            Some((title.into(), destructive, intent))
        }
        ViewNode::List {
            sections,
            selected_index,
            frame_id,
            view_gen,
            ..
        }
        | ViewNode::Grid {
            sections,
            selected_index,
            frame_id,
            view_gen,
            ..
        } => {
            let item = sections
                .iter()
                .flat_map(|s| &s.items)
                .nth((*selected_index)?)?;
            let a = item.actions.first()?;
            Some((
                a.title.clone(),
                a.destructive,
                UiIntent::ActivateSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    target_item_id: item.id.clone(),
                    action_id: a.id.clone(),
                },
            ))
        }
        ViewNode::Detail {
            frame_id, actions, ..
        } => {
            let a = actions.first()?;
            Some((
                a.title.clone(),
                a.destructive,
                UiIntent::Activate {
                    session_id,
                    frame_id: *frame_id,
                    target_item_id: cast_protocol::ItemId("detail".into()),
                    action_id: a.id.clone(),
                },
            ))
        }
        ViewNode::Form { .. } => None,
    }
}

impl LauncherView {
    fn choose_entry(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.app_menu = None;
        if let Some(session_id) = self.snapshot.session_id {
            match entry.url() {
                Some(url) => cx.open_url(url),
                None => self.mailbox.emit(UiIntent::OpenSettings { session_id }),
            }
        }
        cx.notify();
    }

    fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        self.filter_menu_open = false;
        self.open_calendar = None;
        self.app_menu = self.app_menu.is_none().then(Menu::default);
        cx.notify();
    }

    pub(super) fn menu_key(
        &mut self,
        event: &KeyDownEvent,
        key: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &event.keystroke;
        let modified = k.modifiers.platform || k.modifiers.control;
        if modified && !k.modifiers.shift && !k.modifiers.alt && matches!(k.key.as_str(), "," | "comma") {
            self.choose_entry(Entry::Settings, cx);
            return true;
        }
        if k.key == "f10" {
            self.toggle_menu(cx);
            return true;
        }
        let Some(menu) = &mut self.app_menu else {
            return false;
        };
        match key {
            "escape" => self.app_menu = None,
            "actions" => {
                self.app_menu = None;
                cx.notify();
                return false;
            }
            "up" => menu.move_by(-1),
            "down" => menu.move_by(1),
            "pageup" => menu.move_by(-8),
            "pagedown" => menu.move_by(8),
            "enter"
                if action_labels::local_enter(k, cfg!(target_os = "macos"))
                    == Some(LocalEnter::Plain) =>
            {
                if let Some(entry) = menu.selected() {
                    self.choose_entry(entry, cx)
                }
            }
            _ => {}
        }
        cx.notify();
        true
    }

    pub(super) fn floating_controls(&self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let layer = div().absolute().inset_0();
        let (Some(session_id), Some(frame_id)) = (self.snapshot.session_id, self.active_frame_id())
        else {
            return layer;
        };
        let mut layer = layer;
        if let Some(hint) = self
            .snapshot
            .active_view
            .as_ref()
            .and_then(script_editor::footer)
        {
            return layer.child(
                pill_surface(t)
                    .absolute()
                    .bottom(px(crate::footer::INSET))
                    .right(px(9.))
                    .px(px(14.))
                    .py(px(7.))
                    .child(hint),
            );
        }
        let selection = rgb(t.selection);
        let panel_open = self.snapshot.action_panel.is_some();
        if panel_open || self.app_menu.is_some() {
            layer = layer.child(div().absolute().inset_0().occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| {
                    if panel_open {
                        view.mailbox.emit(UiIntent::Escape { session_id });
                    }
                    view.app_menu = None;
                    cx.notify();
                }),
            ));
        }
        if !panel_open && self.app_menu.is_none() {
            let bar = |width| {
                div()
                    .w(px(width))
                    .h(px(1.5))
                    .rounded_full()
                    .bg(rgb(theme::readable(t.text, t.panel)))
            };
            layer = layer.child(motion::hover(
                pill_surface(t)
                    .id("launcher-menu-button")
                    .clickable(gpui::Role::Button, "AeroCast menu")
                    .aria_expanded(false)
                    .absolute()
                    .left(px(9.))
                    .bottom(px(crate::footer::INSET))
                    .size(px(crate::footer::CONTROL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| view.toggle_menu(cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(bar(14.))
                            .child(bar(9.)),
                    ),
                "launcher-menu-button",
                rgba((t.panel << 8) | 0xd8),
                selection,
            ));
        }
        let mut pill = pill_surface(t)
            .absolute()
            .bottom(px(crate::footer::INSET))
            .right(px(9.))
            .h(px(crate::footer::CONTROL))
            .flex()
            .items_center()
            .px(px(4.))
            .gap(px(3.));
        let button = |id| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(5.))
                .px(px(9.))
                .py(px(4.))
                .rounded_full()
                .cursor_pointer()
        };
        let hover_button = |row, id| motion::hover(row, id, selection.alpha(0.0), selection);
        let modifier = mod_key_label().trim_end_matches('+');
        if let Some(ViewNode::Form { submit_label, .. }) = &self.snapshot.active_view {
            let mb = self.mailbox.clone();
            pill = pill.child(hover_button(
                button("form-submit")
                    .clickable(gpui::Role::Button, submit_label)
                    .child(submit_label.clone())
                    .child(keycap(modifier, t))
                    .child(keycap("↵", t))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        mb.emit(UiIntent::FormSubmit {
                            session_id,
                            frame_id,
                        })
                    }),
                "form-submit",
            ));
        } else {
            if !panel_open && let Some(save) = checklist_save(&self.snapshot) {
                match save {
                    Some(intent) => {
                        let mb = self.mailbox.clone();
                        let on_accent = rgb(theme::readable(0xffffff, t.accent));
                        pill = pill.child(
                            button("checklist-save")
                                .clickable(gpui::Role::Button, "Save")
                                .bg(rgb(t.accent))
                                .text_color(on_accent)
                                .child("Save")
                                .child(keycap(modifier, t))
                                .child(keycap("↵", t))
                                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                    mb.emit(intent.clone())
                                }),
                        );
                    }
                    None => {
                        pill = pill.child(
                            div()
                                .px(px(9.))
                                .text_color(rgb(theme::readable(t.muted, t.panel)))
                                .child("Select at least one to save"),
                        );
                    }
                }
            }
            let mut primary_opens_panel = false;
            if !panel_open && let Some((title, destructive, intent)) = primary(&self.snapshot) {
                primary_opens_panel = matches!(intent, UiIntent::ToggleSelectionActionPanel { .. });
                let mb = self.mailbox.clone();
                let btn = button("primary-action")
                    .clickable(gpui::Role::Button, &title)
                    .when(destructive, |d| {
                        d.text_color(rgb(theme::readable(t.error, t.panel)))
                    })
                    .child(div().max_w(px(230.)).truncate().child(title))
                    .child(keycap("↵", t))
                    .on_mouse_down(MouseButton::Left, move |_, _, _| mb.emit(intent.clone()));
                pill = pill.child(hover_button(btn, "primary-action"));
            }
            if !primary_opens_panel {
                pill = pill.child(hover_button(
                    button("actions-button")
                        .clickable(gpui::Role::Button, "Actions")
                        .aria_expanded(panel_open)
                        .text_color(rgb(theme::readable(t.muted, t.panel)))
                        .child(if self.snapshot.action_panel.as_ref().is_some_and(|p| p.theme_picker.is_some()) {
                            "Themes"
                        } else {
                            "Actions"
                        })
                        .child(keycap(modifier, t))
                        .when(
                            !cfg!(target_os = "macos") && navigation::vim(self.mailbox.navigation_mode()),
                            |d| d.child(keycap("Shift", t)),
                        )
                        .child(keycap("K", t))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| {
                                view.app_menu = None;
                                view.mailbox.emit(UiIntent::ToggleActionPanel {
                                    session_id,
                                    frame_id,
                                });
                                cx.notify();
                            }),
                        ),
                    "actions-button",
                ));
            }
        }
        layer = layer.child(pill);
        if let Some(menu) = &self.app_menu {
            let foreground = !panel_open && self.snapshot.confirmation.is_none();
            let entity = cx.weak_entity();
            let dismiss = entity.clone();
            let mut pop = surface(t)
                .id("launcher-menu")
                .role(gpui::Role::Menu)
                .aria_label("AeroCast menu")
                .aria_expanded(true)
                .on_a11y_action(gpui::AccessibleAction::Collapse, move |_, _, cx| {
                    let _ = dismiss.update(cx, |view, cx| {
                        view.app_menu = None;
                        cx.notify();
                    });
                })
                .absolute()
                .left(px(9.))
                .bottom(px(crate::footer::INSET))
                .w(px(330.))
                .flex()
                .flex_col()
                .p(px(7.))
                .child(
                    div()
                        .p(px(8.))
                        .text_xs()
                        .text_color(rgb(theme::readable(t.muted, t.panel)))
                        .child(concat!("AeroCast v", env!("CARGO_PKG_VERSION"))),
                );
            let menu_fg = theme::readable(t.text, t.panel);
            for (i, entry) in menu.entries().enumerate() {
                let icon = match entry {
                    Entry::Feedback => "message-square",
                    Entry::Manual => "help-circle",
                    Entry::Changelog => "list",
                    Entry::About => "info",
                    Entry::Settings => "settings",
                };
                pop = pop.child(motion::hover(
                    div()
                        .id(entry.label())
                        .when(i == menu.index, |d| d.child(focus::mark(t, t.selection)))
                        .clickable(gpui::Role::MenuItem, entry.label())
                        .aria_selected(i == menu.index)
                        .at_focus(foreground && i == menu.index && !self.editor.search_requested)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(9.))
                        .h(px(35.))
                        .rounded(px(9.))
                        .cursor_pointer()
                        .child(super::vector_icons::render_sidebar_icon(icon, 15., menu_fg))
                        .child(div().flex_1().child(entry.label()))
                        .when(entry == Entry::Settings, |d| {
                            d.child(keycap(modifier, t)).child(keycap(",", t))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, _, _, cx| view.choose_entry(entry, cx)),
                        ),
                    entry.label(),
                    selection.alpha(if i == menu.index { 1.0 } else { 0.0 }),
                    selection,
                ));
            }
            if menu.selected().is_none() {
                pop = pop.child(div().p(px(9.)).child("No matching actions"));
            }
            let query = self.editor.search_text(&menu.query);
            layer = layer.child(motion::menu_open(
                pop.child(self.panel_search(&menu.query, action_labels::placeholder(false), t, cx).id("menu-search")
                    .search("Search menu", query, self.editor.selection(query),
                        foreground && (menu.selected().is_none() || self.editor.search_requested), move |query, cx| {
                        let _ = entity.update(cx, |view, cx| {
                            if let Some(menu) = &mut view.app_menu {
                                menu.search(query);
                                cx.notify();
                            }
                        });
                    })),
                "launcher-menu-entrance",
            ));
        }
        layer
    }
}

#[cfg(test)]
fn list_snapshot() -> UiSnapshot {
    use cast_protocol::{
        ActionId, ActionNode, ItemId, ListSection, SessionId, StableCommandKey, ViewGen,
    };
    let mut s = UiSnapshot::hidden(0);
    s.visible = true;
    s.session_id = Some(SessionId(7));
    let item = |title: &str| ListItem {
        id: ItemId(title.into()),
        stable_key: StableCommandKey::new("builtin.apps", title),
        title: title.into(),
        subtitle: None,
        icon: IconSpec::Symbol("app".into()),
        accessories: vec![],
        actions: vec![ActionNode {
            id: ActionId("open".into()),
            title: "Open Application".into(),
            shortcut: None,
            destructive: false,
            section: None,
        }],
    };
    s.active_view = Some(ViewNode::List {
        settings: false,
        frame_id: FrameId(4),
        view_gen: ViewGen(8),
        search_placeholder: String::new(),
        query: String::new(),
        is_loading: false,
        sections: vec![ListSection {
            title: None,
            items: vec![item("First"), item("Second")],
        }],
        selected_index: Some(1),
        detail_pane: None,
        empty_state: None,
        filter: None,
        checklist: None,
    });
    s
}

#[test]
fn settings_primary_fallback_commands_open_actions() {
    for alternative in ["launcher:down", "launcher:up"] {
        assert_settings_primary("launcher:remove", "Remove Fallback", alternative, "Actions");
    }
}

#[test]
fn settings_primary_custom_exclusions_open_actions() {
    assert_settings_primary("open", "Open Configuration File", "remove:app.id", "Actions");
    assert_settings_primary(
        "open",
        "Open Configuration File",
        "reset-setting",
        "Open Configuration File",
    );
}

#[test]
fn theme_picker_single_search_result_still_opens_choices() {
    use cast_protocol::{ActionId, ItemId, SessionId, ViewGen};
    for id in ["preset:tokyo-night", "dark-theme:tokyo-night", "light-theme:light"] {
        let mut s = list_snapshot();
        let Some(ViewNode::List { settings, sections, .. }) = &mut s.active_view else {
            unreachable!()
        };
        *settings = true;
        let item = &mut sections[0].items[1];
        assert_eq!(item.actions.len(), 1);
        item.actions[0].id = ActionId(id.into());
        item.actions[0].title = "Tokyo Night".into();
        let intent = UiIntent::ToggleSelectionActionPanel {
            session_id: SessionId(7),
            frame_id: FrameId(4),
            view_gen: ViewGen(8),
            target_item_id: ItemId("Second".into()),
        };
        assert_eq!(primary(&s), Some(("Choose Value".into(), false, intent)), "{id}");
    }
}

#[test]
fn settings_primary_distinguishes_direct_actions_from_value_choices() {
    for (id, title, alternative, expected) in [
        ("set:true", "Turn On", "reset-setting", "Turn On"),
        ("set:false", "Turn Off", "reset-setting", "Turn Off"),
        ("record-launcher", "Record Launcher Hotkey", "launcher:hotkey:mod-space", "Record"),
        ("launcher:hotkey:ctrl-space", "Set to ctrl-space", "launcher:reset", "Set to ctrl-space"),
        ("toggle-plugin", "Disable", "configure", "Disable"),
        ("set:25", "Set to 25", "set:50", "Choose Value"),
    ] {
        assert_settings_primary(id, title, alternative, expected);
    }
}

#[cfg(test)]
fn assert_settings_primary(id: &str, title: &str, alternative: &str, expected: &str) {
    use cast_protocol::{ActionId, ItemId, SessionId, ViewGen};
    let mut s = list_snapshot();
    let Some(ViewNode::List { settings, sections, .. }) = &mut s.active_view else {
        unreachable!()
    };
    *settings = true;
    let actions = &mut sections[0].items[1].actions;
    actions[0].id = ActionId(id.into());
    actions[0].title = title.into();
    let mut other = actions[0].clone();
    other.id = ActionId(alternative.into());
    actions.push(other);
    let intent = if matches!(expected, "Choose Value" | "Actions") {
        UiIntent::ToggleSelectionActionPanel {
            session_id: SessionId(7),
            frame_id: FrameId(4),
            view_gen: ViewGen(8),
            target_item_id: ItemId("Second".into()),
        }
    } else {
        UiIntent::ActivateSelection {
            session_id: SessionId(7),
            frame_id: FrameId(4),
            view_gen: ViewGen(8),
            target_item_id: ItemId("Second".into()),
            action_id: ActionId(id.into()),
        }
    };
    assert_eq!(primary(&s), Some((expected.into(), false, intent)), "{id}");
}

#[test]
fn floating_primary_tracks_painted_selection() {
    use cast_protocol::{ActionId, ItemId, SessionId, ViewGen};
    let mut s = list_snapshot();
    assert_eq!(
        primary(&s),
        Some((
            "Open Application".into(),
            false,
            UiIntent::ActivateSelection {
                session_id: SessionId(7),
                frame_id: FrameId(4),
                view_gen: ViewGen(8),
                target_item_id: ItemId("Second".into()),
                action_id: ActionId("open".into()),
            }
        ))
    );
    if let Some(ViewNode::List { selected_index, .. }) = &mut s.active_view {
        *selected_index = None;
    }
    assert_eq!(primary(&s), None);
}

#[test]
fn floating_menu_filters_and_bounds_selection() {
    let mut menu = Menu::default();
    menu.move_by(99);
    assert_eq!(menu.selected(), Some(Entry::Settings));
    menu.search("MaN".into());
    assert_eq!(menu.selected(), Some(Entry::Manual));
    menu.search("missing".into());
    menu.move_by(-1);
    assert_eq!(menu.selected(), None);
}
