//! Scoped catalog identity, query tickets, ranking and inline result merging.
use super::*;

impl ViewFrame {
    pub(super) fn empty_task_form(&self) -> bool {
        matches!(&self.kind, FrameKind::Form { stable_key: Some(key), fields, .. }
            if matches!(key.as_str(), "builtin.todoist:quick-add" | "builtin.todoist:create-task")
                && !self.is_extension && fields.iter().all(|f| f.value.is_empty()))
    }

    fn hotkey_item(&self) -> Option<&ListItem> {
        let index = self.selected_index?;
        match &self.kind {
            FrameKind::RootSearch { rendered_items, .. } => rendered_items.get(index),
            FrameKind::List { sections, .. } | FrameKind::Grid { sections, .. } => {
                section_item_at(sections, index)
            }
            _ => None,
        }
    }

    fn hotkey_provider(&self) -> &str {
        // Only the mixed root takes its provider from the item. Extension
        // frames must never be able to claim another provider's shortcuts.
        if self.owner_plugin.as_str() == "core.root"
            && let Some(provider) = self
                .hotkey_item()
                .and_then(|item| item.stable_key.plugin_id())
        {
            return provider;
        }
        self.owner_plugin.as_str()
    }

    fn hotkey_setting(&self) -> Option<&str> {
        self.search.as_ref()?.selected_setting(self.selected_index?)
    }

    pub(super) fn context_hotkey_key(&self, id: &ActionId) -> String {
        let provider = self.hotkey_provider();
        if provider == "builtin.settings"
            && let Some(setting) = self.hotkey_setting()
        {
            return AeroCastConfig::scoped_hotkey(&format!("{provider}:{setting}"), &id.0);
        }
        AeroCastConfig::scoped_hotkey(provider, &id.0)
    }

    fn matches_hotkey_scope(&self, scope: &str) -> bool {
        let provider = self.hotkey_provider();
        let Some((owner, command)) = scope.split_once(':') else {
            return provider == scope;
        };
        if provider != owner {
            return false;
        }
        if owner == "builtin.settings" && self.search.is_some() {
            return self.hotkey_setting() == Some(command);
        }
        let stable = match &self.kind {
            FrameKind::Detail { stable_key, .. } => stable_key.as_ref(),
            _ => self.hotkey_item().map(|item| &item.stable_key),
        };
        stable.is_some_and(|key| key.as_str() == scope)
    }
}

impl LauncherState {
    /// Both routes record usage and dispatch against the standalone command.
    pub(super) fn app_action_entry(
        &self,
        key: &StableCommandKey,
        action: &ActionId,
    ) -> Option<EntryId> {
        if key.plugin_id() != Some("builtin.apps") {
            return None;
        }
        let parent = &self.entries[*self.by_key.get(key)?];
        let binding = StableCommandKey(format!("{}#{}", key.as_str(), action.0));
        let id = *self.by_key.get(&binding)?;
        self.entries[id].mirrors_app_action(parent, action).then_some(id)
    }

    /// Keep the provider's local hints unless this exact action has a binding.
    /// Only decorate the snapshot: dispatch always uses the original action.
    pub(super) fn panel_actions(
        &self,
        panel: &ActionPanelState,
        frame: Option<&ViewFrame>,
    ) -> Vec<ActionNode> {
        let mut actions = panel.filtered_actions.clone();
        let Some(frame) = frame else { return actions };
        let catalog = frame
            .hotkey_item()
            .filter(|item| {
                frame.owner_plugin.as_str() == "core.root"
                    && item.id.0.starts_with("catalog:")
                    && panel.target_item_id.as_ref() == Some(&item.id)
            })
            .and_then(|item| self.by_key.get(&item.stable_key).copied());
        for (key, chord) in &self.config.hotkeys {
            let id = if let Some((scope, id)) = AeroCastConfig::context_hotkey(key) {
                if !scope.is_none_or(|scope| {
                    if panel.system.is_empty() {
                        frame.matches_hotkey_scope(scope)
                    } else {
                        scope == "builtin.system"
                    }
                }) {
                    continue;
                }
                ActionId(id.to_owned())
            } else if let Some(target) = catalog
                && let Some((entry, action)) = self.catalog_binding(key)
            {
                let Some(id) =
                    action.or_else(|| self.entries[entry].actions.first().map(|a| a.id.clone()))
                else {
                    continue;
                };
                if entry != target
                    && !self.entries[entry].mirrors_app_action(&self.entries[target], &id)
                {
                    continue;
                }
                id
            } else {
                continue;
            };
            if let Some(action) = actions.iter_mut().find(|a| a.id == id) {
                action.shortcut = Some(cast_config::shortcut_label(
                    chord,
                    self.config.general.show_hyper,
                ));
            }
        }
        actions
    }

