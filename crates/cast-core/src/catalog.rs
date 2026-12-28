//! Scoped catalog identity, query tickets, ranking and inline result merging.
use super::*;

impl LauncherState {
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
    /// The caller submits the returned intent through normal activation so picker
    /// navigation, confirmations and action payloads follow the same path as Enter.
    pub fn focus_command(
        &mut self,
        key: &StableCommandKey,
        mut origin: Option<FrontmostApp>,
        now: SimInstant,
        wall: SimWallTime,
    ) -> Result<UiIntent, &'static str> {
        let id = *self.by_key.get(key).ok_or("Command not found")?;
        let entry = &self.entries[id];
        if !self.plugins.is_active(&entry.plugin_id) || self.session_locked {
            return Err("Command unavailable");
        }
        let action_id = entry.actions.first().ok_or("No primary action")?.id.clone();
        if let OverlayState::Visible {
            origin_app, confirmation, ..
        } = &self.overlay {
            if confirmation.is_some() {
                return Err("Finish the current confirmation first");
            }
            origin = origin_app.clone();
            self.hide(false, now);
        }
        self.clear_stashed_form();
        if !self.show(origin, now, wall) {
            return Err("Show suppressed");
        }
        let (ticket, _) = self.active_root_query().ok_or("No root session")?;
        let item = self.catalog_item(id);
        let target_item_id = item.id.clone();
        if !self.ranked.iter().any(|existing| existing.id == target_item_id) {
            self.ranked.push(item);
            self.render_ranked(false);
        }
        Ok(UiIntent::Activate {
            session_id: ticket.session,
            frame_id: ticket.frame,
            target_item_id,
            action_id,
        })
    }

    /// Replaces all cached catalog entries belonging to `plugin_id` (`I11` enforced).
    pub fn set_plugin_entries(
        &mut self,
        plugin_id: &PluginId,
        new_entries: Vec<CatalogEntry>,
        wall_now: SimWallTime,
    ) -> Result<(), String> {
        if !self.plugins.is_active(plugin_id) {
            return Err(format!("inactive provider {}", plugin_id.as_str()));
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
            let key = entry.stable_key.clone();
            let title = entry.title.to_ascii_lowercase();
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

    /// Merge provider results once, without scoring the catalog a second time.
    pub fn set_inline_results(
        &mut self,
        ticket: QueryTicket,
        results: impl IntoIterator<Item = (PluginId, Option<InlineProviderResult>)>,
    ) {
        if self.active_root_query().map(|(t, _)| t) != Some(ticket) {
            return;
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
    }

    pub fn is_scoped_root_query(&self) -> bool {
        self.active_root_query()
            .is_some_and(|(_, q)| self.scope(q).is_some())
    }

    /// Merge bounded root-level file search or path browsing rows without polluting the catalog or frecency.
    pub fn set_root_file_results(
        &mut self,
        ticket: QueryTicket,
        rows: Vec<CatalogEntry>,
    ) -> bool {
        if !matches!(
            &self.overlay,
            OverlayState::Visible {
                action_panel: None,
                confirmation: None,
                ..
            }
        ) {
            return false;
        }
        let Some((active, query)) = self.active_root_query() else {
            return false;
        };
        if active != ticket || self.scope(query).is_some() {
            return false;
        }
        let files_plugin = PluginId::new("builtin.files");
        if !self.plugins.is_active(&files_plugin) {
            return false;
        }
        let mut next = Vec::new();
        for row in rows.into_iter().take(50) {
            if row.plugin_id != files_plugin
                || row.stable_key.plugin_id() != Some(files_plugin.as_str())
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
                cast_protocol::IconSpec::FilePath { is_dir: true, .. } => "Folder",
                _ => "File",
            };
            let item = ListItem {
                id: ItemId(format!("root_file:{}:{}", ticket.generation.0, next.len())),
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
        if next.is_empty() && self.root_file_results.is_empty() {
            return false;
        }
        self.purge_root_files();
        self.root_file_results = next;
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
        let q_lower = scope
            .as_ref()
            .map_or(query.trim(), |(_, rest)| *rest)
            .to_ascii_lowercase();
        let terms: Vec<_> = scope
            .into_iter()
            .flat_map(|_| q_lower.split_whitespace())
            .take(33)
            .collect();
        let mut scored = Vec::new();
        let favorites = self.favorite_ranks(&query);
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
            let alias_match = self
                .config
                .aliases
                .get(entry.stable_key.as_str())
                .is_some_and(|a| !q_lower.is_empty() && a.eq_ignore_ascii_case(&q_lower));

            let literal = picker && scope::literal(entry, &q_lower);
            let fuzzy = if alias_match {
                Some(10_000)
            } else if literal || (picker && scope.is_none()) {
                Some(1)
            } else if picker {
                scope::score(&q_lower, &terms, &self.titles[id], entry)
            } else if q_lower.is_empty() {
                Some(0)
            } else {
                let title_score = fuzzy_score(&q_lower, &entry.title);
                let kw_score = entry
                    .keywords
                    .iter()
                    .filter_map(|k| fuzzy_score(&q_lower, k))
                    .max();
                let title_or_kw = match (title_score, kw_score) {
                    (Some(a), Some(b)) => Some(a.max(b - 5)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b - 5),
                    (None, None) => None,
                };
                title_or_kw.or_else(|| {
                    (q_lower.chars().count() >= 2)
                        .then(|| {
                            let cat = entry.category.to_ascii_lowercase();
                            (cat.starts_with(&q_lower)
                                || cat.split_whitespace().any(|w| w.starts_with(&q_lower)))
                                .then_some(-100i64)
                        })
                        .flatten()
                })
            };

            let Some(fuzzy_pts) = fuzzy else { continue };
            let title_lower = &self.titles[id];
            let prefix_match = !q_lower.is_empty() && title_lower.starts_with(&q_lower);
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
                prefix_match,
                fuzzy_pts,
                frecency_pts,
                priority,
            ));
            let (tier, rank) = if let Some(&fav_rank) = favorites.get(&entry.stable_key) {
                (0u8, fav_rank)
            } else if let Some(&sug_rank) = suggestion_ranks.get(&entry.stable_key) {
                (1u8, sug_rank)
            } else {
                (2u8, usize::MAX)
            };
            scored.push((((tier, rank), descending, title_lower, &entry.stable_key), id));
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

    fn catalog_item(&self, id: EntryId) -> ListItem {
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
                .chain(
                    self.inline_results
                        .values()
                        .map(|(_, r)| r.item.clone()),
                )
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
                    Some(frame.selected_index.unwrap_or(0).min(new_len - 1))
                };
                // Preserve view_gen on pure tail-append where the selected item and prefix up to it
                // are unchanged, so fast Enter activations are not dropped when async file results
                // arrive before fallback commands.
                let selected_stable = preserve_view_gen_on_tail_append
                    && match (&frame.kind, frame.selected_index, new_sel) {
                        (FrameKind::RootSearch { rendered_items, .. }, Some(old_i), Some(new_i))
                            if old_i == new_i =>
                        {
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
pub fn fuzzy_score(query_lower: &str, candidate: &str) -> Option<i64> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let mut query = query_lower.chars();
    let mut next = query.next();
    let mut prev = '\0';
    let mut score: i64 = 0;
    let mut prev_match: Option<usize> = None;

    for (ci, ch) in candidate.chars().enumerate() {
        if Some(ch.to_ascii_lowercase()) == next {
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
                return Some(score - (candidate.chars().count() as i64 / 4));
            }
        }
        prev = ch;
    }
    None
}
