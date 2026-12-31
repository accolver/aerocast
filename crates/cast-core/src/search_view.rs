//! Query-scoped lists share navigation and activation validation with root,
//! but never put results, payloads or usage records into the global catalog.
use super::*;
use cast_plugin_api::ListSearchResult;

#[derive(Debug, Clone)]
pub(super) struct Search {
    pub placeholder: String,
    search_on_empty: bool,
    pub loading: bool,
    error: Option<String>,
    empty_state: Option<EmptyState>,
    payloads: Vec<BTreeMap<String, String>>,
    restore_setting: Option<String>,
    pub(super) preview_active: bool,
}

impl Search {
    pub(super) fn theme_picker(&self, index: usize) -> Option<cast_protocol::ThemePicker> {
        let payload = self.payloads.get(index)?;
        match payload.get("setting")?.as_str() {
            "theme.preset" | "theme.light-theme" | "theme.dark-theme" => {
                Some(cast_protocol::ThemePicker {
                    current: payload.get("current-action").cloned().map(ActionId),
                })
            }
            _ => None,
        }
    }

    pub(super) fn selected_setting(&self, index: usize) -> Option<&str> {
        let payload = self.payloads.get(index)?;
        payload
            .get("setting")
            .or_else(|| payload.get("provider"))
            .map(String::as_str)
    }

    // Keep the flattened order identical to the action payload indices.
    pub(super) fn grouped_sections(&self, items: &[ListItem]) -> Vec<ListSection> {
        let mut sections: Vec<ListSection> = Vec::new();
        for (item, payload) in items.iter().zip(&self.payloads) {
            let title = payload.get("group").cloned();
            let mut item = item.clone();
            if let Some(value) = payload.get("preview").or_else(|| payload.get("current")) {
                item.accessories.push(cast_protocol::Accessory {
                    text: value.clone(),
                    tag: false,
                });
            }
            if let Some(last) = sections.last_mut().filter(|s| s.title == title) {
                last.items.push(item);
            } else {
                sections.push(ListSection {
                    title,
                    items: vec![item],
                });
            }
        }
        sections
    }

    pub fn purge(&mut self) {
        self.empty_state = None;
        self.restore_setting = None;
        self.preview_active = false;
        for value in self.payloads.iter_mut().flat_map(|p| p.values_mut()) {
            value.zeroize();
        }
        self.payloads.clear();
    }

    fn guidance(&self, owner: &PluginId) -> (&str, &str) {
        match owner.as_str() {
            "builtin.files" => (
                "Find a file by name or path",
                "Try a filename like report.pdf",
            ),
            "builtin.notes" => (
                "Quick Capture",
                "Type + Buy train tickets to capture a note.",
            ),
            _ => ("Start typing", self.placeholder.as_str()),
        }
    }

    pub fn empty(&self, owner: &PluginId, query: &str) -> EmptyState {
        let (title, description) = if let Some(error) = &self.error {
            ("Search failed", error.as_str())
        } else if self.loading {
            ("Searching…", "")
        } else if let Some(empty) = &self.empty_state {
            return empty.clone();
        } else if query.trim().is_empty() {
            self.guidance(owner)
        } else {
            ("No results", "Try a different query")
        };
        EmptyState {
            title: title.into(),
            description: description.into(),
        }
    }
}

pub(super) struct SettingsPosition {
    owner: PluginId,
    placeholder: String,
    key: Option<String>,
    query: String,
}

impl LauncherState {
    pub(super) fn settings_positions(&self) -> Vec<SettingsPosition> {
        let OverlayState::Visible { stack, .. } = &self.overlay else {
            return vec![];
        };
        stack
            .iter()
            .skip(1)
            .map_while(|frame| {
                if !matches!(
                    frame.owner_plugin.as_str(),
                    "builtin.settings" | "builtin.shortcuts"
                ) {
                    return None;
                }
                let search = frame.search.as_ref()?;
                let key = frame
                    .selected_index
                    .and_then(|i| search.payloads.get(i))
                    .and_then(|p| {
                        p.get("setting")
                            .or_else(|| p.get("provider"))
                            .or_else(|| p.get("key"))
                    })
                    .cloned()
                    .or_else(|| search.restore_setting.clone());
                // Preserve the command browser across enable/disable and reorder
                // operations. Don't replay typed edit operands like "currency EUR".
                let query = match &frame.kind {
                    FrameKind::RootSearch { query, .. }
                        if frame.owner_plugin.as_str() == "builtin.settings"
                            && matches!(
                                query.split_whitespace().next(),
                                Some("commands" | "fallback")
                            ) =>
                    {
                        query.clone()
                    }
                    _ => String::new(),
                };
                Some(SettingsPosition {
                    owner: frame.owner_plugin.clone(),
                    placeholder: search.placeholder.clone(),
                    key,
                    query,
                })
            })
            .collect()
    }