    pub fn catalog_entries(&self) -> impl Iterator<Item = &CatalogEntry> {
        self.entries.values()
    }

    pub fn root_catalog_entries(&self) -> impl Iterator<Item = &CatalogEntry> {
        self.search_index
            .candidates(None, "")
            .filter(|(_, child)| !*child)
            .filter_map(|(id, _)| self.entries.get(id))
    }

    /// Focus an exact catalog entry, including commands outside the ranked limit.
    /// Submit `Some(intent)` through normal activation. `None` means that the
    /// target is already open or was restored and must not be invoked again.
    pub fn focus_command(
        &mut self,
        key: &StableCommandKey,
        origin: Option<FrontmostApp>,
        now: SimInstant,
        wall: SimWallTime,
    ) -> Result<Option<UiIntent>, &'static str> {
        let id = *self.by_key.get(key).ok_or("Command not found")?;
        self.focus_catalog_action(id, None, origin, now, wall)
    }

    pub(super) fn catalog_binding(&self, key: &str) -> Option<(EntryId, Option<ActionId>)> {
        // Command IDs can contain '#'. Prefer the full existing key, then the
        // longest matching command prefix with an actual action on that entry.
        if let Some(&id) = self.by_key.get(&StableCommandKey(key.into())) {
            return Some((id, None));
        }
        key.rmatch_indices('#').find_map(|(split, _)| {
            let &id = self.by_key.get(&StableCommandKey(key[..split].into()))?;
            let action = self.entries[id]
                .actions
                .iter()
                .find(|a| a.id.0 == key[split + 1..])?;
            Some((id, Some(action.id.clone())))
        })
    }

    /// Context bindings stay registered even while the launcher is hidden.
    pub fn hotkey_available(&self, key: &str) -> bool {
        if key.starts_with("context:") {
            return match AeroCastConfig::context_hotkey(key) {
                None => false,
                Some((None, _)) => true,
                Some((Some(scope), _)) => {
                    let provider = scope.split_once(':').map_or(scope, |(id, _)| id);
                    (provider == "core.root" || self.plugins.is_active(&PluginId::new(provider)))
                        && !self.config.search.disabled_commands.contains(scope)
                }
            };
        }
        self.catalog_binding(key).is_some_and(|(id, _)| {
            let entry = &self.entries[id];
            self.plugins.is_active(&entry.plugin_id) && !entry.actions.is_empty()
        })
    }

    pub fn focus_hotkey(
        &mut self,
        key: &str,
        origin: Option<FrontmostApp>,
        now: SimInstant,
        wall: SimWallTime,
    ) -> Result<Option<UiIntent>, &'static str> {
        if matches!(&self.overlay, OverlayState::Visible { action_panel: Some(panel), .. } if panel.recorder.is_some())
        {
            return Err("Finish recording the shortcut first");
        }
        if key.starts_with("context:") {
            let (scope, action) =
                AeroCastConfig::context_hotkey(key).ok_or("Invalid context hotkey")?;
            return self.context_action(scope, action, now, wall).map(Some);
        }
        let (id, action) = self
            .catalog_binding(key)
            .ok_or("Command or action not found")?;
        self.focus_catalog_action(id, action, origin, now, wall)
    }

    fn context_action(
        &mut self,
        scope: Option<&str>,
        action: &str,
        now: SimInstant,
        wall: SimWallTime,
    ) -> Result<UiIntent, &'static str> {
        let OverlayState::Visible {
            session_id,
            stack,
            action_panel,
            confirmation,
            ..
        } = &self.overlay
        else {
            return Err("Open AeroCast and select an item first");
        };
        if self.session_locked || confirmation.is_some() {
            return Err("Action unavailable during lock or confirmation");
        }
        let session_id = *session_id;
        let frame = stack.last().ok_or("No active view")?;
        let frame_id = frame.frame_id;
        if let Some(target) = action_panel
            .as_ref()
            .and_then(|p| p.target_item_id.as_ref())
            && !matches!(frame.kind, FrameKind::Detail { .. })
            && frame.hotkey_item().is_none_or(|item| &item.id != target)
        {
            return Err("Selection changed; reopen the action panel");
        }
        if let Some(scope) = scope {
            let matches = if action_panel.as_ref().is_some_and(|p| !p.system.is_empty()) {
                scope == "builtin.system"
            } else {
                frame.matches_hotkey_scope(scope)
            };
            if !matches {
                return Err("Action unavailable for the current selection");
            }
        }
        let temporary = action_panel.is_none();
        if temporary {
            // Use the same target and dynamically appended actions as the UI.
            self.handle_intent(
                UiIntent::ToggleActionPanel {
                    session_id,
                    frame_id,
                },
                now,
                wall,
            );
        }
        let OverlayState::Visible { action_panel, .. } = &mut self.overlay else {
            return Err("No active view");
        };
        let intent = action_panel.as_ref().and_then(|panel| {
            let index = panel
                .filtered_actions
                .iter()
                .position(|a| a.id.0 == action)?;
            // System choices are targets themselves (e.g. processes), not
            // operations on a shared item. Never switch targets by hotkey.
            if !panel.system.is_empty() && panel.selected_index != Some(index) {
                return None;
            }
            Some(UiIntent::ActionPanelClick {
                session_id,
                revision: panel.revision,
                index,
                action_id: panel.filtered_actions[index].id.clone(),
            })
        });
        if temporary && intent.is_none() {
            *action_panel = None;
        }
        intent.ok_or("Action unavailable for the current selection")
    }

    fn focus_catalog_action(
        &mut self,
        id: EntryId,
        action: Option<ActionId>,
        mut origin: Option<FrontmostApp>,
        now: SimInstant,
        wall: SimWallTime,
    ) -> Result<Option<UiIntent>, &'static str> {
        let entry = &self.entries[id];
        if !self.plugins.is_active(&entry.plugin_id) || self.session_locked {
            return Err("Command unavailable");
        }
        let primary = &entry.actions.first().ok_or("No primary action")?.id;
        let action_id = action.unwrap_or_else(|| primary.clone());
        let same_form = |frame: &ViewFrame| {
            !frame.is_extension
                && frame.owner_plugin == entry.plugin_id
                && &action_id == primary
                && matches!(&frame.kind, FrameKind::Form { stable_key: Some(key), action_id: origin, .. }
                    if key == &entry.stable_key && origin.as_ref().is_none_or(|op| op == &action_id))
        };
        const FINISH_FORM: &str = "Finish or cancel the current form first";
        if let OverlayState::Visible {
            session_id,
            origin_app,
            confirmation,
            stack,
            catalog_target,
            action_panel,
            ..
        } = &self.overlay
        {
            if confirmation.is_some() {
                return Err("Finish the current confirmation first");
            }
            if stack.last().is_some_and(|frame| {
                same_form(frame)
                    || (frame.owner_plugin == entry.plugin_id
                        && catalog_target
                            .as_ref()
                            .is_some_and(|(fid, command, action)| {
                                *fid == frame.frame_id && *command == id && action == &action_id
                            }))
            }) {
                return Ok(None);
            }
            if stack.iter().any(|frame| {
                matches!(frame.kind, FrameKind::Form { .. }) && !frame.empty_task_form()
            }) {
                return Err(FINISH_FORM);
            }
            if action_id.0 == "open"
                && self.catalog_prefix(&entry.stable_key).is_some()
                && self
                    .active_root_query()
                    .and_then(|(_, query)| self.scope(query))
                    .is_some_and(|(owner, _)| owner == &entry.plugin_id)
            {
                return Ok(None);
            }
            // A focused root item still needs its action executed (e.g. a
            // volume command), but not a new session or a cleared query.
            if action_panel.is_none()
                && let [root] = stack.as_slice()
                && let Some(item) = root.hotkey_item()
                && item.id.0.starts_with("catalog:")
                && item.stable_key == entry.stable_key
            {
                return Ok(Some(UiIntent::Activate {
                    session_id: *session_id,
                    frame_id: root.frame_id,
                    target_item_id: item.id.clone(),
                    action_id,
                }));
            }
            origin = origin_app.clone();
        } else if let Some((_, draft)) = &self.stashed_form {
            if !same_form(draft) {
                return Err(FINISH_FORM);
            }
            return self
                .show(origin, now, wall)
                .then_some(None)
                .ok_or("Show suppressed");
        }
        self.hide_after_action(now);
        if !self.show(origin, now, wall) {
            return Err("Show suppressed");
        }
        let (ticket, _) = self.active_root_query().ok_or("No root session")?;
        let item = self.catalog_item(id);
        let target_item_id = item.id.clone();
        if !self
            .ranked
            .iter()
            .any(|existing| existing.id == target_item_id)
        {
            self.ranked.push(item);
            self.render_ranked(false);
        }
        if let OverlayState::Visible { pending_command, stack, .. } = &mut self.overlay
            && let Some(ViewFrame { kind: FrameKind::RootSearch { rendered_items, .. }, .. }) = stack.last()
            && !rendered_items.iter().any(|row| row.id == target_item_id)
        {
            *pending_command = Some((ticket.frame, id, action_id.clone()));
        }
        Ok(Some(UiIntent::Activate {
            session_id: ticket.session,
            frame_id: ticket.frame,
            target_item_id,
            action_id,
        }))
    }

    /// Apply the same exclusions when comparing a background scan and
    /// installing the resulting catalog.
    pub fn filter_app_entries(search: &cast_config::SearchConfig, new_entries: &mut Vec<CatalogEntry>) {
        // A disabled standalone command must not remain reachable from
        // its parent's action panel (or through a secondary hotkey).
        let mut hidden = HashMap::<String, HashSet<String>>::new();
        new_entries.retain(|entry| {
            let Some(app) = entry.payload.get("app_id") else { return true };
            if search.excluded_apps.contains(app)
                || search.disabled_commands.contains(StableCommandKey::new("builtin.apps", app).as_str())
            {
                return false;
            }
            if let Some(verb) = entry.payload.get("app_command")
                && search.disabled_commands.contains(entry.stable_key.as_str())
            {
                hidden.entry(app.clone()).or_default().insert(verb.clone());
                return false;
            }
            true
        });
        for entry in new_entries {
            if let Some(actions) = entry.payload.get("app_id").and_then(|id| hidden.get(id)) {
                entry.actions.retain(|a| !actions.contains(&a.id.0));
            }
        }
    }

    /// Replaces all cached catalog entries belonging to `plugin_id` (`I11` enforced).
    pub fn set_plugin_entries(
        &mut self,
        plugin_id: &PluginId,
        mut new_entries: Vec<CatalogEntry>,
        wall_now: SimWallTime,
    ) -> Result<(), String> {
        if !self.plugins.is_active(plugin_id) {
            return Err(format!("inactive provider {}", plugin_id.as_str()));
        }
        if plugin_id.as_str() == "builtin.apps" {
            Self::filter_app_entries(&self.config.search, &mut new_entries);
        }
        if plugin_id.as_str() == "builtin.system" && !self.config.search.disabled_commands.is_empty() {
            // Related controls reuse their target command's ID. Disabling a
            // command also removes that route from other controls' menus.
            for entry in &mut new_entries {
                entry.actions.retain(|a| {
                    matches!(a.id.0.as_str(), "open" | "run")
                        || !self.config.search.disabled_commands.contains(
                            StableCommandKey::new("builtin.system", &a.id.0).as_str()
                        )
                });
            }
        }
        let mut keys = HashSet::new();
        for entry in &new_entries {
            if &entry.plugin_id != plugin_id
                || entry.stable_key.plugin_id() != Some(plugin_id.as_str())
                || entry.stable_key.command_id().is_none_or(str::is_empty)
                || !keys.insert(&entry.stable_key)
                || self
                    .inline_results
                    .values()
                    .any(|(_, r)| r.item.stable_key == entry.stable_key)
            {
                return Err(format!(
                    "invalid or duplicate key {}",
                    entry.stable_key.as_str()
                ));
            }
        }
        self.entries.retain(|id, e| {
            if &e.plugin_id != plugin_id {
                return true;
            }
            self.titles.remove(id);
            false
        });
        self.by_key
            .retain(|key, _| key.plugin_id() != Some(plugin_id.as_str()));
        let mut ids = Vec::with_capacity(new_entries.len());
        for entry in new_entries {
            if self
                .config
                .search
                .disabled_commands
                .contains(entry.stable_key.as_str())
            {
                continue;
            }
            let key = entry.stable_key.clone();
            let title = scope::fold(&entry.title);
            let id = self.entries.insert(entry);
            ids.push(id);
            self.titles.insert(id, title);
            self.by_key.insert(key, id);
        }
        self.index_provider(plugin_id, ids);
        if let OverlayState::Visible {
            confirmation,
            action_panel,
            ..
        } = &mut self.overlay
        {
            *confirmation = None;
            *action_panel = None;
        }
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
        Ok(())
    }

    /// A pushed view can change provider state (for example, clear `ans`)
    /// without editing the root query. Retire its old answers on return.
    pub fn clear_inline_results(&mut self) {
        if !self.inline_results.is_empty() && self.active_root_query().is_some() {
            self.inline_results.clear();
            self.render_ranked(false);
        }
    }

    /// Merge provider results once, without scoring the catalog a second time.
    pub fn set_inline_results(
        &mut self,
        ticket: QueryTicket,
        results: impl IntoIterator<Item = (PluginId, Option<InlineProviderResult>)>,
    ) -> bool {
        // A panel or confirmation is bound to the rows the user saw. Do
        // not change their ordering or replace an action underneath it.
        if self.root_results_query(ticket).is_none() {
            return false;
        }
        let mut changed = false;
        for (id, result) in results {
            if !self.plugins.is_active(&id) {
                continue;
            }
            if let Some(mut r) = result {
                let key = &r.item.stable_key;
                if r.plugin_id != id
                    || key.plugin_id() != Some(id.as_str())
                    || key.command_id().is_none_or(str::is_empty)
                    || self.by_key.contains_key(key)
                {
                    continue;
                }
                r.item.id = ItemId(format!("inline:{}:{}", self.next_view_gen, key.as_str()));
                self.inline_results.insert(id, (ticket.generation, r));
                changed = true;
            } else {
                changed |= self.inline_results.remove(&id).is_some();
            }
        }
        if changed {
            self.render_ranked(false);
        }
        debug_assert!(self.assert_invariants().is_ok());
        changed
    }

    fn root_results_query(&self, ticket: QueryTicket) -> Option<&str> {
        if !matches!(
            &self.overlay,
            OverlayState::Visible {
                action_panel: None,
                confirmation: None,
                ..
            }
        ) {
            return None;
        }
        let (active, query) = self.active_root_query()?;
        (active == ticket && self.scope(query).is_none()).then_some(query)
    }

    pub fn is_scoped_root_query(&self) -> bool {
        self.active_root_query()
            .is_some_and(|(_, q)| self.scope(q).is_some())
    }

    /// Merge bounded root-level file search or path browsing rows without polluting the catalog or frecency.
    pub fn set_root_file_results(&mut self, ticket: QueryTicket, rows: Vec<CatalogEntry>) -> bool {
        self.set_root_rows(ticket, rows, false)
    }

    pub fn set_root_calendar(&mut self, ticket: QueryTicket, rows: Vec<CatalogEntry>) -> bool {
        self.set_root_rows(ticket, rows, true)
    }

    pub fn clear_root_calendar(&mut self) {
        if !self.root_calendar.is_empty() {
            Self::purge_rows(&mut self.root_calendar);
            self.render_ranked(false);
        }
    }

    pub fn has_root_calendar(&self) -> bool {
        !self.root_calendar.is_empty()
    }

    fn set_root_rows(
        &mut self,
        ticket: QueryTicket,
        rows: Vec<CatalogEntry>,
        calendar: bool,
    ) -> bool {
        let Some(query) = self.root_results_query(ticket) else {
            return false;
        };
        let mut next = Vec::new();
        for row in rows
            .into_iter()
            .take(if calendar && query.trim().is_empty() {
                1
            } else {
                50
            })
        {
            if calendar != (row.plugin_id.as_str() == "builtin.calendar") {
                continue;
            }
            let enabled = match row.plugin_id.as_str() {
                "builtin.calendar" => {
                    !is_path_query(query.trim())
                        && row.stable_key.as_str() == "builtin.calendar:search"
                        && row.actions.first().is_some_and(|a| {
                            a.id.0 == "join"
                                || (!query.trim().is_empty()
                                    && matches!(a.id.0.as_str(), "open" | "detail" | "copy"))
                        })
                }
                "builtin.files" => self.config.search.include_files,
                "builtin.contacts" => {
                    self.config.search.include_contacts && !is_path_query(query.trim())
                }
                _ => false,
            };
            if !enabled
                || !self.plugins.is_active(&row.plugin_id)
                || self
                    .config
                    .search
                    .disabled_commands
                    .contains(row.stable_key.as_str())
                || row.stable_key.plugin_id() != Some(row.plugin_id.as_str())
                || row.actions.is_empty()
                || row.actions[0].destructive
                || row
                    .payload
                    .get("needs_confirmation")
                    .is_some_and(|v| v == "true")
            {
                continue;
            }
            let tag_text = match &row.icon {
                _ if calendar && row.actions[0].id.0 == "join" => "Join Meeting",
                _ if calendar => "Event",
                _ if row.plugin_id.as_str() == "builtin.contacts" => "Contact",
                cast_protocol::IconSpec::FilePath { is_dir: true, .. } => "Folder",
                _ => "File",
            };
            let item = ListItem {
                id: if calendar {
                    ItemId(format!(
                        "root_calendar:{}:{}",
                        self.next_view_gen,
                        next.len()
                    ))
                } else {
                    ItemId(format!("root_file:{}:{}", ticket.generation.0, next.len()))
                },
                stable_key: row.stable_key,
                title: row.title,
                subtitle: row.subtitle,
                icon: row.icon,
                accessories: vec![cast_protocol::Accessory {
                    text: tag_text.into(),
                    tag: false,
                }],
                actions: row.actions,
            };
            next.push(RootFileRow {
                item,
                plugin_id: row.plugin_id,
                payload: row.payload,
            });
        }
        let target = if calendar {
            &mut self.root_calendar
        } else {
            &mut self.root_file_results
        };
        if next.is_empty() && target.is_empty() {
            return false;
        }
        Self::purge_rows(target);
        *target = next;
        self.render_ranked(true);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    pub fn active_root_query(&self) -> Option<(QueryTicket, &str)> {
        if !matches!(&self.overlay, OverlayState::Visible { stack, .. } if stack.len() == 1) {
            return None;
        }
        self.root_query()
    }

    fn root_query(&self) -> Option<(QueryTicket, &str)> {
        if let OverlayState::Visible {
            session_id, stack, ..
        } = &self.overlay
        {
            if let Some(ViewFrame {
                frame_id,
                query_gen,
                kind: FrameKind::RootSearch { query, .. },
                ..
            }) = stack.first()
            {
                return Some((
                    QueryTicket {
                        session: *session_id,
                        frame: *frame_id,
                        generation: *query_gen,
                        epoch: self.lock_epoch,
                    },
                    query,
                ));
            }
        }
        None
    }

    pub(super) fn record_usage(
        &mut self,
        key: &StableCommandKey,
        wall_now: SimWallTime,
    ) -> FrecencyRecord {
        let decayed = self
            .frecency
            .get(key)
            .map(|r| decay_frecency(r, wall_now))
            .unwrap_or(0.0);
        let rec = FrecencyRecord {
            score: decayed + 1.0,
            last_used_epoch_secs: wall_now.epoch_secs(),
        };
        self.frecency.insert(key.clone(), rec.clone());
        rec
    }

    pub(super) fn recompute_root_items(&mut self, wall_now: SimWallTime) {
        self.last_wall_now = wall_now;
        let query = match &self.overlay {
            OverlayState::Visible { stack, .. } => match stack.first() {
                Some(ViewFrame {
                    kind: FrameKind::RootSearch { query, .. },
                    ..
                }) => query.clone(),
                _ => return,
            },
            OverlayState::Hidden { .. } => return,
        };

        let mut items: Vec<ListItem> = Vec::new();

        // 2. Indexed root catalog ranked deterministically (I3)
        let scope = self.scope(&query);
        let trimmed = query.trim();
        let text = scope.as_ref().map_or(trimmed, |(_, rest)| *rest);
        let q_lower = scope::fold(text);
        let terms: Vec<_> = q_lower.split_whitespace().take(33).collect();
        let match_category = text.chars().nth(1).is_some();
        let mut scored = Vec::new();
        // During search, pins only break ties between comparable app verbs.
        let favorites = self.favorite_ranks("");
        let suggestion_ranks = if scope.is_none() && q_lower.is_empty() {
            self.suggestion_ranks(&query, &favorites, wall_now)
        } else {
            HashMap::new()
        };
        let next_suggestions: HashSet<StableCommandKey> =
            suggestion_ranks.keys().cloned().collect();

        for (id, picker) in self
            .search_index
            .candidates(scope.map(|(id, _)| id), &q_lower)
        {
            let entry = &self.entries[id];
            let verb = self.search_index.app_verb(id);
            let pinned_verb = verb.is_some() && favorites.contains_key(&entry.stable_key);
            if verb.is_some() && q_lower.is_empty() && !pinned_verb {
                continue;
            }
            let exact_app = !q_lower.is_empty()
                && verb.is_none()
                && entry.plugin_id.as_str() == "builtin.apps"
                && self.titles[id] == q_lower;
            let alias_match = self
                .config
                .aliases
                .get(entry.stable_key.as_str())
                .is_some_and(|a| !q_lower.is_empty() && scope::equals(a, &q_lower));

            let literal = picker && scope::literal(entry, &q_lower);
            let fuzzy = if alias_match {
                Some(10_000)
            } else if literal || (picker && scope.is_none()) {
                Some(1)
            } else if picker {
                scope::score(&q_lower, &terms, &self.titles[id], entry)
            } else if q_lower.is_empty() {
                Some(0)
            } else if let Some(text) = verb {
                scope::app_verb_score(&q_lower, &terms, text)
            } else if exact_app {
                Some(100)
            } else if self.config.search.sensitivity == "high" {
                // Strict matching keeps exact aliases, scoped pickers and empty search intact.
                if self.titles[id].contains(&q_lower) {
                    Some(100)
                } else {
                    entry
                        .keywords
                        .iter()
                        .any(|k| scope::contains(k, &q_lower))
                        .then_some(95)
                }
            } else {
                let title_score = fuzzy_lower(&q_lower, &entry.title);
                let kw_score = entry
                    .keywords
                    .iter()
                    .filter_map(|k| fuzzy_lower(&q_lower, k))
                    .max();
                title_score.max(kw_score.map(|score| score - 5)).or_else(|| {
                    if !match_category {
                        return None;
                    }
                    let category = scope::word_prefix(&entry.category, &q_lower);
                    let broad = self.config.search.sensitivity == "low"
                        && (scope::contains(&entry.category, &q_lower)
                            || entry.subtitle.as_ref().is_some_and(|s| scope::contains(s, &q_lower)));
                    (category || broad).then_some(-100)
                })
            };

            let Some(fuzzy_pts) = fuzzy else { continue };
            let title_lower = &self.titles[id];
            let prefix_match =
                verb.is_none() && !q_lower.is_empty() && title_lower.starts_with(&q_lower);
            let frecency_pts = self
                .frecency
                .get(&entry.stable_key)
                .map(|r| (decay_frecency(r, wall_now) * 1000.0) as i64)
                .unwrap_or(0);
            let priority = entry
                .priority
                .saturating_add(self.plugins.priority_of(&entry.plugin_id));

            let descending = std::cmp::Reverse((
                alias_match,
                literal,
                exact_app,
                verb.is_some() && title_lower == &q_lower,
                prefix_match,
                fuzzy_pts,
                pinned_verb,
                frecency_pts,
                priority,
            ));
            let (tier, rank) = if trimmed.is_empty()
                && let Some(&fav_rank) = favorites.get(&entry.stable_key)
            {
                (0u8, fav_rank)
            } else if let Some(&sug_rank) = suggestion_ranks.get(&entry.stable_key) {
                (1u8, sug_rank)
            } else {
                (2u8, usize::MAX)
            };
            scored.push((
                ((tier, rank), descending, title_lower, &entry.stable_key),
                id,
            ));
        }

        // Canonical total ordering (I3)
        const MAX_EMPTY_ROOT_ITEMS: usize = 500;
        let limit = if scope.is_none() && q_lower.is_empty() {
            MAX_EMPTY_ROOT_ITEMS
        } else {
            self.config.search.max_results
        };
        if scored.len() > limit {
            scored.select_nth_unstable_by_key(limit, |row| row.0);
            scored.truncate(limit);
        }
        scored.sort_unstable_by_key(|row| row.0);
        for (_, id) in scored {
            items.push(self.catalog_item(id));
        }

        self.root_suggestions = next_suggestions;
        self.ranked = items;
        self.render_ranked(false);
    }

    pub(super) fn catalog_item(&self, id: EntryId) -> ListItem {
        let entry = &self.entries[id];
        ListItem {
            id: ItemId(format!("catalog:{}", id.data().as_ffi())),
            stable_key: entry.stable_key.clone(),
            title: entry.title.clone(),
            subtitle: entry.subtitle.clone(),
            icon: entry.icon.clone(),
            accessories: vec![cast_protocol::Accessory {
                text: entry.category.clone(),
                tag: false,
            }],
            actions: entry.actions.clone(),
        }
    }

    fn render_ranked(&mut self, preserve_view_gen_on_tail_append: bool) {
        let Some((ticket, query)) = self.root_query() else {
            return;
        };
        let q_trim = query.trim();
        let scoped = self.scope(query).is_some();
        let path_mode = !scoped && is_path_query(q_trim);
        let file_items = self
            .root_file_results
            .iter()
            .filter(|_| !scoped)
            .map(|r| r.item.clone());
        let mut items: Vec<_> = if path_mode {
            file_items
                .chain(self.inline_results.values().map(|(_, r)| r.item.clone()))
                .chain(self.ranked.iter().cloned())
                .collect()
        } else {
            self.inline_results
                .values()
                .filter(|_| !scoped)
                .map(|(_, r)| r.item.clone())
                .chain(self.ranked.iter().cloned())
                .chain(file_items)
                .collect()
        };
        // Filter before selection so Enter cannot activate an invisible command.
        if q_trim.is_empty()
            && self.plugins.is_active(&PluginId::new("builtin.themes"))
            && let Some(plugin) = self.config.plugin_overrides.get("builtin.themes")
            && plugin
                .preferences
                .get("window-mode")
                .is_some_and(|v| v == "compact")
        {
            if plugin
                .preferences
                .get("compact-favorites")
                .is_some_and(|v| v == "on")
            {
                let favorites = self.favorite_ranks(query);
                items.retain(|i| {
                    i.id.0.starts_with("catalog:") && favorites.contains_key(&i.stable_key)
                });
            } else {
                items.clear();
            }
        }
        if !scoped && !path_mode && !self.root_calendar.is_empty() {
            let at = if q_trim.is_empty() {
                0
            } else {
                items.len().min(3)
            };
            items.splice(
                at..at,
                self.root_calendar.iter().map(|row| row.item.clone()),
            );
        }
        // 3. Multi-Fallback commands: show ALL configured fallback_commands in configured order
        //    whenever query is non-empty (at the bottom of root search, or as the primary section
        //    when no local/inline matches exist).
        if !scoped && !path_mode && !q_trim.is_empty() {
            let mut seen_fallback: HashSet<&str> = HashSet::new();
            for (fb_idx, fb_key) in self.config.search.fallback_commands.iter().enumerate() {
                if !seen_fallback.insert(fb_key.as_str()) {
                    continue;
                }
                let Some(&entry_id) = self.by_key.get(&StableCommandKey(fb_key.clone())) else {
                    continue;
                };
                let Some(entry) = self
                    .entries
                    .get(entry_id)
                    .filter(|e| self.plugins.is_active(&e.plugin_id))
                else {
                    continue;
                };
                items.push(ListItem {
                    id: ItemId(format!(
                        "fallback:{}:{}:{}",
                        ticket.generation.0,
                        fb_idx,
                        entry_id.data().as_ffi()
                    )),
                    stable_key: entry.stable_key.clone(),
                    title: format!("{} \"{}\"", entry.title, q_trim),
                    subtitle: Some("Fallback Command".into()),
                    icon: entry.icon.clone(),
                    accessories: vec![cast_protocol::Accessory {
                        text: "Fallback".into(),
                        tag: true,
                    }],
                    actions: entry.actions.clone(),
                });
            }
        }

        if let OverlayState::Visible { stack, .. } = &mut self.overlay {
            if let Some(frame) = stack.first_mut() {
                let new_len = items.len();
                let new_sel = if new_len == 0 {
                    None
                } else {
                    let old = frame.selected_index.unwrap_or(0);
                    let preserved = if old > 0
                        && let FrameKind::RootSearch { rendered_items, .. } = &frame.kind
                    {
                        rendered_items
                            .get(old)
                            .and_then(|row| items.iter().position(|i| i.id == row.id))
                    } else {
                        None
                    };
                    Some(preserved.unwrap_or(old).min(new_len - 1))
                };
                // Preserve view_gen on pure tail-append where the selected item and prefix up to it
                // are unchanged, so fast Enter activations are not dropped when async file results
                // arrive before fallback commands.
                let selected_stable = preserve_view_gen_on_tail_append
                    && match (&frame.kind, frame.selected_index, new_sel) {
                        (
                            FrameKind::RootSearch { rendered_items, .. },
                            Some(old_i),
                            Some(new_i),
                        ) if old_i == new_i => {
                            rendered_items.get(old_i).map(|i| &i.id)
                                == items.get(new_i).map(|i| &i.id)
                                && rendered_items.len() <= items.len()
                                && rendered_items
                                    .iter()
                                    .take(old_i + 1)
                                    .zip(&items)
                                    .all(|(a, b)| a.id == b.id)
                        }
                        _ => false,
                    };
                if !selected_stable {
                    self.next_view_gen += 1;
                    frame.view_gen = ViewGen(self.next_view_gen);
                }
                if let FrameKind::RootSearch { rendered_items, .. } = &mut frame.kind {
                    *rendered_items = items;
                }
                frame.selected_index = new_sel;
            }
        }
    }
}

