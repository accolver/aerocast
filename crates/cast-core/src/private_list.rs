//! Session-only plugin rows never participate in indexing, inline providers or frecency.
use super::*;
use cast_protocol::{DetailPane, FilterOption, ListFilter};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardFilter {
    All,
    Images,
    Text,
    Links,
    Pinned,
}

impl ClipboardFilter {
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        match id {
            "all" => Some(Self::All),
            "images" => Some(Self::Images),
            "text" => Some(Self::Text),
            "links" => Some(Self::Links),
            "pinned" => Some(Self::Pinned),
            _ => None,
        }
    }

    pub(crate) fn as_id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Images => "images",
            Self::Text => "text",
            Self::Links => "links",
            Self::Pinned => "pinned",
        }
    }

    pub(crate) fn next(self) -> Self {
        match self {
            Self::All => Self::Images,
            Self::Images => Self::Text,
            Self::Text => Self::Links,
            Self::Links => Self::Pinned,
            Self::Pinned => Self::All,
        }
    }

    pub(crate) fn to_model(self) -> ListFilter {
        ListFilter {
            options: vec![
                FilterOption { id: "all".into(), label: "All Types".into() },
                FilterOption { id: "images".into(), label: "Images Only".into() },
                FilterOption { id: "text".into(), label: "Text Only".into() },
                FilterOption { id: "links".into(), label: "Links".into() },
                FilterOption { id: "pinned".into(), label: "Pinned".into() },
            ],
            selected: self.as_id().into(),
        }
    }
}

fn is_http_url(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    host.contains('.') && host.split('.').all(|label| !label.is_empty())
}

#[derive(Debug, Clone)]
pub struct PrivateRow {
    pub group: Option<String>,
    pub image_request: Option<std::sync::Arc<()>>,
    pub image_detail: Option<(Zeroizing<String>, usize)>,
    pub image_bytes: Option<usize>,
    pub characters: usize,
    pub words: usize,
    pub pinned: bool,
    /// Checkbox state for multi-select lists; `None` renders a normal row.
    pub checked: Option<bool>,
    pub item: ListItem,
    pub preview: Zeroizing<String>,
}

impl Drop for PrivateRow {
    fn drop(&mut self) {
        self.item.title.zeroize();
        self.item.subtitle.zeroize();
        self.group.zeroize();
        for accessory in &mut self.item.accessories {
            accessory.text.zeroize();
        }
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
                    zeroize_icon(&mut item.icon);
                    for accessory in &mut item.accessories {
                        accessory.text.zeroize();
                    }
                }
            }
            FrameKind::List {
                query,
                sections,
                detail_pane,
                ..
            } => {
                query.zeroize();
                for section in sections.iter_mut() {
                    section.title.zeroize();
                }
                for item in sections.iter_mut().flat_map(|s| &mut s.items) {
                    item.title.zeroize();
                    item.subtitle.zeroize();
                    zeroize_icon(&mut item.icon);
                    for accessory in &mut item.accessories {
                        accessory.text.zeroize();
                    }
                }
                if let Some(pane) = detail_pane {
                    pane.markdown.zeroize();
                    for entry in &mut pane.metadata {
                        entry.value.zeroize();
                    }
                }
            }
            FrameKind::Grid {
                query,
                all_sections,
                sections,
                payloads,
                ..
            } => {
                query.zeroize();
                for item in all_sections
                    .iter_mut()
                    .chain(sections.iter_mut())
                    .flat_map(|s| &mut s.items)
                {
                    item.title.zeroize();
                    item.subtitle.zeroize();
                    zeroize_icon(&mut item.icon);
                }
                for val in payloads.values_mut().flat_map(|m| m.values_mut()) {
                    val.zeroize();
                }
            }
            FrameKind::Detail {
                markdown,
                metadata,
                payload,
                ..
            } => {
                markdown.zeroize();
                for entry in metadata {
                    entry.value.zeroize();
                }
                for val in payload.values_mut() {
                    val.zeroize();
                }
                payload.clear();
            }
            FrameKind::Form {
                title,
                fields,
                validation_errors,
                ..
            } => {
                title.zeroize();
                for field in fields {
                    field.value.zeroize();
                }
                for err in validation_errors.values_mut() {
                    err.zeroize();
                }
                validation_errors.clear();
            }
            _ => {}
        }
    }
}

impl ViewFrame {
    pub(super) fn list_filter(&self) -> Option<ListFilter> {
        self.filter.map(ClipboardFilter::to_model)
    }

    pub(super) fn private_sections(&self, items: &[ListItem]) -> Vec<ListSection> {
        let mut sections: Vec<ListSection> = Vec::new();
        let mut visible = items.iter().peekable();
        for row in self.private.iter().flatten() {
            // Filtering preserves storage order; walk both sequences once.
            if !visible.peek().is_some_and(|item| item.id == row.item.id) {
                continue;
            }
            let Some(item) = visible.next() else { break };
            if let Some(section) = sections.last_mut().filter(|s| s.title == row.group) {
                section.items.push(item.clone());
            } else {
                sections.push(ListSection {
                    title: row.group.clone(),
                    items: vec![item.clone()],
                });
            }
        }
        sections
    }