    pub(super) fn restore_settings(&mut self, position: SettingsPosition) {
        let SettingsPosition {
            owner,
            placeholder,
            key,
            query,
        } = position;
        self.push_search_view(owner.clone(), placeholder, true);
        if let OverlayState::Visible { stack, .. } = &mut self.overlay
            && let Some(frame) = stack.last_mut()
            && frame.owner_plugin == owner
            && let Some(search) = frame.search.as_mut()
        {
            search.restore_setting = key;
            if let FrameKind::RootSearch { query: text, .. } = &mut frame.kind {
                *text = query;
            }
        }
    }

    pub fn push_search(&mut self, owner: PluginId, placeholder: String) {
        self.push_search_view(owner, placeholder, false);
    }

    pub fn push_search_view(
        &mut self,
        owner: PluginId,
        placeholder: String,
        search_on_empty: bool,
    ) {
        let OverlayState::Visible {
            stack,
            confirmation: None,
            action_panel: None,
            ..
        } = &mut self.overlay
        else {
            return;
        };
        let shortcuts_from_settings = stack.len() == 2
            && stack[1].owner_plugin.as_str() == "builtin.settings"
            && owner.as_str() == "builtin.shortcuts";
        // Keep the parent row and its payloads in their original frame. A
        // child may never switch provider or inherit a private session.
        let nested_picker = stack.len() < 4 && owner.is_builtin() && stack.last().is_some_and(|f| {
            f.owner_plugin == owner && !f.is_extension && f.private.is_none()
                && f.search.as_ref().is_some_and(|s| !s.loading)
        });
        if (stack.len() != 1 && !shortcuts_from_settings && !nested_picker)
            || !self.plugins.is_active(&owner)
        {
            return;
        }
        stack.push(ViewFrame {
            is_extension: false,
            frame_id: FrameId(self.next_frame_id),
            view_gen: ViewGen(self.next_view_gen),
            query_gen: allocate_query(&mut self.next_query_gen),
            owner_plugin: owner,
            kind: FrameKind::RootSearch {
                query: String::new(),
                rendered_items: vec![],
            },
            selected_index: None,
            completed_dir_path: None,
            private: None,
            image_detail_lru: Vec::new(),
            filter: None,
            search: Some(Search {
                placeholder,
                search_on_empty,
                loading: search_on_empty,
                error: None,
                empty_state: None,
                payloads: vec![],
                restore_setting: None,
                preview_active: false,
            }),
        });
        self.next_view_gen += 1;
        self.next_frame_id += 1;
        self.root_typeahead = self.active_search().map(|(ticket, ..)| ticket);
    }

    pub fn active_search(&self) -> Option<(QueryTicket, &PluginId, &str)> {
        let OverlayState::Visible {
            session_id, stack, ..
        } = &self.overlay
        else {
            return None;
        };
        let f = stack.last()?;
        f.search.as_ref()?;
        let FrameKind::RootSearch { query, .. } = &f.kind else {
            return None;
        };
        Some((
            QueryTicket {
                session: *session_id,
                frame: f.frame_id,
                generation: f.query_gen,
                epoch: self.lock_epoch,
            },
            &f.owner_plugin,
            query,
        ))
    }

    pub fn active_list_ticket(&self) -> Option<QueryTicket> {
        self.active_root_query()
            .map(|(t, _)| t)
            .or_else(|| self.active_search().map(|(t, ..)| t))
    }