pub fn decay_frecency(record: &FrecencyRecord, wall_now: SimWallTime) -> f64 {
    let dt_secs = (wall_now.epoch_secs() - record.last_used_epoch_secs).max(0) as f64;
    record.score * 0.5_f64.powf(dt_secs / (7.0 * 86400.0))
}

/// Deterministic subsequence fuzzy scorer with word-boundary & consecutive match bonuses (`I3`).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i64> {
    if query.is_ascii() && !query.bytes().any(|b| b.is_ascii_uppercase()) {
        fuzzy_lower(query, candidate)
    } else {
        fuzzy_lower(&scope::fold(query), candidate)
    }
}

fn fuzzy_lower(query: &str, candidate: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    if candidate.is_ascii() {
        // A non-ASCII query byte cannot match an ASCII candidate. Byte
        // offsets here are character offsets, including the length penalty.
        if query.len() > candidate.len() {
            return None;
        }
        return subsequence(
            query.bytes().map(char::from),
            candidate
                .bytes()
                .map(|b| (char::from(b.to_ascii_lowercase()), char::from(b))),
            || candidate.len(),
        );
    }
    subsequence(
        query.chars(),
        candidate
            .chars()
            .flat_map(|c| scope::fold_char(c).map(move |lower| (lower, c))),
        || candidate.chars().count(),
    )
}

fn subsequence(
    mut query: impl Iterator<Item = char>,
    candidate: impl Iterator<Item = (char, char)>,
    length: impl FnOnce() -> usize,
) -> Option<i64> {
    let mut next = query.next();
    let mut prev = '\0';
    let mut score: i64 = 0;
    let mut prev_match: Option<usize> = None;

    for (ci, (lower, ch)) in candidate.enumerate() {
        if Some(lower) == next {
            score += 10;
            if ci == 0 {
                score += 25;
            } else if prev_match == Some(ci - 1) {
                score += 15;
            } else if matches!(prev, ' ' | '-' | '_' | '.')
                || (prev.is_lowercase() && ch.is_uppercase())
            {
                score += 20;
            }
            if let Some(pm) = prev_match {
                score -= (ci - pm - 1) as i64;
            }
            prev_match = Some(ci);
            next = query.next();
            if next.is_none() {
                return Some(score - (length() as i64 / 4));
            }
        }
        prev = ch;
    }
    None
}
