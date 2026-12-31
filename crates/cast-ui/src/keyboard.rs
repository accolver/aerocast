//! Translate native key presses to frame-scoped launcher intents.
use super::*;

impl LauncherView {
    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.prepare_dispatch(_window, _cx);
        self.reset_cursor();
        let Some(session_id) = self.snapshot.session_id else {
            return;
        };

        let key = navigation::resolve(self.mailbox.navigation_mode(), &event.keystroke);
        let mods = &event.keystroke.modifiers;
        let mod_pressed = mods.platform || mods.control;
        let enter = action_labels::local_enter(&event.keystroke, cfg!(target_os = "macos"));

        // 1. ConfirmationDialog modal takes exclusive keyboard ownership (I6)
        if let Some(confirm) = &self.snapshot.confirmation {
            match key {
                "escape" => self.mailbox.emit(UiIntent::ConfirmationCancel {
                    session_id,
                    confirm_gen: confirm.confirm_gen,
                }),
                "tab" | "left" | "right" => self.mailbox.emit(UiIntent::ConfirmationToggleFocus {
                    session_id,
                    confirm_gen: confirm.confirm_gen,
                }),
                "enter" if enter == Some(LocalEnter::Plain) => match confirm.focus {
                    ConfirmFocus::Cancel => self.mailbox.emit(UiIntent::ConfirmationCancel {
                        session_id,
                        confirm_gen: confirm.confirm_gen,
                    }),
                    ConfirmFocus::Confirm => self.mailbox.emit(UiIntent::ConfirmationConfirm {
                        session_id,
                        confirm_gen: confirm.confirm_gen,
                    }),
                },
                _ => {}
            }
            return;
        }