    /// Re-triggers search on the active pushed search frame (e.g. after uninstalling an app).
    pub fn refresh_active_search(&mut self) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(f) = stack.last_mut() else {
            return false;
        };
        let Some(search) = &mut f.search else {
            return false;
        };
        let FrameKind::RootSearch {
            query,
            rendered_items,
        } = &mut f.kind
        else {
            return false;
        };
        f.query_gen = allocate_query(&mut self.next_query_gen);
        f.view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        search.purge();
        search.loading = search.search_on_empty || !query.trim().is_empty();
        search.error = None;
        rendered_items.clear();
        f.selected_index = None;
        true
    }

    pub(super) fn handle_search_input(&mut self, intent: &UiIntent) -> bool {
        let OverlayState::Visible {
            session_id: current,
            stack,
            confirmation: None,
            action_panel: None,
            ..
        } = &mut self.overlay
        else {
            return false;
        };
        let Some(f) = stack.last_mut() else {
            return false;
        };
        let Some(search) = &mut f.search else {
            return false;
        };
        let FrameKind::RootSearch {
            query,
            rendered_items,
        } = &mut f.kind
        else {
            return false;
        };
        let mut error = None;
        match intent {
            UiIntent::QueryChanged {
                session_id,
                frame_id,
                query: next,
            } if current == session_id && *frame_id == f.frame_id => {
                f.completed_dir_path = None;
                if next.len() > cast_platform::MAX_SEARCH_QUERY_BYTES {
                    query.clear();
                    error = Some("Search text exceeds 1,024 bytes".into());
                } else {
                    query.clone_from(next);
                }
            }
            UiIntent::Escape { session_id } if session_id == current => {
                if query.is_empty() {
                    stack.pop();
                    let popped_to_root = stack.len() == 1;
                    if popped_to_root {
                        self.clear_toast();
                    }
                    return true;
                }
                query.clear();
                f.completed_dir_path = None;
            }
            _ => return false,
        }
        f.query_gen = allocate_query(&mut self.next_query_gen);
        f.view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        search.purge();
        search.preview_active = false;
        search.loading = error.is_none() && (search.search_on_empty || !query.trim().is_empty());
        search.error = error;
        rendered_items.clear();
        f.selected_index = None;
        true
    }

    pub fn finish_search(
        &mut self,
        ticket: QueryTicket,
        results: Result<Vec<CatalogEntry>, String>,
    ) -> bool {
        self.finish_list_search(ticket, results.map(|rows| ListSearchResult {
            rows,
            empty_state: None,
        }))
    }

    pub fn finish_list_search(
        &mut self,
        ticket: QueryTicket,
        results: Result<ListSearchResult, String>,
    ) -> bool {
        let Some((active, owner, _)) = self.active_search() else {
            return false;
        };
        if ticket != active || !self.plugins.is_active(owner) {
            return false;
        }
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let f = stack.last_mut().unwrap();
        let search = f.search.as_mut().unwrap();
        if !search.loading {
            return false;
        }
        search.loading = false;
        let FrameKind::RootSearch {
            query,
            rendered_items,
        } = &mut f.kind
        else {
            return false;
        };
        match results {
            Err(e) => search.error = Some(e),
            Ok(ListSearchResult { rows, empty_state }) => {
                search.empty_state = empty_state;
                let limit = match f.owner_plugin.as_str() {
                    "builtin.settings" | "builtin.shortcuts" => 4096,
                    _ => 100,
                };
                for row in rows.into_iter().take(limit) {
                    if row.plugin_id != f.owner_plugin
                        || row.stable_key.plugin_id() != Some(f.owner_plugin.as_str())
                        || row.actions.is_empty()
                        || row.actions[0].destructive
                        || row
                            .payload
                            .get("needs_confirmation")
                            .is_some_and(|v| v == "true")
                    {
                        continue;
                    }
                    rendered_items.push(ListItem {
                        id: ItemId(format!(
                            "search:{}:{}",
                            ticket.generation.0,
                            rendered_items.len()
                        )),
                        stable_key: row.stable_key,
                        title: row.title,
                        subtitle: row.subtitle,
                        icon: row.icon,
                        accessories: vec![],
                        actions: row.actions,
                    });
                    search.payloads.push(row.payload);
                }
            }
        }
        let empty_query = query.trim().is_empty();
        let current_theme = (f.owner_plugin.as_str() == "builtin.themes" && empty_query).then(|| {
            rendered_items
                .iter()
                .zip(&search.payloads)
                .position(|(item, payload)| {
                    payload.get("field").map(String::as_str) == Some("preset")
                        && item.subtitle.as_deref() == Some("Current")
                })
        });
        f.selected_index = search
            .restore_setting
            .take()
            .and_then(|key| {
                search.payloads.iter().position(|p| {
                    p.get("setting")
                        .or_else(|| p.get("provider"))
                        .or_else(|| p.get("key"))
                        == Some(&key)
                })
            })
            .or_else(|| current_theme.flatten())
            .or_else(|| (!rendered_items.is_empty()).then_some(0));
        if f.owner_plugin.as_str() == "builtin.themes" {
            search.preview_active = !empty_query && f.selected_index.is_some();
        }
        f.view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        true
    }

    pub fn active_theme_preview(&self) -> Option<(&str, &str)> {
        let OverlayState::Visible { stack, .. } = &self.overlay else {
            return None;
        };
        let frame = stack.last()?;
        if frame.owner_plugin.as_str() != "builtin.themes" {
            return None;
        }
        let search = frame.search.as_ref()?;
        if !search.preview_active {
            return None;
        }
        let payload = search.payloads.get(frame.selected_index?)?;
        Some((payload.get("field")?.as_str(), payload.get("value")?.as_str()))
    }

    pub(super) fn search_action(&self, id: &ItemId, action: &ActionId) -> Option<CoreEffect> {
        let OverlayState::Visible { stack, .. } = &self.overlay else {
            return None;
        };
        let f = stack.last()?;
        let search = f.search.as_ref()?;
        let FrameKind::RootSearch { rendered_items, .. } = &f.kind else {
            return None;
        };
        let (index, item) = rendered_items
            .iter()
            .enumerate()
            .find(|(_, i)| &i.id == id)?;
        if f.owner_plugin.as_str() == "builtin.settings" && action.0 == "manage-shortcuts" {
            return Some(CoreEffect::ExecutePluginAction {
                plugin_id: PluginId::new("builtin.shortcuts"),
                stable_key: StableCommandKey::new("builtin.shortcuts", "manage"),
                action_id: ActionId("manage".into()),
                payload: BTreeMap::new(),
                fallback_text: None,
            });
        }
        Some(CoreEffect::ExecutePluginAction {
            plugin_id: f.owner_plugin.clone(),
            stable_key: item.stable_key.clone(),
            action_id: action.clone(),
            payload: search.payloads[index].clone(),
            fallback_text: None,
        })
    }
}