    /// Multi-select state when any private row carries a checkbox.
    pub(super) fn checklist(&self) -> Option<cast_protocol::Checklist> {
        let rows = self.private.as_ref()?;
        if !rows.iter().any(|r| r.checked.is_some()) {
            return None;
        }
        let FrameKind::RootSearch { rendered_items, .. } = &self.kind else {
            return None;
        };
        let mut list = cast_protocol::Checklist {
            selected: rows.iter().filter(|r| r.checked == Some(true)).count(),
            total: rows.iter().filter(|r| r.checked.is_some()).count(),
            ..Default::default()
        };
        for item in rendered_items {
            match rows.iter().find(|r| r.item.id == item.id).and_then(|r| r.checked) {
                Some(true) => list.checked.push(item.id.clone()),
                Some(false) => list.unchecked.push(item.id.clone()),
                None => {}
            }
        }
        Some(list)
    }

    pub(super) fn detail_pane(&self, recognize_types: bool) -> Option<DetailPane> {
        let FrameKind::RootSearch { rendered_items, .. } = &self.kind else {
            return None;
        };
        let item = rendered_items.get(self.selected_index?)?;
        let row = self
            .private
            .as_ref()?
            .iter()
            .find(|r| r.item.id == item.id)?;
        if self.owner_plugin.as_str() == "builtin.connections" {
            return Some(DetailPane {
                thumbnails: BTreeMap::new(),
                plain_text: true,
                markdown: sanitize_bidi_and_controls(&row.preview),
                metadata: vec![MetadataEntry { label: "Visibility".into(), value: "Private view only".into() }],
            });
        }
        let markdown = if let Some((detail, _)) = &row.image_detail {
            detail.to_string()
        } else if row.preview.starts_with("\0PNG ") {
            row.preview.to_string()
        } else {
            sanitize_bidi_and_controls(&row.preview)
        };
        let subtitle = item.subtitle.as_deref().unwrap_or_default();
        let (source, copied) = subtitle.rsplit_once(" · ").unwrap_or((subtitle, ""));
        let mut metadata = vec![MetadataEntry {
            label: "Source".into(),
            value: source.into(),
        }];
        if let Some(bytes) = row
            .image_detail
            .as_ref()
            .map(|(_, bytes)| *bytes)
            .or(row.image_bytes)
        {
            metadata.push(MetadataEntry {
                label: "Size".into(),
                value: format!("{} KB", bytes.div_ceil(1024)),
            });
        }
        if !copied.is_empty() {
            metadata.push(MetadataEntry {
                label: "Copied".into(),
                value: copied.into(),
            });
        }
        if !markdown.starts_with("\0PNG ") {
            metadata.push(MetadataEntry {
                label: "Length".into(),
                value: format!("{} characters · {} words", row.characters, row.words),
            });
        }
        let index = self.selected_index?;
        let nearby =
            &rendered_items[index.saturating_sub(16)..rendered_items.len().min(index + 17)];
        let mut visible = nearby.iter().peekable();
        let mut thumbnails = BTreeMap::new();
        for candidate in self.private.as_ref()? {
            let Some(next) = visible.peek() else { break };
            if next.id != candidate.item.id {
                continue;
            }
            visible.next();
            if candidate.preview.starts_with("\0PNG ")
                && let Some(jpeg) = candidate
                    .preview
                    .lines()
                    .nth(1)
                    .filter(|s| s.starts_with("J:"))
            {
                thumbnails.insert(candidate.item.id.0.clone(), jpeg.to_owned());
            }
        }
        Some(DetailPane {
            thumbnails,
            plain_text: !recognize_types && !markdown.starts_with("\0PNG "),
            markdown,
            metadata,
        })
    }
}

const MAX_CACHED_IMAGE_DETAILS: usize = 24;

