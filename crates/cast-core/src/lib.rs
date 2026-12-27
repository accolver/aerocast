#![forbid(unsafe_code)]

//! Pure deterministic microkernel `LauncherState`, `PluginRegistry`, fuzzy+frecency ranker,
//! 3-tier query router, ViewStack/ActionPanel/Confirmation FSM, Quicklink URL/path sanitizer,
//! and Core Invariants `I1`–`I11`.

use cast_config::AeroCastConfig;
use cast_platform::{
    BackendCapabilities, ClipboardCapture, ClipboardSensitivity, FrontmostApp, SimInstant,
    SimWallTime,
};
use cast_plugin_api::{CatalogEntry, InlineProviderResult, PluginId, PluginManifest};
use cast_protocol::{
    ActionId, ActionNode, ActionPanelModel, ConfirmFocus, ConfirmationDialogModel, EmptyState,
    FrameId, HudModel, ItemId, ListItem, ListSection, MetadataEntry, QueryGen, SessionId,
    StableCommandKey, ToastModel, ToastStyle, UiIntent, UiSnapshot, ViewGen, ViewNode,
};
use slotmap::{new_key_type, Key, SlotMap};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use thiserror::Error;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

mod catalog;
mod clipboard;
mod private_list;
pub use private_list::PrivateRow;
mod registry;
mod search_view;
mod scope;
mod system;

pub use catalog::{decay_frecency, fuzzy_score};
pub use registry::{PluginRegistry, RegisteredPlugin};

new_key_type! {
    pub struct EntryId;
}

const CONFIRM_DWELL_MS: u64 = 500;
const BLUR_BOUNCE_GUARD_MS: u64 = 200;
const PASTE_ECHO_TTL_MS: u64 = 2000;
const PASTE_ECHO_MAX_SLOTS: usize = 8;
const CLIPBOARD_PREVIEW_MAX_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct FrecencyRecord {
    pub score: f64,
    pub last_used_epoch_secs: i64,
}

#[derive(Debug, Clone)]
pub enum CoreEffect {
    System(cast_platform::system::SystemAction),
    ExecutePluginAction {
        plugin_id: PluginId,
        stable_key: StableCommandKey,
        action_id: ActionId,
        payload: BTreeMap<String, String>,
        fallback_text: Option<String>,
    },
    PersistFrecency {
        stable_key: StableCommandKey,
        score: f64,
        last_used_epoch_secs: i64,
    },
    CopyToClipboard {
        text: String,
        concealed: bool,
    },
    PasteToOriginApp {
        origin_app: FrontmostApp,
        text: String,
    },
    PersistClipboard {
        text: String,
        source_app_id: Option<String>,
        wall_now_secs: i64,
    },
    TerminateAllExternalPlugins,
}

#[derive(Debug, Clone)]
pub struct ClipboardSearchEntry {
    pub dedup_hash: [u8; 32],
    pub preview: Zeroizing<String>,
    pub source_app_id: Option<String>,
    pub last_used_epoch_secs: i64,
    pub pinned: bool,
}

#[derive(Debug, Clone)]
struct PasteEchoGuard {
    echo_nonce: [u8; 16],
    normalized_hash: [u8; 32],
    expires_at: SimInstant,
}

#[derive(Debug, Clone)]
enum FrameKind {
    RootSearch {
        query: String,
        rendered_items: Vec<ListItem>,
    },
    Detail {
        title: String,
        markdown: String,
        metadata: Vec<MetadataEntry>,
        actions: Vec<ActionNode>,
    },
}

#[derive(Debug, Clone)]
struct ViewFrame {
    search: Option<search_view::Search>,
    private: Option<Vec<PrivateRow>>,
    filter: Option<private_list::ClipboardFilter>,
    frame_id: FrameId,
    view_gen: ViewGen,
    query_gen: QueryGen,
    owner_plugin: PluginId,
    kind: FrameKind,
    selected_index: Option<usize>,
    completed_dir_path: Option<(Zeroizing<String>, Zeroizing<String>, ViewGen)>,
}

#[derive(Debug, Clone)]
struct ActionPanelState {
    revision: u64,
    system: HashMap<ActionId, cast_platform::system::SystemAction>,
    filter_query: String,
    all_actions: Vec<ActionNode>,
    filtered_actions: Vec<ActionNode>,
    selected_index: Option<usize>,
    target_item_id: Option<ItemId>,
}

#[derive(Debug, Clone)]
struct ConfirmationState {
    confirm_gen: u64,
    opened_at: SimInstant,
    focus: ConfirmFocus,
    title: String,
    message: String,
    confirm_label: String,
    destructive: bool,
    pending_effect: CoreEffect,
}

