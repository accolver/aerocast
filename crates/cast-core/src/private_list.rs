//! Session-only plugin rows never participate in indexing, inline providers or frecency.
use super::*;
use cast_protocol::DetailPane;

#[derive(Debug, Clone)]
pub struct PrivateRow {
    pub characters: usize,
    pub words: usize,
    pub item: ListItem,
    pub preview: Zeroizing<String>,
}

impl Drop for PrivateRow {
    fn drop(&mut self) {
        self.item.title.zeroize();
        self.item.subtitle.zeroize();
    }
}

impl Drop for ViewFrame {
    fn drop(&mut self) {
        match &mut self.kind {
            FrameKind::RootSearch {
                query,
                rendered_items,
            } if self.private.is_some() => {
                query.zeroize();
                for item in rendered_items {
                    item.title.zeroize();
                    item.subtitle.zeroize();
                }
            }
            FrameKind::Detail {
                markdown, metadata, ..
            } => {
                markdown.zeroize();
                for entry in metadata {
                    entry.value.zeroize();
                }
            }
            _ => {}
        }
    }
}

impl ViewFrame {
    pub(super) fn detail_pane(&self) -> Option<DetailPane> {
        let FrameKind::RootSearch { rendered_items, .. } = &self.kind else {
            return None;
        };
        let item = rendered_items.get(self.selected_index?)?;
        let row = self
            .private
            .as_ref()?
            .iter()
            .find(|r| r.item.id == item.id)?;
        let markdown = if row.preview.starts_with("\0PNG ") {
            row.preview.to_string()
        } else {
            sanitize_bidi_and_controls(&row.preview)
        };
        let mut metadata = vec![MetadataEntry {
            label: "Source".into(),
            value: item.subtitle.clone().unwrap_or_default(),
        }];
        if !markdown.starts_with("\0PNG ") {
            metadata.push(MetadataEntry {
                label: "Length".into(),
                value: format!("{} characters · {} words", row.characters, row.words),
            });
        }
        Some(DetailPane { markdown, metadata })
    }
}

impl LauncherState {
    pub fn private_detail(&self) -> bool {
        let OverlayState::Visible { stack, .. } = &self.overlay else {
            return false;
        };
        matches!(stack.as_slice(),[..,parent,top] if parent.private.is_some() && parent.owner_plugin==top.owner_plugin && matches!(top.kind,FrameKind::Detail{..}))
    }
    pub fn same_frame(&self, ticket: QueryTicket) -> bool {
        self.current_ticket().is_some_and(|now| {
            now.session == ticket.session && now.frame == ticket.frame && now.epoch == ticket.epoch
        })
    }
    pub fn private_owner(&self) -> Option<PluginId> {
        let OverlayState::Visible { stack, .. } = &self.overlay else {
            return None;
        };
        let frame = stack.last()?;
        frame.private.as_ref().map(|_| frame.owner_plugin.clone())
    }

    pub fn current_ticket(&self) -> Option<QueryTicket> {
        let OverlayState::Visible {
            stack, session_id, ..
        } = &self.overlay
        else {
            return None;
        };
        let f = stack.last()?;
        Some(QueryTicket {
            session: *session_id,
            frame: f.frame_id,
            generation: f.query_gen,
            epoch: self.lock_epoch,
        })
    }

    /// A committed mutation belongs to the original list, even if a detail or
    /// modal has since covered it. Never recreate a popped or replaced frame.
    pub fn reconcile_private_list(
        &mut self,
        ticket: QueryTicket,
        owner: &PluginId,
        rows: Vec<PrivateRow>,
    ) -> bool {
        if ticket.epoch != self.lock_epoch
            || !self.plugins.is_active(owner)
            || rows
                .iter()
                .any(|r| r.item.stable_key.plugin_id() != Some(owner.as_str()))
        {
            return false;
        }
        let OverlayState::Visible {
            session_id,
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        else {
            return false;
        };
        if *session_id != ticket.session {
            return false;
        }
        let Some(index) = stack.iter().position(|frame| {
            frame.frame_id == ticket.frame
                && &frame.owner_plugin == owner
                && frame.private.is_some()
        }) else {
            return false;
        };

        if let Some(mut panel) = action_panel.take() {
            panel.filter_query.zeroize();
        }
        *confirmation = None;
        // ViewFrame::drop wipes any full text above the list. Invalidate late
        // preview/copy completions as well, without changing the user's query.
        stack.truncate(index + 1);
        stack[index].query_gen = allocate_query(&mut self.next_query_gen);
        stack[index].private = Some(rows);
        self.filter_private_list()
    }

    pub fn show_private_list(&mut self, owner: PluginId, rows: Vec<PrivateRow>) {
        if !self.plugins.is_active(&owner)
            || rows
                .iter()
                .any(|r| r.item.stable_key.plugin_id() != Some(owner.as_str()))
        {
            return;
        }
        let OverlayState::Visible {
            stack,
            action_panel: None,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return;
        };
        if let Some(frame) = stack
            .last_mut()
            .filter(|f| f.private.is_some() && f.owner_plugin == owner)
        {
            frame.private = Some(rows);
        } else {
            stack.push(ViewFrame {
                search: None,
                private: Some(rows),
                frame_id: FrameId(self.next_frame_id),
                view_gen: ViewGen(0),
                query_gen: allocate_query(&mut self.next_query_gen),
                owner_plugin: owner,
                kind: FrameKind::RootSearch {
                    query: String::new(),
                    rendered_items: vec![],
                },
                selected_index: None,
            });
            self.next_frame_id += 1;
        }
        self.filter_private_list();
    }

    pub(super) fn filter_private_list(&mut self) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(f) = stack.last_mut() else {
            return false;
        };
        let Some(rows) = &f.private else { return false };
        let FrameKind::RootSearch {
            query,
            rendered_items,
        } = &mut f.kind
        else {
            return false;
        };
        let selected = f
            .selected_index
            .and_then(|i| rendered_items.get(i))
            .map(|row| row.id.clone());
        for item in rendered_items.iter_mut() {
            item.title.zeroize();
            item.subtitle.zeroize();
        }
        let needle = Zeroizing::new(query.trim().to_lowercase());
        *rendered_items = rows
            .iter()
            .filter(|r| {
                needle.is_empty()
                    || Zeroizing::new(r.preview.to_lowercase()).contains(needle.as_str())
                    || r.item
                        .subtitle
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(needle.as_str()))
            })
            .map(|r| r.item.clone())
            .collect();
        f.selected_index = selected
            .and_then(|id| rendered_items.iter().position(|r| r.id == id))
            .or_else(|| (!rendered_items.is_empty()).then_some(0));
        f.view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        true
    }
}