impl LauncherState {
    /// Only the active image owns a strong request token. Moving away cancels
    /// in-flight work while retaining a bounded LRU cache of loaded previews
    /// within the active frame (dropped and zeroized on hide, pop, or lock).
    pub fn request_clipboard_image(&mut self) -> Option<([u8; 16], std::sync::Weak<()>)> {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return None;
        };
        let frame = stack.last_mut()?;
        let rows = frame.private.as_mut()?;
        let FrameKind::RootSearch { rendered_items, .. } = &frame.kind else {
            return None;
        };
        let selected = frame.selected_index.and_then(|i| rendered_items.get(i));
        let mut request = None;
        let mut hit_id = None;
        for row in rows {
            if !selected.is_some_and(|item| item.id == row.item.id) {
                row.image_request = None;
            } else if row.image_detail.is_some() {
                hit_id = Some(row.item.id.clone());
            } else if row.image_request.is_none() && row.preview.starts_with("\0PNG ") {
                let uid = u128::from_str_radix(&row.item.id.0, 16).ok()?.to_be_bytes();
                let token = std::sync::Arc::new(());
                request = Some((uid, std::sync::Arc::downgrade(&token)));
                row.image_request = Some(token);
            }
        }
        if let Some(id) = hit_id {
            frame.image_detail_lru.retain(|cached| cached != &id);
            frame.image_detail_lru.push(id);
        }
        request
    }

    pub fn apply_clipboard_image(
        &mut self,
        token: std::sync::Weak<()>,
        detail: (Zeroizing<String>, usize),
    ) {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return;
        };
        let Some(frame) = stack.last_mut() else {
            return;
        };
        let Some(rows) = frame.private.as_mut() else {
            return;
        };
        let Some(row) = rows.iter_mut().find(|r| {
            r.image_request
                .as_ref()
                .is_some_and(|t| std::sync::Arc::downgrade(t).ptr_eq(&token))
        }) else {
            return;
        };
        let id = row.item.id.clone();
        row.image_request = None;
        row.image_detail = Some(detail);
        frame.image_detail_lru.retain(|cached| cached != &id);
        frame.image_detail_lru.push(id);
        while frame.image_detail_lru.len() > MAX_CACHED_IMAGE_DETAILS {
            let evicted = frame.image_detail_lru.remove(0);
            if let Some(old) = rows.iter_mut().find(|r| r.item.id == evicted) {
                old.image_detail = None;
            }
        }
    }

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
            if owner.as_str() == "builtin.connections"
                && let FrameKind::RootSearch { query, .. } = &mut frame.kind
            {
                query.zeroize();
                frame.selected_index = None;
                frame.query_gen = allocate_query(&mut self.next_query_gen);
            }
            frame.private = Some(rows);
            frame.image_detail_lru.clear();
        } else {
            let filter = (owner.as_str() == "builtin.clipboard").then_some(ClipboardFilter::All);
            stack.push(ViewFrame {
                is_extension: false,
                search: None,
                private: Some(rows),
                image_detail_lru: Vec::new(),
                filter,
                frame_id: FrameId(self.next_frame_id),
                view_gen: ViewGen(0),
                query_gen: allocate_query(&mut self.next_query_gen),
                owner_plugin: owner,
                kind: FrameKind::RootSearch {
                    query: String::new(),
                    rendered_items: vec![],
                },
                selected_index: None,
                completed_dir_path: None,
            });
            self.next_frame_id += 1;
        }
        self.filter_private_list();
    }

    pub(super) fn set_list_filter(
        &mut self,
        session_id: SessionId,
        frame_id: FrameId,
        filter_id: &str,
    ) -> bool {
        let Some(next) = ClipboardFilter::from_id(filter_id) else {
            return false;
        };
        let OverlayState::Visible {
            session_id: active,
            stack,
            action_panel: None,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return false;
        };
        if *active != session_id {
            return false;
        }
        let Some(f) = stack.last_mut() else {
            return false;
        };
        if f.frame_id != frame_id || f.filter.is_none() || f.filter == Some(next) {
            return false;
        }
        f.filter = Some(next);
        self.filter_private_list()
    }

    pub(super) fn cycle_list_filter(&mut self, session_id: SessionId, frame_id: FrameId) -> bool {
        let OverlayState::Visible {
            session_id: active,
            stack,
            action_panel: None,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return false;
        };
        if *active != session_id {
            return false;
        }
        let Some(f) = stack.last_mut() else {
            return false;
        };
        let Some(current) = f.filter else {
            return false;
        };
        if f.frame_id != frame_id {
            return false;
        }
        f.filter = Some(current.next());
        self.filter_private_list()
    }

    pub(super) fn filter_private_list(&mut self) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(f) = stack.last_mut() else {
            return false;
        };
        let Some(rows) = &f.private else { return false };
        let active_filter = f.filter.unwrap_or(ClipboardFilter::All);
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
                let is_image = r.preview.starts_with("\0PNG ");
                let type_ok = match active_filter {
                    ClipboardFilter::All => true,
                    ClipboardFilter::Images => is_image,
                    ClipboardFilter::Text => !is_image,
                    ClipboardFilter::Links => !is_image && is_http_url(&r.preview),
                    ClipboardFilter::Pinned => r.pinned,
                };
                if !type_ok {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                if is_image {
                    let header_match = r
                        .preview
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim_start_matches('\0')
                        .to_lowercase()
                        .contains(needle.as_str());
                    let ocr_match = cast_platform::clipboard::ocr_text(&r.preview)
                        .is_some_and(|ocr| Zeroizing::new(ocr.to_lowercase()).contains(needle.as_str()));
                    let sub_match = r
                        .item
                        .subtitle
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(needle.as_str()));
                    header_match || ocr_match || sub_match
                } else {
                    Zeroizing::new(r.preview.to_lowercase()).contains(needle.as_str())
                        || r.item
                            .subtitle
                            .as_ref()
                            .is_some_and(|s| s.to_lowercase().contains(needle.as_str()))
                }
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