        if let Some(panel) = &self.snapshot.action_panel
            && shortcut_recorder::consume(panel, session_id, event, &self.mailbox)
        {
            return;
        }
        if let (Some(send), Some(view)) = (&self.mailbox.script_edit, &self.snapshot.active_view) {
            if script_editor::consume(send, session_id, view, &event.keystroke) {
                return;
            }
        }
        if matches!(key, "pageup" | "pagedown")
            && !self
                .mailbox
                .latest
                .lock()
                .expect("mailbox lock")
                .page_navigation
        {
            return;
        }
        if self.app_menu.is_none()
            && self.snapshot.action_panel.is_none()
            && key == "v"
            && (if cfg!(target_os = "macos") {
                mods.platform
            } else {
                mods.control
            })
            && let Some(ViewNode::List {
                settings: true,
                query,
                frame_id,
                ..
            }) = &self.snapshot.active_view
            && let Some((field, _)) = query.split_once(' ')
            && cast_protocol::appearance::COLORS.contains(&field)
            && let Some(text) = _cx.read_from_clipboard().and_then(|item| item.text())
        {
            let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
            if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                self.mailbox.emit(UiIntent::QueryChanged {
                    session_id,
                    frame_id: *frame_id,
                    query: format!("{field} #{hex}"),
                });
                return;
            }
        }
        if self.editor_key(event, key, _window, _cx) {
            return;
        }
        // Only unconsumed navigation changes the accessibility focus. Native
        // caret movement, typing, IME updates and query echoes stay in search.
        if matches!(key, "up" | "down" | "pageup" | "pagedown") {
            self.editor.navigate_results();
        }
        if self.snapshot.action_panel.is_none() && self.menu_key(event, key, _cx) {
            return;
        }
        // 2. ActionPanel modal takes exclusive keyboard ownership (I6)
        if let Some(ap) = &self.snapshot.action_panel {
            match key {
                "escape" => self.mailbox.emit(UiIntent::Escape { session_id }),
                "up" => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: -1,
                }),
                "down" => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: 1,
                }),
                "pageup" | "pagedown" => {
                    let size = self.mailbox.latest.lock().expect("mailbox lock").theme.size;
                    self.mailbox.emit(UiIntent::ActionPanelMove {
                        session_id,
                        delta: navigation::page_delta(
                            key,
                            ap.selected_index,
                            ap.actions.len(),
                            navigation::panel_rows(size, _window.viewport_size().height.into()),
                        ),
                    });
                }
                "enter" => {
                    if let Some(intent) = action_labels::enter(
                        ap,
                        session_id,
                        &event.keystroke,
                        cfg!(target_os = "macos"),
                    ) {
                        self.mailbox.emit(intent);
                    }
                }
                "actions" => {
                    if let Some(frame_id) = self.active_frame_id() {
                        self.mailbox.emit(UiIntent::ToggleActionPanel {
                            session_id,
                            frame_id,
                        });
                    }
                }
                _ => {}
            }
            return;
        }

        // 3. Active View navigation
        if self.form_menu.take().is_some() {
            _cx.notify();
            if key == "escape" {
                return;
            }
        }
        if key == "escape" {
            if self.filter_menu_open {
                self.filter_menu_open = false;
                _cx.notify();
                return;
            }
            if self.open_calendar.is_some() {
                self.open_calendar = None;
                _cx.notify();
                return;
            }
            self.mailbox.emit(UiIntent::Escape { session_id });
            return;
        }

        // 3b. Native Form view takes keyboard ownership before List/Grid shortcuts
        if key == "tab" && self.open_calendar.take().is_some() {
            _cx.notify();
        }
        self.mailbox.sync_form_input(&mut self.snapshot);
        if let Some(ViewNode::Form {
            frame_id,
            fields,
            focused_index,
            ..
        }) = &self.snapshot.active_view
        {
            match key {
                "tab" if mods.shift => self.mailbox.emit(UiIntent::FormMoveFocus {
                    session_id,
                    frame_id: *frame_id,
                    delta: -1,
                }),
                "tab" => self.mailbox.emit(UiIntent::FormMoveFocus {
                    session_id,
                    frame_id: *frame_id,
                    delta: 1,
                }),
                "enter" if enter == Some(LocalEnter::Mod) => {
                    self.mailbox.emit(UiIntent::FormSubmit {
                        session_id,
                        frame_id: *frame_id,
                    })
                }
                _ => {
                    if let Some(field) = fields.get(*focused_index) {
                        let is_space =
                            key == "space" || event.keystroke.key_char.as_deref() == Some(" ");
                        let calendar = self
                            .snapshot
                            .breadcrumbs
                            .last()
                            .is_some_and(|id| id == "builtin.calendar");
                        match &field.kind {
                            FormFieldKind::Dropdown { .. }
                                if calendar
                                    && field.id == "duration"
                                    && fields.iter().any(|f| {
                                        f.id == "time" && form_pickers::is_all_day(&f.value)
                                    }) => {}
                            FormFieldKind::TimePicker if calendar && is_space => {
                                self.mailbox.emit(UiIntent::FormEditField {
                                    session_id,
                                    frame_id: *frame_id,
                                    field_id: field.id.clone(),
                                    value: if form_pickers::is_all_day(&field.value) {
                                        "9:00 AM".into()
                                    } else {
                                        form_pickers::ALL_DAY_VALUE.into()
                                    },
                                });
                            }
                            FormFieldKind::Checkbox
                            | FormFieldKind::Dropdown { .. }
                            | FormFieldKind::TagPicker { .. } => {
                                if is_space
                                    || (matches!(field.kind, FormFieldKind::Dropdown { .. })
                                        && matches!(key, "right" | "down"))
                                {
                                    self.mailbox.emit(UiIntent::FormToggleField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                    });
                                }
                            }
                            FormFieldKind::DatePicker => match key {
                                "up" => {
                                    let delta = if mods.shift { 7 } else { 1 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, delta),
                                    });
                                }
                                "down" => {
                                    let delta = if mods.shift { -7 } else { -1 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, delta),
                                    });
                                }
                                "right" => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, 1),
                                    });
                                }
                                "left" => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, -1),
                                    });
                                }
                                _ if is_space => {
                                    let is_same =
                                        self.open_calendar.as_ref().is_some_and(|(f, id, _, _)| {
                                            *f == *frame_id && id == &field.id
                                        });
                                    if is_same {
                                        self.open_calendar = None;
                                    } else {
                                        let d = form_pickers::parse_date_prefix(&field.value)
                                            .unwrap_or_else(form_pickers::local_today);
                                        self.open_calendar = Some((
                                            *frame_id,
                                            field.id.clone(),
                                            d.year(),
                                            d.month(),
                                        ));
                                    }
                                    _cx.notify();
                                }
                                "backspace" | "delete" if mods.platform => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: String::new(),
                                    });
                                }
                                "backspace" => {
                                    let mut next = field.value.clone();
                                    next.pop();
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
                                    });
                                }
                                _ if !mod_pressed && !mods.alt => {
                                    if let Some(ch) = &event.keystroke.key_char
                                        && !ch.is_empty()
                                        && ch.chars().all(|c| c.is_ascii_digit() || c == '-')
                                        && field.value.len() + ch.len() <= 10
                                    {
                                        let mut next = field.value.clone();
                                        next.push_str(ch);
                                        self.mailbox.emit(UiIntent::FormEditField {
                                            session_id,
                                            frame_id: *frame_id,
                                            field_id: field.id.clone(),
                                            value: next,
                                        });
                                    }
                                }
                                _ => {}
                            },
                            FormFieldKind::TimePicker => match key {
                                "up" | "right" => {
                                    let delta = if mods.shift { 60 } else { 15 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_time(&field.value, delta),
                                    });
                                }
                                "down" | "left" => {
                                    let delta = if mods.shift { -60 } else { -15 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_time(&field.value, delta),
                                    });
                                }
                                "a" | "A" if !mod_pressed && !mods.alt => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::set_meridiem(&field.value, false),
                                    });
                                }
                                "p" | "P" if !mod_pressed && !mods.alt => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::set_meridiem(&field.value, true),
                                    });
                                }
                                "backspace" | "delete" if mods.platform => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: String::new(),
                                    });
                                }
                                "backspace" => {
                                    let next = if form_pickers::is_all_day(&field.value) {
                                        String::new()
                                    } else {
                                        let (mut clock, _) =
                                            form_pickers::split_time_display(&field.value);
                                        clock.pop();
                                        form_pickers::apply_time_edit(&field.value, &clock)
                                    };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
                                    });
                                }
                                _ if !mod_pressed && !mods.alt => {
                                    if let Some(ch) = &event.keystroke.key_char
                                        && !ch.is_empty()
                                        && ch.chars().all(|c| c.is_ascii_digit() || c == ':')
                                    {
                                        let (mut clock, _) =
                                            if form_pickers::is_all_day(&field.value) {
                                                (String::new(), None)
                                            } else {
                                                form_pickers::split_time_display(&field.value)
                                            };
                                        if clock.len() + ch.len() <= 5 {
                                            clock.push_str(ch);
                                            let next =
                                                form_pickers::apply_time_edit(&field.value, &clock);
                                            self.mailbox.emit(UiIntent::FormEditField {
                                                session_id,
                                                frame_id: *frame_id,
                                                field_id: field.id.clone(),
                                                value: next,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            },
                            FormFieldKind::Text
                            | FormFieldKind::Password
                            | FormFieldKind::TextArea => {}
                        }
                    }
                }
            }
            return;
        }

        let cycle_filter_mod =
            (cfg!(target_os = "macos") && mods.platform && !mods.control && !mods.alt)
                || (!cfg!(target_os = "macos") && mods.alt && !mods.control && !mods.platform);
        if key == "p" && cycle_filter_mod {
            if let Some(
                ViewNode::List {
                    frame_id,
                    filter: Some(_),
                    ..
                }
                | ViewNode::Grid {
                    frame_id,
                    filter: Some(_),
                    ..
                },
            ) = &self.snapshot.active_view
            {
                self.filter_menu_open = false;
                self.mailbox.emit(UiIntent::CycleListFilter {
                    session_id,
                    frame_id: *frame_id,
                });
                _cx.notify();
                return;
            }
        }
        if self.filter_menu_open {
            self.filter_menu_open = false;
            _cx.notify();
        }

        if key == "actions" {
            if let Some(frame_id) = self.active_frame_id() {
                self.mailbox.emit(UiIntent::ToggleActionPanel {
                    session_id,
                    frame_id,
                });
            }
            return;
        }

        if let Some(ViewNode::Detail {
            frame_id, actions, ..
        }) = &self.snapshot.active_view
        {
            if key == "enter" {
                let Some((_, action)) = enter.and_then(|key| key.resolve(actions)) else {
                    return;
                };
                self.mailbox.emit(UiIntent::Activate {
                    session_id,
                    frame_id: *frame_id,
                    target_item_id: cast_protocol::ItemId("detail".into()),
                    action_id: action.id.clone(),
                });
                return;
            }
        }

        if let Some(ViewNode::Grid {
            frame_id,
            view_gen,
            columns,
            sections,
            selected_index,
            ..
        }) = &self.snapshot.active_view
        {
            let cols = (*columns).clamp(2, 8) as i32;
            if let Some(delta) = adaptive_grid::movement(key, cols) {
                self.editor.navigate_results();
                self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta,
                });
                return;
            }
            match key {
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
                        if let Some((_, action)) = enter.and_then(|key| key.resolve(&item.actions))
                        {
                            self.mailbox.emit(UiIntent::ActivateSelection {
                                session_id,
                                frame_id: *frame_id,
                                view_gen: *view_gen,
                                target_item_id: item.id.clone(),
                                action_id: action.id.clone(),
                            });
                        }
                    }
                }
                _ => {
                    if let Some(idx) = quick_select_index(
                        key,
                        mods.platform,
                        mods.control,
                        mods.alt,
                        mods.shift,
                        cfg!(target_os = "macos"),
                    ) {
                        if let Some(item) = results::item_at(sections, idx) {
                            if let Some(action) = item.actions.first() {
                                self.mailbox.emit(UiIntent::SelectIndex {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    index: idx,
                                });
                                self.mailbox.emit(UiIntent::ActivateSelection {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    target_item_id: item.id.clone(),
                                    action_id: action.id.clone(),
                                });
                            }
                        }
                    }
                }
            }
            return;
        }

        if self.settings_key(event, key, _cx) {
            return;
        }
        if let Some(ViewNode::List {
            frame_id,
            view_gen,
            sections,
            selected_index,
            ..
        }) = &self.snapshot.active_view
        {
            match key {
                "down" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: 1,
                }),
                "up" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -1,
                }),
                "pageup" | "pagedown" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: navigation::page_delta(
                        key,
                        *selected_index,
                        sections.iter().map(|s| s.items.len()).sum(),
                        8,
                    ),
                }),
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
                        if let Some((_, action)) = enter.and_then(|key| key.resolve(&item.actions))
                        {
                            self.mailbox.emit(UiIntent::ActivateSelection {
                                session_id,
                                frame_id: *frame_id,
                                view_gen: *view_gen,
                                target_item_id: item.id.clone(),
                                action_id: action.id.clone(),
                            });
                        }
                    } else if enter == Some(LocalEnter::Plain)
                        && sections.iter().all(|s| s.items.is_empty())
                    {
                        self.mailbox.emit(UiIntent::SubmitCurrentPath {
                            session_id,
                            frame_id: *frame_id,
                            view_gen: *view_gen,
                        });
                    }
                }
                "tab" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
                        self.mailbox.emit(UiIntent::AutocompleteSelection {
                            session_id,
                            frame_id: *frame_id,
                            view_gen: *view_gen,
                            target_item_id: item.id.clone(),
                        });
                    }
                }
                _ => {
                    if let Some(idx) = quick_select_index(
                        key,
                        mods.platform,
                        mods.control,
                        mods.alt,
                        mods.shift,
                        cfg!(target_os = "macos"),
                    ) {
                        if let Some(item) = results::item_at(sections, idx) {
                            if let Some(action) = item.actions.first() {
                                self.mailbox.emit(UiIntent::SelectIndex {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    index: idx,
                                });
                                self.mailbox.emit(UiIntent::ActivateSelection {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    target_item_id: item.id.clone(),
                                    action_id: action.id.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn active_frame_id(&self) -> Option<cast_protocol::FrameId> {
        match &self.snapshot.active_view {
            Some(ViewNode::List { frame_id, .. })
            | Some(ViewNode::Grid { frame_id, .. })
            | Some(ViewNode::Detail { frame_id, .. })
            | Some(ViewNode::Form { frame_id, .. }) => Some(*frame_id),
            None => None,
        }
    }
}

pub(super) fn quick_select_index(
    key: &str,
    platform: bool,
    control: bool,
    alt: bool,
    shift: bool,
    is_macos: bool,
) -> Option<usize> {
    if alt || shift {
        return None;
    }
    let allowed_mod = if is_macos {
        platform && !control
    } else {
        platform || control
    };
    if !allowed_mod {
        return None;
    }
    match key {
        "1" => Some(0),
        "2" => Some(1),
        "3" => Some(2),
        "4" => Some(3),
        "5" => Some(4),
        "6" => Some(5),
        "7" => Some(6),
        "8" => Some(7),
        "9" => Some(8),
        _ => None,
    }
}