#[derive(Debug, Clone)]
enum OverlayState {
    Hidden {
        last_blur_hide_at: Option<SimInstant>,
    },
    Visible {
        session_id: SessionId,
        origin_app: Option<FrontmostApp>,
        stack: Vec<ViewFrame>,
        action_panel: Option<ActionPanelState>,
        confirmation: Option<ConfirmationState>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct RootFileRow {
    pub(crate) item: ListItem,
    pub(crate) plugin_id: PluginId,
    pub(crate) payload: BTreeMap<String, String>,
}

fn zeroize_icon(icon: &mut cast_protocol::IconSpec) {
    if let cast_protocol::IconSpec::FilePath { path, .. } = icon {
        path.zeroize();
    }
}

fn delete_prev_word(query: &mut String) {
    while query
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_alphanumeric() && c != '_')
    {
        query.pop();
    }
    while query
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
    {
        query.pop();
    }
}

pub(crate) fn is_path_query(query: &str) -> bool {
    let q = query.trim();
    q == "~" || q.starts_with("~/") || q.starts_with('/')
}

fn format_dir_autocomplete(path: &str, subtitle: Option<&str>) -> String {
    let display = subtitle
        .filter(|s| *s == "~" || s.starts_with("~/") || s.starts_with('/'))
        .unwrap_or(path);
    if display.ends_with('/') {
        display.to_string()
    } else {
        format!("{display}/")
    }
}

#[derive(Debug, Clone)]
pub struct LauncherState {
    config: AeroCastConfig,
    pub capabilities: BackendCapabilities,
    plugins: PluginRegistry,
    entries: SlotMap<EntryId, CatalogEntry>,
    titles: slotmap::SecondaryMap<EntryId, String>,
    by_key: HashMap<StableCommandKey, EntryId>,
    search_index: scope::SearchIndex,
    ranked: Vec<ListItem>,
    inline_results: BTreeMap<PluginId, (QueryGen, InlineProviderResult)>,
    root_file_results: Vec<RootFileRow>,
    frecency: HashMap<StableCommandKey, FrecencyRecord>,
    clipboard_index: VecDeque<ClipboardSearchEntry>,
    paste_echo: VecDeque<PasteEchoGuard>,
    echo_key: Zeroizing<[u8; 32]>,
    overlay: OverlayState,
    toast: Option<ToastModel>,
    hud: Option<HudModel>,
    lock_epoch: u64,
    session_locked: bool,
    next_session_id: u64,
    next_frame_id: u64,
    next_view_gen: u64,
    next_query_gen: u64,
    next_confirm_gen: u64,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InvariantError {
    #[error("I1 violated: visible overlay has empty view stack")]
    EmptyViewStack,
    #[error("I2 violated: selection index out of bounds")]
    SelectionOutOfBounds,
    #[error("I4 violated: overlay visible while session locked")]
    VisibleWhileLocked,
    #[error("I7 violated: clipboard_index or paste_echo exceeded bounds / pinned sub-quota")]
    QuotaExceeded,
    #[error("I11 violated: disabled plugin contributed catalog entry")]
    DisabledPluginEntry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryTicket {
    session: SessionId,
    frame: FrameId,
    generation: QueryGen,
    epoch: u64,
}

fn allocate_query(next: &mut u64) -> QueryGen {
    let generation = QueryGen(*next);
    *next += 1;
    generation
}

impl LauncherState {
    pub fn new(config: AeroCastConfig, capabilities: BackendCapabilities) -> Self {
        Self {
            config,
            capabilities,
            plugins: PluginRegistry::default(),
            entries: SlotMap::with_key(),
            titles: slotmap::SecondaryMap::new(),
            by_key: HashMap::new(),
            search_index: scope::SearchIndex::default(),
            ranked: Vec::new(),
            inline_results: BTreeMap::new(),
            root_file_results: Vec::new(),
            frecency: HashMap::new(),
            clipboard_index: VecDeque::new(),
            paste_echo: VecDeque::new(),
            echo_key: Zeroizing::default(),
            overlay: OverlayState::Hidden {
                last_blur_hide_at: None,
            },
            toast: None,
            hud: None,
            lock_epoch: 0,
            session_locked: false,
            next_session_id: 1,
            next_frame_id: 1,
            next_view_gen: 1,
            next_query_gen: 1,
            next_confirm_gen: 1,
        }
    }

    pub fn is_visible(&self) -> bool {
        matches!(self.overlay, OverlayState::Visible { .. })
    }

    pub fn lock_epoch(&self) -> u64 {
        self.lock_epoch
    }

    pub fn load_frecency(&mut self, records: HashMap<StableCommandKey, FrecencyRecord>) {
        self.frecency = records;
    }

    pub fn show(
        &mut self,
        origin_app: Option<FrontmostApp>,
        now: SimInstant,
        wall_now: SimWallTime,
    ) -> bool {
        if self.session_locked {
            return false; // I4: never open while locked
        }
        if let OverlayState::Hidden {
            last_blur_hide_at: Some(t),
        } = self.overlay
        {
            if now.saturating_duration_since(t) < BLUR_BOUNCE_GUARD_MS {
                return false;
            }
        }
        if self.is_visible() {
            return true;
        }

        let session_id = SessionId(self.next_session_id);
        self.next_session_id += 1;
        let frame_id = FrameId(self.next_frame_id);
        self.next_frame_id += 1;
        let view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        let query_gen = allocate_query(&mut self.next_query_gen);

        self.inline_results.clear();
        self.purge_root_files();
        self.clear_toast();
        self.hud = None;

        self.overlay = OverlayState::Visible {
            session_id,
            origin_app,
            stack: vec![ViewFrame {
                search: None,
                private: None,
                filter: None,
                frame_id,
                view_gen,
                query_gen,
                owner_plugin: PluginId::new("core.root"),
                kind: FrameKind::RootSearch {
                    query: String::new(),
                    rendered_items: Vec::new(),
                },
                selected_index: None,
                completed_dir_path: None,
            }],
            action_panel: None,
            confirmation: None,
        };
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    pub fn hide(&mut self, blur_triggered: bool, now: SimInstant) {
        self.ranked.clear();
        self.overlay = OverlayState::Hidden {
            last_blur_hide_at: if blur_triggered { Some(now) } else { None },
        };
        self.inline_results.clear();
        self.purge_root_files();
        self.clear_toast();
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub(crate) fn purge_root_files(&mut self) {
        for row in &mut self.root_file_results {
            row.item.title.zeroize();
            row.item.subtitle.zeroize();
            zeroize_icon(&mut row.item.icon);
            for value in row.payload.values_mut() {
                value.zeroize();
            }
        }
        self.root_file_results.clear();
    }

    pub fn toggle(
        &mut self,
        origin_app: Option<FrontmostApp>,
        now: SimInstant,
        wall_now: SimWallTime,
    ) -> bool {
        if self.is_visible() {
            self.hide(false, now);
            false
        } else {
            self.show(origin_app, now, wall_now)
        }
    }

    pub fn on_session_locked(&mut self) -> Vec<CoreEffect> {
        if self.session_locked {
            return Vec::new();
        }
        if let OverlayState::Visible {
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        {
            for frame in stack {
                frame.completed_dir_path = None;
                if let Some(search) = &mut frame.search {
                    search.purge();
                }
                match &mut frame.kind {
                    FrameKind::RootSearch {
                        query,
                        rendered_items,
                    } => {
                        query.zeroize();
                        for item in rendered_items {
                            item.title.zeroize();
                            item.subtitle.zeroize();
                            zeroize_icon(&mut item.icon);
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
                }
            }
            if let Some(panel) = action_panel {
                panel.filter_query.zeroize();
                for action in panel.all_actions.iter_mut().chain(&mut panel.filtered_actions) {
                    action.title.zeroize();
                }
                for op in panel.system.values_mut() {
                    if let cast_platform::system::SystemAction::Device(_, name) = op {
                        name.zeroize();
                    }
                }
            }
            if let Some(confirm) = confirmation {
                confirm.title.zeroize();
                confirm.message.zeroize();
                match &mut confirm.pending_effect {
                    CoreEffect::ExecutePluginAction {
                        fallback_text,
                        payload,
                        ..
                    } => {
                        fallback_text.zeroize();
                        for value in payload.values_mut() {
                            value.zeroize();
                        }
                    }
                    CoreEffect::CopyToClipboard { text, .. }
                    | CoreEffect::PersistClipboard { text, .. }
                    | CoreEffect::PasteToOriginApp { text, .. } => text.zeroize(),
                    _ => {}
                }
            }
        }
        for (_, result) in self.inline_results.values_mut() {
            result.copy_value.zeroize();
            result.item.title.zeroize();
            result.item.subtitle.zeroize();
            zeroize_icon(&mut result.item.icon);
        }
        self.purge_root_files();
        self.clear_toast();
        if let Some(hud) = &mut self.hud {
            hud.message.zeroize();
        }
        self.ranked.clear();
        self.session_locked = true;
        self.lock_epoch += 1;
        self.overlay = OverlayState::Hidden {
            last_blur_hide_at: None,
        };
        self.inline_results.clear();
        self.clipboard_index.clear();
        self.paste_echo.clear();
        self.echo_key.zeroize();
        self.hud = None;
        debug_assert!(self.assert_invariants().is_ok());
        vec![CoreEffect::TerminateAllExternalPlugins]
    }

    pub fn on_session_unlocked(&mut self) {
        if self.session_locked {
            self.lock_epoch += 1;
        }
        self.session_locked = false;
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub(crate) fn clear_toast(&mut self) {
        if let Some(toast) = &mut self.toast {
            toast.title.zeroize();
            toast.message.zeroize();
        }
        self.toast = None;
    }

    pub fn show_toast(
        &mut self,
        style: ToastStyle,
        title: impl Into<String>,
        message: Option<String>,
    ) {
        self.hud = None;
        self.toast = Some(ToastModel {
            style,
            title: title.into(),
            message,
        });
    }

    pub fn show_hud(&mut self, message: impl Into<String>) {
        self.toast = None;
        self.hud = Some(HudModel {
            message: message.into(),
            icon: None,
        });
    }

    pub fn push_detail(&mut self, owner: PluginId, title: String, markdown: String, metadata: Vec<(String, String)>) {
        if let OverlayState::Visible { stack, .. } = &mut self.overlay {
            let frame_id = FrameId(self.next_frame_id);
            self.next_frame_id += 1;
            let view_gen = ViewGen(self.next_view_gen);
            self.next_view_gen += 1;
            let query_gen = allocate_query(&mut self.next_query_gen);
            stack.push(ViewFrame {
                search: None,
                private: None,
                filter: None,
                frame_id,
                view_gen,
                query_gen,
                owner_plugin: owner,
                kind: FrameKind::Detail {
                    title,
                    markdown,
                    metadata: metadata
                        .into_iter()
                        .map(|(label, value)| MetadataEntry { label, value })
                        .collect(),
                    actions: vec![ActionNode {
                        id: ActionId("copy".into()),
                        title: "Copy Content".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                },
                selected_index: None,
                completed_dir_path: None,
            });
        }
        debug_assert!(self.assert_invariants().is_ok());
    }

    /// Opens a fail-closed `ConfirmationState` (`Cancel` default focus + `500 ms` dwell guard, `I6`).
    pub fn request_confirmation(
        &mut self,
        title: String,
        message: String,
        confirm_label: String,
        destructive: bool,
        pending_effect: CoreEffect,
        now: SimInstant,
    ) {
        if let OverlayState::Visible { confirmation, .. } = &mut self.overlay {
            let confirm_gen = self.next_confirm_gen;
            self.next_confirm_gen += 1;
            *confirmation = Some(ConfirmationState {
                confirm_gen,
                opened_at: now,
                focus: ConfirmFocus::Cancel,
                title: sanitize_bidi_and_controls(&title),
                message: sanitize_bidi_and_controls(&message),
                confirm_label: sanitize_bidi_and_controls(&confirm_label),
                destructive,
                pending_effect,
            });
        }
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub fn handle_intent(
        &mut self,
        intent: UiIntent,
        now: SimInstant,
        wall_now: SimWallTime,
    ) -> Vec<CoreEffect> {
        let mut effects = Vec::new();
        if self.session_locked {
            return effects;
        }
        if self.handle_search_input(&intent) {
            return effects;
        }

        match intent {
            UiIntent::ActivateSelection { session_id, frame_id, view_gen, target_item_id, action_id } => {
                let (selected_dir_autocomplete, open_completed_dir) = {
                    let OverlayState::Visible {
                        session_id: active,
                        stack,
                        action_panel,
                        confirmation,
                        ..
                    } = &self.overlay
                    else {
                        return effects;
                    };
                    let Some(frame) = stack.last() else {
                        return effects;
                    };
                    let FrameKind::RootSearch {
                        query,
                        rendered_items,
                    } = &frame.kind
                    else {
                        return effects;
                    };
                    if *active != session_id
                        || frame.frame_id != frame_id
                        || frame.view_gen != view_gen
                        || frame
                            .selected_index
                            .and_then(|i| rendered_items.get(i))
                            .is_none_or(|item| item.id != target_item_id)
                    {
                        return effects;
                    }
                    let mut open_completed = None;
                    let mut dir_autocomplete = None;
                    if action_id.0 == "open"
                        && action_panel.is_none()
                        && confirmation.is_none()
                        && frame.private.is_none()
                    {
                        if let Some((cq, abs_path, _)) = &frame.completed_dir_path {
                            if cq.as_str() == query.as_str() {
                                open_completed = Some(abs_path.clone());
                            }
                        }
                        if open_completed.is_none() && is_path_query(query) {
                            let files_pid = PluginId::new("builtin.files");
                            if self.plugins.is_active(&files_pid) {
                                if let Some(item) = frame
                                    .selected_index
                                    .and_then(|i| rendered_items.get(i))
                                {
                                    if item.stable_key.plugin_id() == Some("builtin.files") {
                                        if let cast_protocol::IconSpec::FilePath { path, is_dir: true } =
                                            &item.icon
                                        {
                                            if !path.to_ascii_lowercase().ends_with(".app")
                                                && cast_platform::valid_file_search_path(path)
                                            {
                                                let completed = format_dir_autocomplete(
                                                    path,
                                                    item.subtitle.as_deref(),
                                                );
                                                if completed != *query {
                                                    dir_autocomplete = Some((completed, path.clone()));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    (dir_autocomplete, open_completed)
                };

                if let Some(abs_path) = open_completed_dir {
                    if let OverlayState::Visible { stack, .. } = &mut self.overlay {
                        if let Some(frame) = stack.last_mut() {
                            frame.completed_dir_path = None;
                        }
                    }
                    let files_pid = PluginId::new("builtin.files");
                    if self.plugins.is_active(&files_pid)
                        && cast_platform::valid_file_search_path(&abs_path)
                    {
                        effects.push(CoreEffect::ExecutePluginAction {
                            plugin_id: files_pid,
                            stable_key: StableCommandKey::new("builtin.files", "search"),
                            action_id: ActionId("open".into()),
                            payload: BTreeMap::from([("path".into(), abs_path.to_string())]),
                            fallback_text: None,
                        });
                    }
                    debug_assert!(self.assert_invariants().is_ok());
                    return effects;
                }

                if let Some((completed, abs_path)) = selected_dir_autocomplete {
                    let fx = self.handle_intent(
                        UiIntent::QueryChanged {
                            session_id,
                            frame_id,
                            query: completed.clone(),
                        },
                        now,
                        wall_now,
                    );
                    if let OverlayState::Visible { stack, .. } = &mut self.overlay {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                frame.completed_dir_path = Some((
                                    Zeroizing::new(completed),
                                    Zeroizing::new(abs_path),
                                    frame.view_gen,
                                ));
                            }
                        }
                    }
                    return fx;
                }

                return self.handle_intent(
                    UiIntent::Activate { session_id, frame_id, target_item_id, action_id },
                    now,
                    wall_now,
                );
            }
            UiIntent::EditQuery { session_id, frame_id, panel, insert } => {
                let OverlayState::Visible {
                    session_id: active, stack, action_panel, confirmation: None, ..
                } = &self.overlay else { return effects };
                let Some(frame) = stack.last() else { return effects };
                // Edits already queued behind a search command belong to the
                // new search, even before the UI has painted its first frame.
                let from_parent = frame.search.is_some() && action_panel.is_none()
                    && stack.first().is_some_and(|parent| parent.frame_id == frame_id);
                if session_id != *active || (!from_parent
                    && (frame_id != frame.frame_id || panel != action_panel.is_some())) {
                    return effects;
                }
                let panel = action_panel.is_some();
                let frame_id = frame.frame_id;
                let mut query = match action_panel {
                    Some(ap) => ap.filter_query.clone(),
                    None => match &frame.kind {
                        FrameKind::RootSearch { query, .. } => query.clone(),
                        _ => return effects,
                    },
                };
                match insert {
                    Some(text) => query.push_str(&text),
                    None => { query.pop(); }
                }
                let change = if panel {
                    UiIntent::ActionPanelQueryChanged { session_id, query }
                } else {
                    UiIntent::QueryChanged { session_id, frame_id, query }
                };
                return self.handle_intent(change, now, wall_now);
            }
            UiIntent::DeleteQuery { session_id, frame_id, panel, unit } => {
                let OverlayState::Visible {
                    session_id: active, stack, action_panel, confirmation: None, ..
                } = &self.overlay else { return effects };
                let Some(frame) = stack.last() else { return effects };
                let from_parent = frame.search.is_some() && action_panel.is_none()
                    && stack.first().is_some_and(|parent| parent.frame_id == frame_id);
                if session_id != *active || (!from_parent
                    && (frame_id != frame.frame_id || panel != action_panel.is_some())) {
                    return effects;
                }
                let panel = action_panel.is_some();
                let frame_id = frame.frame_id;
                let mut query = match action_panel {
                    Some(ap) => ap.filter_query.clone(),
                    None => match &frame.kind {
                        FrameKind::RootSearch { query, .. } => query.clone(),
                        _ => return effects,
                    },
                };
                if query.is_empty() {
                    return effects;
                }
                let before_len = query.len();
                match unit {
                    cast_protocol::QueryDeleteUnit::Word => delete_prev_word(&mut query),
                    cast_protocol::QueryDeleteUnit::Line => query.clear(),
                }
                if query.len() == before_len {
                    return effects;
                }
                let change = if panel {
                    UiIntent::ActionPanelQueryChanged { session_id, query }
                } else {
                    UiIntent::QueryChanged { session_id, frame_id, query }
                };
                return self.handle_intent(change, now, wall_now);
            }
            UiIntent::AutocompleteSelection {
                session_id,
                frame_id,
                view_gen,
                target_item_id,
            } => {
                let OverlayState::Visible {
                    session_id: active,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &self.overlay
                else {
                    return effects;
                };
                let Some(frame) = stack.last() else {
                    return effects;
                };
                if *active != session_id || frame.frame_id != frame_id || frame.view_gen != view_gen {
                    return effects;
                }
                let FrameKind::RootSearch { rendered_items, .. } = &frame.kind else {
                    return effects;
                };
                let Some(item) = frame
                    .selected_index
                    .and_then(|i| rendered_items.get(i))
                    .filter(|item| item.id == target_item_id)
                else {
                    return effects;
                };
                let files_pid = PluginId::new("builtin.files");
                if self.plugins.is_active(&files_pid)
                    && item.stable_key.plugin_id() == Some("builtin.files")
                {
                    if let cast_protocol::IconSpec::FilePath { path, is_dir: true } = &item.icon {
                        if !path.to_ascii_lowercase().ends_with(".app")
                            && cast_platform::valid_file_search_path(path)
                        {
                            let query = format_dir_autocomplete(path, item.subtitle.as_deref());
                            let abs_path = path.clone();
                            let fx = self.handle_intent(
                                UiIntent::QueryChanged {
                                    session_id,
                                    frame_id,
                                    query: query.clone(),
                                },
                                now,
                                wall_now,
                            );
                            if let OverlayState::Visible { stack, .. } = &mut self.overlay {
                                if let Some(frame) = stack.last_mut() {
                                    if frame.frame_id == frame_id {
                                        frame.completed_dir_path = Some((
                                            Zeroizing::new(query),
                                            Zeroizing::new(abs_path),
                                            frame.view_gen,
                                        ));
                                    }
                                }
                            }
                            return fx;
                        }
                    }
                }
                return effects;
            }
            UiIntent::SubmitCurrentPath {
                session_id,
                frame_id,
                view_gen,
            } => {
                let open_path = if let OverlayState::Visible {
                    session_id: active,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *active != session_id {
                        None
                    } else if let Some(frame) = stack.last_mut() {
                        if frame.frame_id == frame_id && frame.private.is_none() {
                            if let FrameKind::RootSearch { query, .. } = &frame.kind {
                                // Accept `view_gen` from armed state or after async directory population
                                // (since `completed_dir_path` is cleared on any query edit or selection move).
                                if frame.completed_dir_path.as_ref().is_some_and(
                                    |(cq, _, armed_vg)| {
                                        cq.as_str() == query.as_str()
                                            && view_gen >= *armed_vg
                                            && view_gen <= frame.view_gen
                                    },
                                ) {
                                    frame
                                        .completed_dir_path
                                        .take()
                                        .map(|(_, abs_path, _)| abs_path)
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(abs_path) = open_path {
                    let files_pid = PluginId::new("builtin.files");
                    if self.plugins.is_active(&files_pid)
                        && cast_platform::valid_file_search_path(&abs_path)
                    {
                        effects.push(CoreEffect::ExecutePluginAction {
                            plugin_id: files_pid,
                            stable_key: StableCommandKey::new("builtin.files", "search"),
                            action_id: ActionId("open".into()),
                            payload: BTreeMap::from([("path".into(), abs_path.to_string())]),
                            fallback_text: None,
                        });
                    }
                }
            }
            UiIntent::CycleListFilter {
                session_id,
                frame_id,
            } => {
                self.cycle_list_filter(session_id, frame_id);
            }
            UiIntent::SetListFilter {
                session_id,
                frame_id,
                filter_id,
            } => {
                self.set_list_filter(session_id, frame_id, &filter_id);
            }
            UiIntent::BlurHide => {
                if self.config.general.dismiss_on_blur && self.is_visible() {
                    self.hide(true, now);
                }
            }
            UiIntent::Escape { session_id } => {
                let mut should_hide = false;
                let mut need_recompute = false;
                let mut popped_to_root = false;
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id {
                        return effects;
                    }
                    // I1: confirmation -> action_panel -> non-empty query -> pop frame -> Hidden
                    if confirmation.is_some() {
                        *confirmation = None;
                    } else if action_panel.is_some() {
                        *action_panel = None;
                    } else if let Some(ViewFrame {
                        kind: FrameKind::RootSearch { query, .. },
                        query_gen,
                        completed_dir_path,
                        ..
                    }) = stack.last_mut()
                    {
                        *completed_dir_path = None;
                        if !query.is_empty() {
                            query.clear();
                            *query_gen = allocate_query(&mut self.next_query_gen);
                            need_recompute = true;
                        } else if stack.len() > 1 {
                            stack.pop();
                            if stack.len() == 1 {
                                popped_to_root = true;
                            }
                        } else {
                            should_hide = true;
                        }
                    } else if stack.len() > 1 {
                        stack.pop();
                        if stack.len() == 1 {
                            popped_to_root = true;
                        }
                    } else {
                        should_hide = true;
                    }
                }
                if popped_to_root {
                    self.clear_toast();
                }
                if need_recompute && !self.filter_private_list() {
                    self.inline_results.clear();
                    self.purge_root_files();
                    self.recompute_root_items(wall_now);
                }
                if should_hide {
                    self.hide(false, now);
                }
            }
            UiIntent::ConfirmationToggleFocus {
                session_id,
                confirm_gen,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    confirmation: Some(c),
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id && c.confirm_gen == confirm_gen {
                        c.focus = match c.focus {
                            ConfirmFocus::Cancel => ConfirmFocus::Confirm,
                            ConfirmFocus::Confirm => ConfirmFocus::Cancel,
                        };
                    }
                }
            }
            UiIntent::ConfirmationCancel {
                session_id,
                confirm_gen,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id
                        && confirmation
                            .as_ref()
                            .is_some_and(|c| c.confirm_gen == confirm_gen)
                    {
                        *confirmation = None;
                    }
                }
            }
            UiIntent::ConfirmationConfirm {
                session_id,
                confirm_gen,
            } => {
                let mut accepted_effect = None;
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(c) = confirmation.as_ref() {
                            // I6: require explicit Confirm focus AND >= 500 ms dwell guard!
                            if c.confirm_gen == confirm_gen
                                && c.focus == ConfirmFocus::Confirm
                                && now.saturating_duration_since(c.opened_at) >= CONFIRM_DWELL_MS
                            {
                                accepted_effect = confirmation.take().map(|c| c.pending_effect);
                            }
                        }
                    }
                }
                if let Some(eff) = accepted_effect {
                    effects.push(eff);
                }
            }
            UiIntent::QueryChanged {
                session_id,
                frame_id,
                query,
            } => {
                let mut changed = false;
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id || confirmation.is_some() || action_panel.is_some() {
                        return effects;
                    }
                    if let Some(frame) = stack.last_mut() {
                        if frame.frame_id == frame_id {
                            frame.completed_dir_path = None;
                            if let FrameKind::RootSearch {
                                query: ref mut q, ..
                            } = frame.kind
                            {
                                q.zeroize();
                                *q = query;
                                frame.query_gen = allocate_query(&mut self.next_query_gen);
                                changed = true;
                            }
                        }
                    }
                }
                if changed && !self.filter_private_list() {
                    self.inline_results.clear();
                    self.purge_root_files();
                    self.recompute_root_items(wall_now);
                }
            }
            UiIntent::MoveSelection {
                session_id,
                frame_id,
                view_gen,
                delta,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id || confirmation.is_some() || action_panel.is_some() {
                        return effects;
                    }
                    if let Some(frame) = stack.last_mut() {
                        if frame.frame_id == frame_id && frame.view_gen == view_gen {
                            frame.completed_dir_path = None;
                            if let FrameKind::RootSearch { rendered_items, .. } = &frame.kind {
                                frame.selected_index =
                                    move_bounded_index(frame.selected_index, rendered_items.len(), delta);
                            }
                        }
                    }
                }
            }
            UiIntent::SelectIndex {
                session_id,
                frame_id,
                view_gen,
                index,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id || confirmation.is_some() || action_panel.is_some() {
                        return effects;
                    }
                    if let Some(frame) = stack.last_mut() {
                        if frame.frame_id == frame_id && frame.view_gen == view_gen {
                            frame.completed_dir_path = None;
                            if let FrameKind::RootSearch { rendered_items, .. } = &frame.kind {
                                if index < rendered_items.len() {
                                    frame.selected_index = Some(index);
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::ToggleActionPanel {
                session_id,
                frame_id,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id || confirmation.is_some() {
                        return effects;
                    }
                    if action_panel.is_some() {
                        *action_panel = None;
                    } else if let Some(frame) = stack.last() {
                        if frame.frame_id == frame_id {
                            let (target_id, actions) = match &frame.kind {
                                FrameKind::RootSearch { rendered_items, .. } => frame
                                    .selected_index
                                    .and_then(|i| rendered_items.get(i))
                                    .map(|item| (Some(item.id.clone()), item.actions.clone()))
                                    .unwrap_or((None, Vec::new())),
                                FrameKind::Detail { actions, .. } => {
                                    (Some(ItemId("detail".into())), actions.clone())
                                }
                            };
                            if !actions.is_empty() {
                                self.next_view_gen += 1;
                                *action_panel = Some(ActionPanelState {
                                    revision: self.next_view_gen,
                                    system: HashMap::new(),
                                    filter_query: String::new(),
                                    filtered_actions: actions.clone(),
                                    all_actions: actions,
                                    selected_index: Some(0),
                                    target_item_id: target_id,
                                });
                            }
                        }
                    }
                }
            }
            UiIntent::ActionPanelQueryChanged { session_id, query } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    action_panel: Some(ap),
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        ap.filter_query = query;
                        let q_lower = ap.filter_query.to_ascii_lowercase();
                        ap.filtered_actions = ap
                            .all_actions
                            .iter()
                            .filter(|a| {
                                q_lower.is_empty()
                                    || a.title.to_ascii_lowercase().contains(&q_lower)
                            })
                            .cloned()
                            .collect();
                        ap.selected_index = if ap.filtered_actions.is_empty() {
                            None
                        } else {
                            Some(0)
                        };
                    }
                }
            }
            UiIntent::ActionPanelMove { session_id, delta } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    action_panel: Some(ap),
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        ap.selected_index =
                            move_bounded_index(ap.selected_index, ap.filtered_actions.len(), delta);
                    }
                }
            }
            UiIntent::ActionPanelRunSelected { session_id, revision, action_id } => {
                let OverlayState::Visible {
                    session_id: active,
                    action_panel: Some(panel),
                    confirmation: None,
                    ..
                } = &self.overlay else { return effects };
                if *active != session_id || panel.revision != revision
                    || panel.selected_index.and_then(|i| panel.filtered_actions.get(i))
                        .is_none_or(|row| row.id != action_id)
                {
                    return effects;
                }
                if let Some(effects) = self.run_system_choice(session_id, now) {
                    return effects;
                }
                let target = if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        let frame_id = stack.last().map(|f| f.frame_id);
                        let chosen = action_panel.take().and_then(|ap| {
                            let action = ap.selected_index.and_then(|i| ap.filtered_actions.get(i))?;
                            Some((frame_id?, ap.target_item_id?, action.id.clone()))
                        });
                        chosen
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((frame_id, item_id, action_id)) = target {
                    return self.handle_intent(
                        UiIntent::Activate {
                            session_id,
                            frame_id,
                            target_item_id: item_id,
                            action_id,
                        },
                        now,
                        wall_now,
                    );
                }
            }
            UiIntent::ActivateSecondary {
                session_id,
                frame_id,
                target_item_id,
            } => {
                let secondary_action = if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    ..
                } = &self.overlay
                {
                    if *cur_sid == session_id {
                        stack.last().and_then(|f| {
                            if f.frame_id != frame_id {
                                return None;
                            }
                            if let FrameKind::RootSearch { rendered_items, .. } = &f.kind {
                                rendered_items
                                    .iter()
                                    .find(|it| it.id == target_item_id)
                                    .and_then(|it| it.actions.get(1).or_else(|| it.actions.first()))
                                    .map(|a| a.id.clone())
                            } else {
                                None
                            }
                        })
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(action_id) = secondary_action {
                    return self.handle_intent(
                        UiIntent::Activate {
                            session_id,
                            frame_id,
                            target_item_id,
                            action_id,
                        },
                        now,
                        wall_now,
                    );
                }
            }
            UiIntent::Activate {
                session_id,
                frame_id,
                target_item_id,
                action_id,
            } => {
                // I6: validate (session_id, frame_id, target_item_id, action_id) & modal isolation
                let detail_copy = if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &self.overlay
                {
                    if *cur_sid == session_id {
                        stack.last().and_then(|frame| {
                            if frame.frame_id == frame_id {
                                if let FrameKind::Detail {
                                    markdown, actions, ..
                                } = &frame.kind
                                {
                                    if target_item_id.0 == "detail"
                                        && action_id.0 == "copy"
                                        && actions.iter().any(|a| a.id == action_id)
                                    {
                                        return Some(markdown.clone());
                                    }
                                }
                            }
                            None
                        })
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(md) = detail_copy {
                    effects.push(CoreEffect::CopyToClipboard {
                        text: md,
                        concealed: false,
                    });
                    if !self.private_detail() {
                        self.show_hud("Copied Detail Content");
                    }
                    debug_assert!(self.assert_invariants().is_ok());
                    return effects;
                }

                let resolved = if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &self.overlay
                {
                    if *cur_sid != session_id {
                        None
                    } else {
                        stack.last().and_then(|frame| {
                            if frame.frame_id != frame_id {
                                return None;
                            }
                            if let FrameKind::RootSearch {
                                query,
                                rendered_items,
                            } = &frame.kind
                            {
                                let item = rendered_items.iter().find(|it| it.id == target_item_id)?;
                                let action = item.actions.iter().find(|a| a.id == action_id)?;
                                Some((item.stable_key.clone(), item.title.clone(), action.destructive, query.clone()))
                            } else {
                                None
                            }
                        })
                    }
                } else {
                    None
                };

                if let Some((stable_key, item_title, is_destructive, query)) = resolved {
                    if let Some(effect) = self.search_action(&target_item_id, &action_id) {
                        effects.push(effect);
                        return effects;
                    }
                    if let Some(row) = self
                        .root_file_results
                        .iter()
                        .find(|r| r.item.id == target_item_id)
                        .filter(|r| self.plugins.is_active(&r.plugin_id))
                    {
                        effects.push(CoreEffect::ExecutePluginAction {
                            plugin_id: row.plugin_id.clone(),
                            stable_key: row.item.stable_key.clone(),
                            action_id: action_id.clone(),
                            payload: row.payload.clone(),
                            fallback_text: None,
                        });
                        return effects;
                    }
                    if action_id.0 == "open" && !is_destructive {
                        if let Some(prefix) = self.catalog_prefix(&stable_key) {
                            return self.handle_intent(
                                UiIntent::QueryChanged {
                                    session_id,
                                    frame_id,
                                    query: format!("{prefix} "),
                                },
                                now,
                                wall_now,
                            );
                        }
                    }
                    if let Some(owner) = self.private_owner() {
                        let effect = CoreEffect::ExecutePluginAction {
                            plugin_id: owner,
                            stable_key,
                            action_id: action_id.clone(),
                            payload: BTreeMap::new(),
                            fallback_text: None,
                        };
                        if is_destructive {
                            let title = if action_id.0 == "clear" {
                                "Clear all unpinned items?"
                            } else {
                                "Delete this item?"
                            };
                            self.request_confirmation(
                                title.into(),
                                "This cannot be undone.".into(),
                                "Delete".into(),
                                true,
                                effect,
                                now,
                            );
                        } else {
                            effects.push(effect);
                        }
                        return effects;
                    }
                    // Check inline results first (e.g. builtin.calc)
                    if let Some((_, inline)) = self
                        .inline_results
                        .values()
                        .find(|(_, r)| r.item.stable_key == stable_key)
                    {
                        let copy_val = inline.copy_value.clone();
                        if action_id.0 == "paste" {
                            if let OverlayState::Visible {
                                origin_app: Some(origin),
                                ..
                            } = &self.overlay
                            {
                                if self.capabilities.contains(BackendCapabilities::SYNTHETIC_PASTE) {
                                    effects.push(CoreEffect::PasteToOriginApp {
                                        origin_app: origin.clone(),
                                        text: copy_val,
                                    });
                                } else {
                                    effects.push(CoreEffect::CopyToClipboard {
                                        text: copy_val,
                                        concealed: false,
                                    });
                                    self.show_hud("Copied — press Cmd+V / Ctrl+V");
                                }
                            } else {
                                effects.push(CoreEffect::CopyToClipboard {
                                    text: copy_val,
                                    concealed: false,
                                });
                                self.show_hud("Copied to Clipboard");
                            }
                        } else {
                            effects.push(CoreEffect::CopyToClipboard {
                                text: copy_val,
                                concealed: false,
                            });
                            self.show_hud("Copied to Clipboard");
                        }
                        self.hide(false, now);
                    } else if let Some(entry) = self
                        .by_key
                        .get(&stable_key)
                        .and_then(|id| self.entries.get(*id))
                        .filter(|e| self.plugins.is_active(&e.plugin_id))
                        .cloned()
                    {
                        let needs_confirm = is_destructive
                            || entry
                                .payload
                                .get("needs_confirmation")
                                .is_some_and(|v| v == "true");
                        let exec_effect = CoreEffect::ExecutePluginAction {
                            plugin_id: entry.plugin_id,
                            stable_key: stable_key.clone(),
                            action_id,
                            payload: entry.payload,
                            fallback_text: if query.is_empty() { None } else { Some(query) },
                        };
                        if needs_confirm {
                            self.request_confirmation(
                                format!("Confirm: {item_title}"),
                                format!("Execute `{}`?", stable_key.as_str()),
                                "Run".into(),
                                true,
                                exec_effect,
                                now,
                            );
                        } else {
                            // Bump frecency (I9: SimWallTime)
                            let new_rec = self.record_usage(&stable_key, wall_now);
                            effects.push(CoreEffect::PersistFrecency {
                                stable_key,
                                score: new_rec.score,
                                last_used_epoch_secs: new_rec.last_used_epoch_secs,
                            });
                            effects.push(exec_effect);
                        }
                    }
                }
            }
        }

        debug_assert!(self.assert_invariants().is_ok());
        effects
    }

    pub fn snapshot(&self) -> UiSnapshot {
        match &self.overlay {
            OverlayState::Hidden { .. } => UiSnapshot {
                lock_epoch: self.lock_epoch,
                visible: false,
                session_id: None,
                active_view: None,
                breadcrumbs: Vec::new(),
                action_panel: None,
                confirmation: None,
                toast: self.toast.clone(),
                hud: self.hud.clone(),
            },
            OverlayState::Visible {
                session_id,
                stack,
                action_panel,
                confirmation,
                ..
            } => {
                let active = stack.last().map(|f| match &f.kind {
                    FrameKind::RootSearch {
                        query,
                        rendered_items,
                    } => ViewNode::List {
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        search_placeholder: f.search.as_ref().map(|s| s.placeholder.clone())
                            .unwrap_or_else(|| if f.private.is_some() { "Search clipboard history…".into() } else { "Search apps, commands, calculations...".into() }),
                        query: query.clone(),
                        is_loading: f.search.as_ref().is_some_and(|s| s.loading),
                        sections: if rendered_items.is_empty() {
                            Vec::new()
                        } else if f.private.is_none() && f.search.is_none() {
                            let mut sections: Vec<ListSection> = Vec::new();
                            let mut seen_files = false;
                            for item in rendered_items {
                                let is_file = item.id.0.starts_with("root_file:");
                                if is_file {
                                    seen_files = true;
                                }
                                let title = if is_file {
                                    Some("Files".to_string())
                                } else if seen_files {
                                    Some("Commands".to_string())
                                } else {
                                    None
                                };
                                if let Some(last) =
                                    sections.last_mut().filter(|s| s.title == title)
                                {
                                    last.items.push(item.clone());
                                } else {
                                    sections.push(ListSection {
                                        title,
                                        items: vec![item.clone()],
                                    });
                                }
                            }
                            sections
                        } else {
                            vec![ListSection {
                                title: None,
                                items: rendered_items.clone(),
                            }]
                        },
                        selected_index: f.selected_index,
                        detail_pane: f.detail_pane(),
                        empty_state: Some(if let Some(search) = &f.search {
                            search.empty(query)
                        } else {
                            EmptyState {
                                title: "No Results".into(),
                                description: if f.private.is_some() { "Copy an item or try another query.".into() } else { "Try a different query or add a Quicklink in ~/.aerocast.toml".into() },
                            }
                        }),
                        filter: f.list_filter(),
                    },
                    FrameKind::Detail {
                        title,
                        markdown,
                        metadata,
                        actions,
                    } => ViewNode::Detail {
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        title: title.clone(),
                        markdown: markdown.clone(),
                        metadata: metadata.clone(),
                        is_loading: false,
                        actions: actions.clone(),
                    },
                });

                UiSnapshot {
                    lock_epoch: self.lock_epoch,
                    visible: true,
                    session_id: Some(*session_id),
                    active_view: active,
                    breadcrumbs: stack.iter().map(|f| f.owner_plugin.0.clone()).collect(),
                    action_panel: action_panel.as_ref().map(|ap| ActionPanelModel {
                        revision: ap.revision,
                        filter_query: ap.filter_query.clone(),
                        actions: ap.filtered_actions.clone(),
                        selected_index: ap.selected_index,
                        target_item_id: ap.target_item_id.clone(),
                    }),
                    confirmation: confirmation.as_ref().map(|c| ConfirmationDialogModel {
                        confirm_gen: c.confirm_gen,
                        title: c.title.clone(),
                        message: c.message.clone(),
                        confirm_label: c.confirm_label.clone(),
                        destructive: c.destructive,
                        focus: c.focus,
                    }),
                    toast: self.toast.clone(),
                    hud: self.hud.clone(),
                }
            }
        }
    }

    /// Asserts core invariants `I1`–`I11` (called unconditionally in L1 `proptest`).
    pub fn assert_invariants(&self) -> Result<(), InvariantError> {
        if self.session_locked && self.is_visible() {
            return Err(InvariantError::VisibleWhileLocked);
        }
        if let OverlayState::Visible {
            stack,
            action_panel,
            ..
        } = &self.overlay
        {
            if stack.is_empty() {
                return Err(InvariantError::EmptyViewStack);
            }
            for frame in stack {
                if let FrameKind::RootSearch { rendered_items, .. } = &frame.kind {
                    match (rendered_items.is_empty(), frame.selected_index) {
                        (true, Some(_)) => return Err(InvariantError::SelectionOutOfBounds),
                        (false, None) => return Err(InvariantError::SelectionOutOfBounds),
                        (false, Some(i)) if i >= rendered_items.len() => {
                            return Err(InvariantError::SelectionOutOfBounds)
                        }
                        _ => {}
                    }
                }
            }
            if let Some(ap) = action_panel {
                match (ap.filtered_actions.is_empty(), ap.selected_index) {
                    (true, Some(_)) => return Err(InvariantError::SelectionOutOfBounds),
                    (false, None) => return Err(InvariantError::SelectionOutOfBounds),
                    (false, Some(i)) if i >= ap.filtered_actions.len() => {
                        return Err(InvariantError::SelectionOutOfBounds)
                    }
                    _ => {}
                }
            }
        }
        if self.clipboard_index.len() > self.config.clipboard.max_items
            || self.paste_echo.len() > PASTE_ECHO_MAX_SLOTS
        {
            return Err(InvariantError::QuotaExceeded);
        }
        let max_pinned = (self.config.clipboard.max_items / 2).max(1);
        let pinned_count = self.clipboard_index.iter().filter(|e| e.pinned).count();
        if pinned_count > max_pinned {
            return Err(InvariantError::QuotaExceeded);
        }
        for entry in &self.clipboard_index {
            if entry.preview.len() > CLIPBOARD_PREVIEW_MAX_BYTES {
                return Err(InvariantError::QuotaExceeded);
            }
        }
        for entry in self.entries.values() {
            if !self.plugins.is_active(&entry.plugin_id) {
                return Err(InvariantError::DisabledPluginEntry);
            }
        }
        for row in &self.root_file_results {
            if !self.plugins.is_active(&row.plugin_id) {
                return Err(InvariantError::DisabledPluginEntry);
            }
        }
        Ok(())
    }
}

fn move_bounded_index(current: Option<usize>, len: usize, delta: i32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let cur = current.unwrap_or(0) as isize;
    let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
    Some(next)
}

/// Strips/escapes Unicode BiDi overrides/marks, zero-width chars, and ASCII/C1 control bytes (`I6`).
pub fn sanitize_bidi_and_controls(s: &str) -> String {
    s.chars()
        .map(|c| {
            let code = c as u32;
            if code == 0x061C
                || (0x200B..=0x200F).contains(&code)
                || (0x2028..=0x202E).contains(&code)
                || (0x2066..=0x2069).contains(&code)
                || code == 0xFEFF
                || (0x80..=0x9F).contains(&code)
                || (code < 0x20 && c != '\n')
                || code == 0x7F
            {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// Validates and expands a URL quicklink strictly against `[security] allowed-url-schemes`.
pub fn sanitize_quicklink_url(
    template: &str,
    arg_value: &str,
    allowed_schemes: &[String],
) -> Result<String, String> {
    if arg_value == "." || arg_value == ".." {
        return Err("dot path segments are forbidden in quicklink arguments".into());
    }
    let encoded: String = arg_value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();

    // Forbid placeholder in scheme, host, or userinfo by validating with a safe sentinel first.
    let probe = template.replace("{argument name=\"query\"}", "aerocast_probe");
    let probe_url = Url::parse(&probe).map_err(|e| format!("invalid URL template: {e}"))?;
    if !allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(probe_url.scheme()))
    {
        return Err(format!("disallowed URL scheme '{}'", probe_url.scheme()));
    }
    if probe_url
        .host_str()
        .is_some_and(|h| h.contains("aerocast_probe"))
        || probe_url.username().contains("aerocast_probe")
        || probe_url
            .password()
            .is_some_and(|p| p.contains("aerocast_probe"))
    {
        return Err("placeholders are forbidden in URL host or credentials".into());
    }

    let final_url_str = template.replace("{argument name=\"query\"}", &encoded);
    let final_url = Url::parse(&final_url_str).map_err(|e| format!("invalid expanded URL: {e}"))?;
    if !allowed_schemes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(final_url.scheme()))
    {
        return Err(format!("disallowed URL scheme '{}'", final_url.scheme()));
    }
    Ok(final_url.to_string())
}

/// 2-Stage Local Path Quicklink sanitizer (TDD §5.1):
/// Rejects `..`, control bytes, UNC/NT-device prefixes (`\\`, `//`, `\??\`, `\\?\`, `\\.\`),
/// drive-relative paths (`C:foo`), NTFS ADS colons, and Windows reserved device names.
pub fn sanitize_quicklink_path(template: &str, arg_value: Option<&str>) -> Result<String, String> {
    // Stage 1: Validate static base template
    let base = template.replace("{argument name=\"query\"}", "placeholder");
    if base.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err("path template contains control characters".into());
    }
    if base.starts_with("\\\\")
        || base.starts_with("//")
        || base.starts_with(r"\??\")
        || base.starts_with(r"\\?\")
        || base.starts_with(r"\\.\")
    {
        return Err("UNC and NT device paths are forbidden".into());
    }
    for (idx, ch) in base.char_indices() {
        if ch == ':' {
            // Only allow Windows drive letter at index 1 followed by `\` or `/`
            let bytes = base.as_bytes();
            let valid_drive = idx == 1
                && bytes[0].is_ascii_alphabetic()
                && bytes.get(2).is_some_and(|&b| b == b'\\' || b == b'/');
            if !valid_drive {
                return Err("drive-relative paths and NTFS ADS colons are forbidden".into());
            }
        }
    }
    for seg in base.split(['/', '\\']) {
        if seg == ".." {
            return Err("path traversal '..' is forbidden".into());
        }
    }

    // Stage 2: Validate substituted placeholder value strictly
    let Some(val) = arg_value else {
        return Ok(template.to_string());
    };
    if val.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err("placeholder contains control characters".into());
    }
    if val.starts_with('/') || val.starts_with('\\') || val.contains(':') {
        return Err("placeholder cannot start with path separator or contain ':'".into());
    }
    const RESERVED: &[&str] = &[
        "CON", "NUL", "AUX", "PRN", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    for seg in val.split(['/', '\\']) {
        if seg == ".." {
            return Err("placeholder path traversal '..' is forbidden".into());
        }
        let stem = seg.split('.').next().unwrap_or(seg).to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return Err(format!("Windows reserved device name '{seg}' is forbidden"));
        }
    }

    let expanded = template.replace("{argument name=\"query\"}", val);
    // Stage 3: Re-validate final substituted path to block post-substitution `..`, `//`, leading `-`, or reserved names!
    if expanded.starts_with('-') {
        return Err("expanded path cannot start with '-'".into());
    }
    if expanded.starts_with("\\\\")
        || expanded.starts_with("//")
        || expanded.starts_with(r"\??\")
        || expanded.starts_with(r"\\?\")
        || expanded.starts_with(r"\\.\")
    {
        return Err("expanded UNC/NT device paths are forbidden".into());
    }
    for seg in expanded.split(['/', '\\']) {
        if seg == ".." {
            return Err("expanded path traversal '..' is forbidden".into());
        }
        let trimmed = seg.trim_end_matches([' ', '.']);
        let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
        if RESERVED.contains(&stem.as_str()) {
            return Err(format!("Windows reserved device name '{seg}' is forbidden"));
        }
    }

    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;
    use cast_plugin_api::{PluginRuntimeKind};
    use cast_protocol::IconSpec;
    use proptest::prelude::*;

    fn test_manifest(id: &str) -> PluginManifest {
        PluginManifest {
            id: PluginId::new(id),
            name: id.into(),
            version: "1.0.0".into(),
            api_version: 1,
            runtime: PluginRuntimeKind::Builtin,
            description: String::new(),
            platforms: Vec::new(),
            replaces: None,
            commands: Vec::new(),
            tools: Vec::new(),
            preferences: Vec::new(),
            capabilities: Default::default(),
        }
    }

    #[test]
    fn acronym_fuzzy_matching_and_quicklink_sanitization() {
        assert!(fuzzy_score("vsc", "Visual Studio Code").is_some());
        assert!(fuzzy_score("zzz", "Visual Studio Code").is_none());

        let allowed = vec!["https".into(), "http".into(), "mailto".into()];
        let ok = sanitize_quicklink_url(
            "https://duckduckgo.com/?q={argument name=\"query\"}",
            "rust gpui & test",
            &allowed,
        )
        .unwrap();
        assert_eq!(ok, "https://duckduckgo.com/?q=rust%20gpui%20%26%20test");
        assert!(sanitize_quicklink_url("javascript:alert(1)", "", &allowed).is_err());

        // 2-stage local path quicklink sanitization
        assert_eq!(
            sanitize_quicklink_path("~/dev/{argument name=\"query\"}", Some("aerocast")).unwrap(),
            "~/dev/aerocast"
        );
        assert!(sanitize_quicklink_path("~/dev/{argument name=\"query\"}", Some("../etc/passwd")).is_err());
        assert!(sanitize_quicklink_path(r"\\server\share\file", None).is_err());
        assert!(sanitize_quicklink_path("C:relative.txt", None).is_err());
        assert!(sanitize_quicklink_path("~/dev/{argument name=\"query\"}", Some("CON.txt")).is_err());
        assert!(sanitize_quicklink_path("/tmp/file:ads", None).is_err());
        // Post-substitution adversarial bypass checks
        assert!(sanitize_quicklink_path("/Users/alice/.{argument name=\"query\"}", Some(".")).is_err());
        assert!(sanitize_quicklink_path("/{argument name=\"query\"}/share", Some("")).is_err());
        assert!(sanitize_quicklink_path("~/dev/{argument name=\"query\"}", Some("CON ")).is_err());
        assert!(sanitize_quicklink_url("https://{argument name=\"query\"}@trusted.com/", "evil", &allowed).is_err());
        assert!(sanitize_quicklink_url("https://example.com/a/{argument name=\"query\"}", "..", &allowed).is_err());
    }

    #[test]
    fn clipboard_privacy_echo_normalization_and_pinned_subquota() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.clipboard.max_items = 4; // max_pinned = 2
        cfg.clipboard.enabled = true;
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());

        // 1Password capture MUST be dropped (I4)
        assert!(state
            .on_clipboard_capture(
                ClipboardCapture {
                    text: "master-pass".into(),
                    sensitivity: ClipboardSensitivity::Normal,
                    source_app_id: Some("com.1password.1password".into()),
                    echo_nonce: None,
                },
                SimInstant(100),
                SimWallTime(100),
            )
            .is_none());

        // Concealed capture MUST be dropped (I4)
        assert!(state
            .on_clipboard_capture(
                ClipboardCapture {
                    text: "otp-999999".into(),
                    sensitivity: ClipboardSensitivity::Concealed,
                    source_app_id: Some("com.apple.Safari".into()),
                    echo_nonce: None,
                },
                SimInstant(110),
                SimWallTime(100),
            )
            .is_none());

        // Multi-slot echo guard survives OS \n -> \r\n normalization
        state.arm_paste_echo([7u8; 16], "hello\nworld", SimInstant(200));
        assert!(state
            .on_clipboard_capture(
                ClipboardCapture {
                    text: "hello\r\nworld".into(),
                    sensitivity: ClipboardSensitivity::Normal,
                    source_app_id: Some("com.apple.TextEdit".into()),
                    echo_nonce: None,
                },
                SimInstant(500),
                SimWallTime(101),
            )
            .is_none());

        // Normal captures & pinned sub-quota enforcement (I7)
        for i in 0..3 {
            assert!(state
                .on_clipboard_capture(
                    ClipboardCapture {
                        text: format!("item-{i}"),
                        sensitivity: ClipboardSensitivity::Normal,
                        source_app_id: Some("com.apple.Safari".into()),
                        echo_nonce: None,
                    },
                    SimInstant(1000 + i * 10),
                    SimWallTime(1000 + i as i64),
                )
                .is_some());
        }
        let hashes: Vec<[u8; 32]> = state.clipboard_entries().iter().map(|e| e.dedup_hash).collect();
        assert!(state.set_clipboard_pin(hashes[0], true));
        assert!(state.set_clipboard_pin(hashes[1], true));
        assert!(!state.set_clipboard_pin(hashes[2], true), "3rd pin exceeds max_items/2 sub-quota");

        // SessionLocked immediately wipes clipboard_index and paste_echo (I4)
        state.on_session_locked();
        assert!(state.clipboard_entries().is_empty());
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn confirmation_dwell_guard_and_lock_epoch_invariants() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        state.show(None, SimInstant(1000), SimWallTime(1000));
        let sid = state.snapshot().session_id.unwrap();

        state.request_confirmation(
            "Danger".into(),
            "Run?".into(),
            "Confirm".into(),
            true,
            CoreEffect::TerminateAllExternalPlugins,
            SimInstant(1000),
        );
        let cgen = state.snapshot().confirmation.unwrap().confirm_gen;
        // Too early (< 500 ms) must be rejected (I6)
        assert!(state
            .handle_intent(
                UiIntent::ConfirmationConfirm {
                    session_id: sid,
                    confirm_gen: cgen
                },
                SimInstant(1200),
                SimWallTime(1000),
            )
            .is_empty());
        // Still rejected after 500 ms while focus is on Cancel (I6 fail-closed!)
        assert!(state
            .handle_intent(
                UiIntent::ConfirmationConfirm {
                    session_id: sid,
                    confirm_gen: cgen
                },
                SimInstant(1600),
                SimWallTime(1001),
            )
            .is_empty());
        // Toggle focus to Confirm, then after 500 ms must succeed
        state.handle_intent(
            UiIntent::ConfirmationToggleFocus {
                session_id: sid,
                confirm_gen: cgen,
            },
            SimInstant(1600),
            SimWallTime(1001),
        );
        assert_eq!(
            state
                .handle_intent(
                    UiIntent::ConfirmationConfirm {
                        session_id: sid,
                        confirm_gen: cgen
                    },
                    SimInstant(1600),
                    SimWallTime(1001),
                )
                .len(),
            1
        );

        // Session lock hides overlay & blocks reopen (I4)
        state.on_session_locked();
        assert!(!state.is_visible());
        assert!(!state.show(None, SimInstant(2000), SimWallTime(1002)));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn word_and_line_delete_and_root_file_tail_append_and_autocomplete() {
        use cast_protocol::{IconSpec, QueryDeleteUnit};
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let files_pid = PluginId::new("builtin.files");
        state
            .plugins
            .register(test_manifest("builtin.files"), true, 10)
            .unwrap();
        let apps_pid = PluginId::new("builtin.apps");
        state
            .plugins
            .register(test_manifest("builtin.apps"), true, 100)
            .unwrap();
        state
            .set_plugin_entries(
                &apps_pid,
                vec![CatalogEntry {
                    plugin_id: apps_pid.clone(),
                    stable_key: StableCommandKey::new("builtin.apps", "safari"),
                    title: "Safari".into(),
                    subtitle: None,
                    keywords: vec![],
                    category: "Application".into(),
                    priority: 100,
                    icon: IconSpec::AppPath("/Applications/Safari.app".into()),
                    actions: vec![ActionNode {
                        id: ActionId("open".into()),
                        title: "Open".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                    payload: BTreeMap::new(),
                }],
                SimWallTime(1000),
            )
            .unwrap();
        state
            .set_plugin_entries(
                &files_pid,
                vec![CatalogEntry {
                    plugin_id: files_pid.clone(),
                    stable_key: StableCommandKey::new("builtin.files", "search"),
                    title: "Search Files".into(),
                    subtitle: None,
                    keywords: vec![],
                    category: "Command".into(),
                    priority: 10,
                    icon: IconSpec::Symbol("folder".into()),
                    actions: vec![ActionNode {
                        id: ActionId("search".into()),
                        title: "Search Files".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                    payload: BTreeMap::new(),
                }],
                SimWallTime(1000),
            )
            .unwrap();

        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let snap = state.snapshot();
        let sid = snap.session_id.unwrap();
        let fid = match snap.active_view.unwrap() {
            ViewNode::List { frame_id, .. } => frame_id,
            _ => panic!("expected list"),
        };

        // Word & line delete
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "~/Downloads/report.pdf".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::DeleteQuery {
                session_id: sid,
                frame_id: fid,
                panel: false,
                unit: QueryDeleteUnit::Word,
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert_eq!(state.active_root_query().unwrap().1, "~/Downloads/report.");
        state.handle_intent(
            UiIntent::DeleteQuery {
                session_id: sid,
                frame_id: fid,
                panel: false,
                unit: QueryDeleteUnit::Line,
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        assert_eq!(state.active_root_query().unwrap().1, "");

        // Tail-appending root file results preserves view_gen for fast Enter on Safari
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "sa".into(),
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        let before = state.snapshot();
        let (old_vgen, safari_id) = match before.active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[0].id.clone()),
            _ => panic!("expected list"),
        };
        let (ticket, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket,
            vec![CatalogEntry {
                plugin_id: files_pid.clone(),
                stable_key: StableCommandKey::new("builtin.files", "search"),
                title: "samples".into(),
                subtitle: Some("~/samples".into()),
                keywords: vec![],
                category: "File".into(),
                priority: 10,
                icon: IconSpec::FilePath {
                    path: "/tmp/samples".into(),
                    is_dir: true,
                },
                actions: vec![ActionNode {
                    id: ActionId("open".into()),
                    title: "Open".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::from([("path".into(), "/tmp/samples".into())]),
            }],
        ));
        let after = state.snapshot();
        let (new_vgen, file_idx, file_item_id) = match after.active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => {
                assert_eq!(sections.last().unwrap().title.as_deref(), Some("Files"));
                let flat: Vec<_> = sections.iter().flat_map(|s| &s.items).collect();
                (view_gen, flat.len() - 1, flat.last().unwrap().id.clone())
            }
            _ => panic!("expected list"),
        };
        assert_eq!(old_vgen, new_vgen, "tail append must preserve view_gen");

        // Fast Enter with old_vgen still activates Safari
        let fx = state.handle_intent(
            UiIntent::ActivateSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: old_vgen,
                target_item_id: safari_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(6),
            SimWallTime(1000),
        );
        assert!(fx.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction { stable_key, .. } if stable_key.as_str() == "builtin.apps:safari"
        )));

        // Activating the root file item resolves its payload (not colliding with builtin.files:search command)
        let fx_file = state.handle_intent(
            UiIntent::Activate {
                session_id: sid,
                frame_id: fid,
                target_item_id: file_item_id.clone(),
                action_id: ActionId("open".into()),
            },
            SimInstant(7),
            SimWallTime(1000),
        );
        assert!(fx_file.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction { payload, .. } if payload.get("path").map(String::as_str) == Some("/tmp/samples")
        )));

        // AutocompleteSelection on directory completes query with trailing `/`
        state.handle_intent(
            UiIntent::SelectIndex {
                session_id: sid,
                frame_id: fid,
                view_gen: new_vgen,
                index: file_idx,
            },
            SimInstant(8),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::AutocompleteSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: new_vgen,
                target_item_id: file_item_id,
            },
            SimInstant(9),
            SimWallTime(1000),
        );
        assert_eq!(state.active_root_query().unwrap().1, "~/samples/");

        // QueryChanged must ALWAYS bump view_gen even when the rendered item prefix is unchanged
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "saf".into(),
            },
            SimInstant(10),
            SimWallTime(1000),
        );
        let vg_saf = match state.snapshot().active_view.unwrap() {
            ViewNode::List { view_gen, .. } => view_gen,
            _ => panic!("expected list"),
        };
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "safa".into(),
            },
            SimInstant(11),
            SimWallTime(1000),
        );
        let vg_safa = match state.snapshot().active_view.unwrap() {
            ViewNode::List { view_gen, .. } => view_gen,
            _ => panic!("expected list"),
        };
        assert_ne!(vg_saf, vg_safa, "QueryChanged must always bump view_gen");
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn clipboard_filter_and_ocr_search_exclude_base64_false_positives() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let clip_pid = PluginId::new("builtin.clipboard");
        state
            .plugins
            .register(test_manifest("builtin.clipboard"), true, 5)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));

        let mk = |id: &str, title: &str, preview: &str, pinned: bool| PrivateRow {
            characters: preview.len(),
            words: 1,
            pinned,
            item: ListItem {
                id: ItemId(id.into()),
                stable_key: StableCommandKey::new("builtin.clipboard", id),
                title: title.into(),
                subtitle: Some("Figma".into()),
                icon: IconSpec::Emoji("📋".into()),
                accessories: vec![],
                actions: vec![ActionNode {
                    id: ActionId("paste".into()),
                    title: "Paste".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
            },
            preview: Zeroizing::new(preview.into()),
        };

        state.show_private_list(
            clip_pid,
            vec![
                mk(
                    "img1",
                    "PNG 842×420",
                    "\0PNG 842×420\n24:12:AAAAZZZZQQQQ\nOCR:Magic at your fingertips",
                    false,
                ),
                mk("txt1", "hello", "hello world", true),
                mk("url1", "https://example.com", "https://example.com/docs", false),
            ],
        );

        let snap = state.snapshot();
        let sid = snap.session_id.unwrap();
        let (fid, filter, count) = match snap.active_view.unwrap() {
            ViewNode::List {
                frame_id,
                filter,
                sections,
                ..
            } => (frame_id, filter, sections[0].items.len()),
            _ => panic!("expected list"),
        };
        assert_eq!(filter.unwrap().selected, "all");
        assert_eq!(count, 3);

        // Cycle -> Images Only
        state.handle_intent(
            UiIntent::CycleListFilter {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        let ids = |s: &LauncherState| match s.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => sections
                .into_iter()
                .flat_map(|sec| sec.items)
                .map(|i| i.id.0)
                .collect::<Vec<_>>(),
            _ => vec![],
        };
        assert_eq!(ids(&state), vec!["img1"]);

        // OCR text matches "magic", but NOT "ocr" prefix and NOT base64 thumbnail "zzzz"
        for (q, expected) in [
            ("magic", vec!["img1"]),
            ("ocr", vec![]),
            ("zzzz", vec![]),
        ] {
            state.handle_intent(
                UiIntent::QueryChanged {
                    session_id: sid,
                    frame_id: fid,
                    query: q.into(),
                },
                SimInstant(3),
                SimWallTime(1000),
            );
            assert_eq!(ids(&state), expected, "query={q}");
        }

        // Clear query, test Links, Pinned, and unknown filter_id no-op
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: String::new(),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::SetListFilter {
                session_id: sid,
                frame_id: fid,
                filter_id: "links".into(),
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        assert_eq!(ids(&state), vec!["url1"]);

        state.handle_intent(
            UiIntent::SetListFilter {
                session_id: sid,
                frame_id: fid,
                filter_id: "pinned".into(),
            },
            SimInstant(6),
            SimWallTime(1000),
        );
        assert_eq!(ids(&state), vec!["txt1"]);

        // Unknown filter_id must be ignored as a no-op
        state.handle_intent(
            UiIntent::SetListFilter {
                session_id: sid,
                frame_id: fid,
                filter_id: "bogus".into(),
            },
            SimInstant(7),
            SimWallTime(1000),
        );
        assert_eq!(ids(&state), vec!["txt1"]);
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn empty_root_query_returns_all_items_while_non_empty_and_scoped_truncate() {
        use cast_plugin_api::{CommandContribution, CommandMode};
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.search.max_results = 50;
        let mut state = LauncherState::new(cfg, BackendCapabilities::GLOBAL_HOTKEYS);

        let apps_pid = PluginId::new("builtin.apps");
        state
            .plugins
            .register(test_manifest("builtin.apps"), true, 100)
            .unwrap();
        let app_entries: Vec<CatalogEntry> = (0..60)
            .map(|i| CatalogEntry {
                plugin_id: apps_pid.clone(),
                stable_key: StableCommandKey::new("builtin.apps", &format!("app-{i:02}")),
                title: format!("App {i:02}"),
                subtitle: None,
                keywords: vec![],
                category: "Application".into(),
                priority: 10,
                icon: IconSpec::AppPath(format!("/Applications/App{i:02}.app")),
                actions: vec![ActionNode {
                    id: ActionId("open".into()),
                    title: "Open".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect();
        state
            .set_plugin_entries(&apps_pid, app_entries, SimWallTime(1000))
            .unwrap();

        // Register a scoped picker plugin with 60 child items
        let emoji_pid = PluginId::new("builtin.emoji");
        let mut emoji_manifest = test_manifest("builtin.emoji");
        emoji_manifest.commands.push(CommandContribution {
            id: "picker".into(),
            title: "Emoji Picker".into(),
            subtitle: None,
            mode: CommandMode::RootItemProvider,
            keywords: vec![],
            prefix: Some("emoji".into()),
            interval_secs: None,
            arguments: vec![],
            preferences: vec![],
        });
        state.plugins.register(emoji_manifest, true, 50).unwrap();
        let mut emoji_entries = vec![CatalogEntry {
            plugin_id: emoji_pid.clone(),
            stable_key: StableCommandKey::new("builtin.emoji", "picker"),
            title: "Emoji Picker".into(),
            subtitle: None,
            keywords: vec![],
            category: "Utilities".into(),
            priority: 10,
            icon: IconSpec::Emoji("😀".into()),
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        }];
        for i in 0..60 {
            emoji_entries.push(CatalogEntry {
                plugin_id: emoji_pid.clone(),
                stable_key: StableCommandKey::new("builtin.emoji", &format!("e-{i:02}")),
                title: format!("Face {i:02}"),
                subtitle: None,
                keywords: vec!["face".into()],
                category: "Emoji".into(),
                priority: 0,
                icon: IconSpec::Emoji("😀".into()),
                actions: vec![ActionNode {
                    id: ActionId("copy".into()),
                    title: "Copy".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            });
        }
        state
            .set_plugin_entries(&emoji_pid, emoji_entries, SimWallTime(1000))
            .unwrap();

        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let snap = state.snapshot();
        let sid = snap.session_id.unwrap();
        let (fid, empty_count) = match snap.active_view.unwrap() {
            ViewNode::List {
                frame_id, sections, ..
            } => (
                frame_id,
                sections.iter().map(|s| s.items.len()).sum::<usize>(),
            ),
            _ => panic!("expected list"),
        };
        assert_eq!(empty_count, 61, "empty root query must not truncate at 50");

        // Non-empty root query respects max_results (50)
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "app".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        let non_empty_count = match state.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => sections.iter().map(|s| s.items.len()).sum::<usize>(),
            _ => panic!("expected list"),
        };
        assert_eq!(non_empty_count, 50, "non-empty query must truncate to max_results");

        // Scoped empty query ("emoji ") respects max_results (50)
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "emoji ".into(),
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        let scoped_count = match state.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => sections.iter().map(|s| s.items.len()).sum::<usize>(),
            _ => panic!("expected list"),
        };
        assert_eq!(scoped_count, 50, "scoped query must truncate to max_results");
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn category_word_prefix_search_excludes_subsequence_false_positives() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let apps_pid = PluginId::new("builtin.apps");
        state
            .plugins
            .register(test_manifest("builtin.apps"), true, 100)
            .unwrap();
        state
            .set_plugin_entries(
                &apps_pid,
                vec![
                    CatalogEntry {
                        plugin_id: apps_pid.clone(),
                        stable_key: StableCommandKey::new("builtin.apps", "safari"),
                        title: "Safari".into(),
                        subtitle: None,
                        keywords: vec![],
                        category: "Application".into(),
                        priority: 10,
                        icon: IconSpec::AppPath("/Applications/Safari.app".into()),
                        actions: vec![ActionNode {
                            id: ActionId("open".into()),
                            title: "Open".into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        }],
                        payload: BTreeMap::new(),
                    },
                    CatalogEntry {
                        plugin_id: apps_pid.clone(),
                        stable_key: StableCommandKey::new("builtin.apps", "clipboard"),
                        title: "Clipboard History".into(),
                        subtitle: None,
                        keywords: vec![],
                        category: "Utilities".into(),
                        priority: 10,
                        icon: IconSpec::Symbol("clipboard".into()),
                        actions: vec![ActionNode {
                            id: ActionId("open".into()),
                            title: "Open".into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        }],
                        payload: BTreeMap::new(),
                    },
                ],
                SimWallTime(1000),
            )
            .unwrap();

        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let snap = state.snapshot();
        let sid = snap.session_id.unwrap();
        let fid = match snap.active_view.unwrap() {
            ViewNode::List { frame_id, .. } => frame_id,
            _ => panic!("expected list"),
        };
        let titles = |s: &LauncherState| match s.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => sections
                .into_iter()
                .flat_map(|sec| sec.items)
                .map(|i| i.title)
                .collect::<Vec<_>>(),
            _ => vec![],
        };

        for q in ["util", "utilities"] {
            state.handle_intent(
                UiIntent::QueryChanged {
                    session_id: sid,
                    frame_id: fid,
                    query: q.into(),
                },
                SimInstant(2),
                SimWallTime(1000),
            );
            assert_eq!(titles(&state), vec!["Clipboard History"], "query={q}");
        }

        // "cat" is a subsequence of "Application" (appli-CAT-ion) and must NOT match
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "cat".into(),
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(
            !titles(&state).iter().any(|t| t == "Safari"),
            "subsequence 'cat' must not match category 'Application'"
        );
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn partial_path_enter_autocompletes_then_second_enter_opens_folder() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let files_pid = PluginId::new("builtin.files");
        state
            .plugins
            .register(test_manifest("builtin.files"), true, 10)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let snap = state.snapshot();
        let sid = snap.session_id.unwrap();
        let fid = match snap.active_view.unwrap() {
            ViewNode::List { frame_id, .. } => frame_id,
            _ => panic!("expected list"),
        };

        let dir_row = |title: &str, sub: &str, path: &str| CatalogEntry {
            plugin_id: files_pid.clone(),
            stable_key: StableCommandKey::new("builtin.files", "search"),
            title: title.into(),
            subtitle: Some(sub.into()),
            keywords: vec![],
            category: "File".into(),
            priority: 10,
            icon: IconSpec::FilePath {
                path: path.into(),
                is_dir: true,
            },
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::from([("path".into(), path.into())]),
        };
        let file_row = |title: &str, sub: &str, path: &str| CatalogEntry {
            plugin_id: files_pid.clone(),
            stable_key: StableCommandKey::new("builtin.files", "search"),
            title: title.into(),
            subtitle: Some(sub.into()),
            keywords: vec![],
            category: "File".into(),
            priority: 10,
            icon: IconSpec::FilePath {
                path: path.into(),
                is_dir: false,
            },
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::from([("path".into(), path.into())]),
        };

        // 1. Type partial path "~/Downlo" and populate Downloads dir result
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "~/Downlo".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        let (ticket, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket,
            vec![dir_row("Downloads", "~/Downloads", "/tmp/Downloads")],
        ));
        let (vgen, item_id) = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[0].id.clone()),
            _ => panic!("expected list"),
        };

        // 2. First Enter autocompletes to "~/Downloads/" without opening Finder
        let fx1 = state.handle_intent(
            UiIntent::ActivateSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen,
                target_item_id: item_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(fx1.is_empty(), "first Enter on partial path must autocomplete, not open");
        assert_eq!(state.active_root_query().unwrap().1, "~/Downloads/");

        // 3a. Non-empty dir whose row 0 is a file: second Enter opens /tmp/Downloads
        let (ticket2, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket2,
            vec![file_row(
                "report.pdf",
                "~/Downloads/report.pdf",
                "/tmp/Downloads/report.pdf"
            )],
        ));
        let (vgen2, child_id) = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[0].id.clone()),
            _ => panic!("expected list"),
        };
        let fx2 = state.handle_intent(
            UiIntent::ActivateSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen2,
                target_item_id: child_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        assert!(fx2.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction { plugin_id, action_id, payload, .. }
                if plugin_id.as_str() == "builtin.files"
                    && action_id.0 == "open"
                    && payload.get("path").map(String::as_str) == Some("/tmp/Downloads")
        )));

        // 3b. Empty dir: SubmitCurrentPath opens /tmp/Downloads
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "~/Downlo".into(),
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        let (ticket3, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket3,
            vec![dir_row("Downloads", "~/Downloads", "/tmp/Downloads")],
        ));
        let (vgen3, item_id3) = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[0].id.clone()),
            _ => panic!("expected list"),
        };
        assert!(state
            .handle_intent(
                UiIntent::ActivateSelection {
                    session_id: sid,
                    frame_id: fid,
                    view_gen: vgen3,
                    target_item_id: item_id3,
                    action_id: ActionId("open".into()),
                },
                SimInstant(6),
                SimWallTime(1000),
            )
            .is_empty());
        let vgen_empty = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => {
                assert!(sections.is_empty(), "path mode must suppress fallback commands");
                view_gen
            }
            _ => panic!("expected list"),
        };
        let fx_empty = state.handle_intent(
            UiIntent::SubmitCurrentPath {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen_empty,
            },
            SimInstant(7),
            SimWallTime(1000),
        );
        assert!(fx_empty.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction { plugin_id, action_id, payload, .. }
                if plugin_id.as_str() == "builtin.files"
                    && action_id.0 == "open"
                    && payload.get("path").map(String::as_str) == Some("/tmp/Downloads")
        )));

        // 4. Moving selection clears completed_dir_path so Enter opens the selected file instead
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "~/Downlo".into(),
            },
            SimInstant(8),
            SimWallTime(1000),
        );
        let (ticket4, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket4,
            vec![dir_row("Downloads", "~/Downloads", "/tmp/Downloads")],
        ));
        let (vgen4, item_id4) = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[0].id.clone()),
            _ => panic!("expected list"),
        };
        state.handle_intent(
            UiIntent::ActivateSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen4,
                target_item_id: item_id4,
                action_id: ActionId("open".into()),
            },
            SimInstant(9),
            SimWallTime(1000),
        );
        let (ticket5, _) = state.active_root_query().unwrap();
        assert!(state.set_root_file_results(
            ticket5,
            vec![
                file_row("a.txt", "~/Downloads/a.txt", "/tmp/Downloads/a.txt"),
                file_row("b.txt", "~/Downloads/b.txt", "/tmp/Downloads/b.txt"),
            ],
        ));
        let (vgen5, second_id) = match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                view_gen, sections, ..
            } => (view_gen, sections[0].items[1].id.clone()),
            _ => panic!("expected list"),
        };
        state.handle_intent(
            UiIntent::MoveSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen5,
                delta: 1,
            },
            SimInstant(10),
            SimWallTime(1000),
        );
        let fx_moved = state.handle_intent(
            UiIntent::ActivateSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen5,
                target_item_id: second_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(11),
            SimWallTime(1000),
        );
        assert!(fx_moved.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction { payload, .. }
                if payload.get("path").map(String::as_str) == Some("/tmp/Downloads/b.txt")
        )));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn escape_leaving_clipboard_history_clears_toast_while_detail_pop_preserves_it() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let clip_pid = PluginId::new("builtin.clipboard");
        state
            .plugins
            .register(test_manifest("builtin.clipboard"), true, 5)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();

        state.show_private_list(clip_pid.clone(), vec![]);
        state.show_toast(
            ToastStyle::Info,
            "Memory only · cleared on lock",
            None,
        );
        assert!(state.snapshot().toast.is_some());

        // Pushing View Full Text (Detail) and pressing Esc back to Clipboard History keeps toast
        state.push_detail(clip_pid, "Full Text".into(), "secret".into(), vec![]);
        state.handle_intent(
            UiIntent::Escape { session_id: sid },
            SimInstant(2),
            SimWallTime(1000),
        );
        assert!(
            state.snapshot().toast.is_some(),
            "closing Detail back to Clipboard History must keep toast"
        );

        // Pressing Esc to pop Clipboard History back to root clears toast
        state.handle_intent(
            UiIntent::Escape { session_id: sid },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(
            state.snapshot().toast.is_none(),
            "leaving Clipboard History to root must clear toast"
        );
        assert!(state.assert_invariants().is_ok());
    }

    mod lifecycle;

    proptest! {
        #[test]
        fn proptest_invariants_hold_under_random_ui_sequences(
            ops in prop::collection::vec(0u8..8, 1..60)
        ) {
            let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
            let mut state = LauncherState::new(cfg, BackendCapabilities::all());
            let pid = PluginId::new("builtin.apps");
            state.configure_plugins([test_manifest("builtin.apps")], &HashMap::new()).unwrap();
            state.set_plugin_entries(
                &pid,
                vec![
                    CatalogEntry {
                        stable_key: StableCommandKey::new("builtin.apps", "safari"),
                        plugin_id: pid.clone(),
                        title: "Safari".into(),
                        subtitle: Some("/Applications/Safari.app".into()),
                        keywords: vec!["browser".into()],
                        icon: IconSpec::Emoji("🧭".into()),
                        category: "Application".into(),
                        priority: 10,
                        actions: vec![ActionNode {
                            id: ActionId("open".into()),
                            title: "Open".into(),
                            shortcut: Some("Enter".into()),
                            destructive: false,
                            section: None,
                        }],
                        payload: BTreeMap::new(),
                    },
                ],
                SimWallTime(1000),
            ).unwrap();

            let mut t = 1000u64;
            for op in ops {
                t += 300;
                let snap = state.snapshot();
                match op {
                    0 => { state.show(None, SimInstant(t), SimWallTime(t as i64)); }
                    1 => { state.hide(false, SimInstant(t)); }
                    2 => {
                        if let (Some(sid), Some(ViewNode::List { frame_id, .. })) = (snap.session_id, snap.active_view) {
                            state.handle_intent(UiIntent::QueryChanged { session_id: sid, frame_id, query: "saf".into() }, SimInstant(t), SimWallTime(t as i64));
                        }
                    }
                    3 => {
                        if let (Some(sid), Some(ViewNode::List { frame_id, view_gen, .. })) = (snap.session_id, snap.active_view) {
                            state.handle_intent(UiIntent::MoveSelection { session_id: sid, frame_id, view_gen, delta: 1 }, SimInstant(t), SimWallTime(t as i64));
                        }
                    }
                    4 => {
                        if let (Some(sid), Some(ViewNode::List { frame_id, .. })) = (snap.session_id, snap.active_view) {
                            state.handle_intent(UiIntent::ToggleActionPanel { session_id: sid, frame_id }, SimInstant(t), SimWallTime(t as i64));
                        }
                    }
                    5 => {
                        if let Some(sid) = snap.session_id {
                            state.handle_intent(UiIntent::Escape { session_id: sid }, SimInstant(t), SimWallTime(t as i64));
                        }
                    }
                    6 => { state.on_session_locked(); }
                    _ => { state.on_session_unlocked(); }
                }
                prop_assert!(state.assert_invariants().is_ok());
            }
        }
    }
}
