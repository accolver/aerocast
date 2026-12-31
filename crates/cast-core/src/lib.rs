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
    ActionId, ActionNode, ActionPanelModel, ConfirmFocus, ConfirmationDialogModel, DetailPane,
    EmptyState, FormField, FormFieldKind, FrameId, HudModel, ItemId, ListFilter, ListItem,
    ListSection, MetadataEntry, QueryGen, SessionId, StableCommandKey, ToastModel, ToastStyle,
    UiIntent, UiSnapshot, ViewGen, ViewNode,
};
use slotmap::{new_key_type, Key, SlotMap};
use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use thiserror::Error;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

mod catalog;
mod clipboard;
mod favorites;
mod private_list;
pub use private_list::PrivateRow;
mod registry;
mod search_history;
mod search_view;
mod shortcut_editor;
mod scope;
mod suggestions;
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
    RecordCalculation { expression: String, value: String },
    SaveFavorites(Vec<String>),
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
    SubmitPluginForm {
        plugin_id: PluginId,
        stable_key: StableCommandKey,
        action_id: Option<ActionId>,
        frame_id: FrameId,
        values: BTreeMap<String, String>,
    },
    ExtensionQueryChanged {
        plugin_id: PluginId,
        frame_id: FrameId,
        query_gen: QueryGen,
        query: String,
    },
    ExtensionSelectionChanged {
        plugin_id: PluginId,
        frame_id: FrameId,
        view_gen: ViewGen,
        index: usize,
    },
    ExtensionAlertConfirmed,
    ExtensionFilterChanged {
        plugin_id: PluginId,
        frame_id: FrameId,
        filter_id: String,
    },
    ExtensionActivate {
        plugin_id: PluginId,
        frame_id: FrameId,
        target_item_id: Option<ItemId>,
        action_id: ActionId,
    },
    ExtensionFormSubmit {
        plugin_id: PluginId,
        frame_id: FrameId,
        values: BTreeMap<String, String>,
    },
    ExtensionPopView {
        plugin_id: PluginId,
        frame_id: FrameId,
    },
    TriggerConfetti,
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
    List {
        search_placeholder: String,
        query: String,
        is_loading: bool,
        sections: Vec<ListSection>,
        detail_pane: Option<DetailPane>,
        empty_state: Option<EmptyState>,
        filter: Option<ListFilter>,
    },
    Grid {
        search_placeholder: String,
        query: String,
        columns: u8,
        is_loading: bool,
        all_sections: Vec<ListSection>,
        sections: Vec<ListSection>,
        empty_state: Option<EmptyState>,
        filter: Option<ListFilter>,
        payloads: HashMap<ItemId, BTreeMap<String, String>>,
    },
    Detail {
        stable_key: Option<StableCommandKey>,
        payload: BTreeMap<String, String>,
        title: String,
        markdown: String,
        metadata: Vec<MetadataEntry>,
        is_loading: bool,
        actions: Vec<ActionNode>,
    },
    Form {
        stable_key: Option<StableCommandKey>,
        action_id: Option<ActionId>,
        title: String,
        submit_label: String,
        fields: Vec<FormField>,
        focused_index: usize,
        validation_errors: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone)]
struct ViewFrame {
    is_extension: bool,
    search: Option<search_view::Search>,
    private: Option<Vec<PrivateRow>>,
    image_detail_lru: Vec<ItemId>,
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
    theme_picker: Option<cast_protocol::ThemePicker>,
    recorder: Option<cast_protocol::ShortcutRecorder>,
    revision: u64,
    system: HashMap<ActionId, cast_platform::system::SystemAction>,
    filter_query: String,
    all_actions: Vec<ActionNode>,
    filtered_actions: Vec<ActionNode>,
    selected_index: Option<usize>,
    target_item_id: Option<ItemId>,
}

fn initial_action_index(
    actions: &[ActionNode],
    picker: Option<&cast_protocol::ThemePicker>,
) -> Option<usize> {
    // A fixed choice would replace Follow System or custom colors. Require
    // explicit navigation even when the filter leaves just one match.
    if picker.is_some_and(|p| p.current.is_none()) {
        return None;
    }
    picker
        .and_then(|p| p.current.as_ref())
        .and_then(|id| actions.iter().position(|a| a.id == *id))
        .or_else(|| (!actions.is_empty()).then_some(0))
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
        root_query: Option<(SessionId, SimInstant, Zeroizing<String>)>,
    },
    Visible {
        session_id: SessionId,
        origin_app: Option<FrontmostApp>,
        // A pushed view belongs to this activation only if its frame ID matches.
        catalog_target: Option<(FrameId, EntryId, ActionId)>,
        // An explicit shortcut can target a command omitted from compact home.
        pending_command: Option<(FrameId, EntryId, ActionId)>,
        stack: Vec<ViewFrame>,
        action_panel: Option<ActionPanelState>,
        confirmation: Option<ConfirmationState>,
        root_query_completed: bool,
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
    search_history: Option<search_history::Recall>,
    pub capabilities: BackendCapabilities,
    plugins: PluginRegistry,
    entries: SlotMap<EntryId, CatalogEntry>,
    titles: slotmap::SecondaryMap<EntryId, String>,
    by_key: HashMap<StableCommandKey, EntryId>,
    search_index: scope::SearchIndex,
    ranked: Vec<ListItem>,
    inline_results: BTreeMap<PluginId, (QueryGen, InlineProviderResult)>,
    root_file_results: Vec<RootFileRow>,
    root_calendar: Vec<RootFileRow>,
    frecency: HashMap<StableCommandKey, FrecencyRecord>,
    favorites: Vec<StableCommandKey>,
    root_suggestions: HashSet<StableCommandKey>,
    clipboard_index: VecDeque<ClipboardSearchEntry>,
    paste_echo: VecDeque<PasteEchoGuard>,
    echo_key: Zeroizing<[u8; 32]>,
    overlay: OverlayState,
    stashed_form: Option<(SessionId, ViewFrame)>,
    toast: Option<ToastModel>,
    toast_deadline: Option<SimInstant>,
    toast_needs_deadline: bool,
    toast_seq: u64,
    hud: Option<HudModel>,
    pending_hud: Option<String>,
    pending_toast: Option<(ToastStyle, String)>,
    lock_epoch: u64,
    session_locked: bool,
    next_session_id: u64,
    next_frame_id: u64,
    next_view_gen: u64,
    next_query_gen: u64,
    edit_ack: u64,
    /// Only the freshly opened search, or its last transferred edit, may
    /// accept the next queued key from the still-painted root.
    root_typeahead: Option<QueryTicket>,
    next_confirm_gen: u64,
    last_wall_now: SimWallTime,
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

impl QueryTicket {
    pub fn session_id(self) -> SessionId {
        self.session
    }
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
            search_history: None,
            capabilities,
            plugins: PluginRegistry::default(),
            entries: SlotMap::with_key(),
            titles: slotmap::SecondaryMap::new(),
            by_key: HashMap::new(),
            search_index: scope::SearchIndex::default(),
            ranked: Vec::new(),
            inline_results: BTreeMap::new(),
            root_file_results: Vec::new(),
            root_calendar: Vec::new(),
            frecency: HashMap::new(),
            favorites: Vec::new(),
            root_suggestions: HashSet::new(),
            clipboard_index: VecDeque::new(),
            paste_echo: VecDeque::new(),
            echo_key: Zeroizing::default(),
            overlay: OverlayState::Hidden {
                last_blur_hide_at: None,
                root_query: None,
            },
            stashed_form: None,
            toast: None,
            toast_deadline: None,
            toast_needs_deadline: false,
            toast_seq: 0,
            hud: None,
            pending_hud: None,
            pending_toast: None,
            lock_epoch: 0,
            session_locked: false,
            next_session_id: 1,
            next_frame_id: 1,
            next_view_gen: 1,
            next_query_gen: 1,
            edit_ack: 0,
            root_typeahead: None,
            next_confirm_gen: 1,
            last_wall_now: SimWallTime(0),
        }
    }

    pub fn is_visible(&self) -> bool {
        matches!(self.overlay, OverlayState::Visible { .. })
    }

    pub fn lock_epoch(&self) -> u64 {
        self.lock_epoch
    }

    pub fn queue_hidden_feedback(
        &mut self,
        hud: Option<String>,
        toast: Option<(ToastStyle, String)>,
    ) {
        if self.session_locked {
            return;
        }
        if let Some(hud) = hud {
            self.pending_hud = Some(hud);
        }
        if let Some(toast) = toast {
            self.pending_toast = Some(toast);
        }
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
        let OverlayState::Hidden {
            last_blur_hide_at,
            root_query,
        } = &mut self.overlay
        else {
            return true;
        };
        if last_blur_hide_at.is_some_and(|t| now.saturating_duration_since(t) < BLUR_BOUNCE_GUARD_MS) {
            return false;
        }
        // Only retain text, never the previous session's results or query ticket.
        let query = root_query
            .take()
            .filter(|(_, hidden_at, _)| {
                now.saturating_duration_since(*hidden_at) / 1000
                    < self.config.general.clear_query_after_hide_secs
            })
            .map(|(_, _, mut text)| std::mem::take(&mut *text))
            .unwrap_or_default();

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
        if let Some(hud) = self.pending_hud.take() {
            self.show_hud(hud);
        }
        if let Some((style, msg)) = self.pending_toast.take() {
            self.show_toast(style, msg, None);
        }

        self.last_wall_now = wall_now;
        let mut stack = vec![ViewFrame {
            is_extension: false,
            search: None,
            private: None,
            image_detail_lru: Vec::new(),
            filter: None,
            frame_id,
            view_gen,
            query_gen,
            owner_plugin: PluginId::new("core.root"),
            kind: FrameKind::RootSearch {
                query,
                rendered_items: Vec::new(),
            },
            selected_index: None,
            completed_dir_path: None,
        }];
        if let Some((_, mut form_frame)) = self.stashed_form.take() {
            if self.plugins.is_active(&form_frame.owner_plugin) {
                form_frame.frame_id = FrameId(self.next_frame_id);
                self.next_frame_id += 1;
                form_frame.view_gen = ViewGen(self.next_view_gen);
                self.next_view_gen += 1;
                form_frame.query_gen = allocate_query(&mut self.next_query_gen);
                stack.push(form_frame);
            } else {
                zeroize_form_frame(&mut form_frame);
            }
        }
        self.overlay = OverlayState::Visible {
            session_id,
            origin_app,
            catalog_target: None,
            pending_command: None,
            stack,
            action_panel: None,
            confirmation: None,
            root_query_completed: false,
        };
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    pub fn clear_stashed_form(&mut self) {
        if let Some((_, mut frame)) = self.stashed_form.take() {
            zeroize_form_frame(&mut frame);
        }
    }

    pub fn pop_detail_frame(&mut self, session_id: SessionId, frame_id: FrameId) -> bool {
        let popped = if let OverlayState::Visible {
            session_id: cur,
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        {
            if *cur == session_id
                && stack.len() > 1
                && stack.last().is_some_and(|f| {
                    f.frame_id == frame_id && matches!(f.kind, FrameKind::Detail { .. })
                })
            {
                *action_panel = None;
                *confirmation = None;
                if let Some(mut detail) = stack.pop()
                    && let FrameKind::Detail {
                        markdown,
                        metadata,
                        payload,
                        ..
                    } = &mut detail.kind
                {
                    markdown.zeroize();
                    for entry in metadata {
                        entry.value.zeroize();
                    }
                    for val in payload.values_mut() {
                        val.zeroize();
                    }
                    payload.clear();
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        debug_assert!(self.assert_invariants().is_ok());
        popped
    }

    pub fn pop_form_frame(&mut self, session_id: SessionId, frame_id: FrameId) -> bool {
        let popped = if let OverlayState::Visible {
            session_id: cur,
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        {
            if *cur == session_id
                && stack.len() > 1
                && stack.last().is_some_and(|f| {
                    f.frame_id == frame_id && matches!(f.kind, FrameKind::Form { .. })
                })
            {
                *action_panel = None;
                *confirmation = None;
                if let Some(mut form) = stack.pop() {
                    zeroize_form_frame(&mut form);
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        if popped {
            self.clear_stashed_form();
        }
        debug_assert!(self.assert_invariants().is_ok());
        popped
    }

    pub fn set_form_validation_errors(
        &mut self,
        session_id: SessionId,
        frame_id: FrameId,
        errors: BTreeMap<String, String>,
    ) -> bool {
        let OverlayState::Visible {
            session_id: cur,
            stack,
            ..
        } = &mut self.overlay
        else {
            return false;
        };
        if *cur != session_id {
            return false;
        }
        let Some(frame) = stack.last_mut() else {
            return false;
        };
        if frame.frame_id != frame_id {
            return false;
        }
        let FrameKind::Form {
            fields,
            focused_index,
            validation_errors,
            ..
        } = &mut frame.kind
        else {
            return false;
        };
        for err in validation_errors.values_mut() {
            err.zeroize();
        }
        validation_errors.clear();
        let filtered: BTreeMap<String, String> = errors
            .into_iter()
            .filter(|(k, _)| fields.iter().any(|f| f.id == *k))
            .collect();
        if filtered.is_empty() {
            return false;
        }
        if let Some(first_idx) = fields.iter().position(|f| filtered.contains_key(&f.id)) {
            *focused_index = first_idx;
        }
        *validation_errors = filtered;
        self.next_view_gen += 1;
        frame.view_gen = ViewGen(self.next_view_gen);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    pub fn hide(&mut self, blur_triggered: bool, now: SimInstant) {
        self.hide_inner(blur_triggered, true, now);
    }

    /// Hide the overlay after a user-completed action so the next open starts back at home
    /// (empty root search, no stashed form).
    pub fn hide_after_action(&mut self, now: SimInstant) {
        self.hide_inner(false, false, now);
    }

    /// Mark that the user completed an action during the current visible session so a later
    /// dismiss returns them to home unless they edit the root query again.
    pub fn mark_action_completed(&mut self) {
        if let OverlayState::Visible {
            root_query_completed,
            ..
        } = &mut self.overlay
        {
            *root_query_completed = true;
        }
    }

    /// Drop saved hidden state (root query and stashed form) originating from `session_id`
    /// (e.g., when a focus-stealing action triggered `BlurHide` before the worker reported
    /// completion). Does not disturb state belonging to a newer session.
    pub fn clear_saved_state_for_session(&mut self, session_id: SessionId) {
        if let OverlayState::Hidden { root_query, .. } = &mut self.overlay
            && root_query
                .as_ref()
                .is_some_and(|(sid, _, _)| *sid == session_id)
        {
            *root_query = None;
        }
        if self
            .stashed_form
            .as_ref()
            .is_some_and(|(sid, _)| *sid == session_id)
        {
            self.clear_stashed_form();
        }
    }

    fn hide_inner(&mut self, blur_triggered: bool, preserve_state: bool, now: SimInstant) {
        self.ranked.clear();
        self.root_suggestions.clear();
        let root_query = match &mut self.overlay {
            OverlayState::Hidden { root_query, .. } => {
                if preserve_state {
                    root_query.take()
                } else {
                    *root_query = None;
                    None
                }
            }
            OverlayState::Visible {
                session_id,
                stack,
                root_query_completed,
                ..
            } => {
                let at_root = stack.len() == 1;
                let completed = *root_query_completed;
                let sid = *session_id;
                stack.first_mut().and_then(|frame| {
                    let FrameKind::RootSearch { query, .. } = &mut frame.kind else {
                        return None;
                    };
                    let text = Zeroizing::new(std::mem::take(query));
                    (preserve_state
                        && !completed
                        && at_root
                        && !text.is_empty()
                        && self.config.general.clear_query_after_hide_secs != 0)
                        .then_some((sid, now, text))
                })
            }
        };
        if !preserve_state {
            self.clear_stashed_form();
        }
        let prev = std::mem::replace(
            &mut self.overlay,
            OverlayState::Hidden {
                last_blur_hide_at: if blur_triggered { Some(now) } else { None },
                root_query,
            },
        );
        if let OverlayState::Visible {
            session_id,
            mut stack,
            ..
        } = prev
        {
            let should_stash = preserve_state
                && stack.last().is_some_and(|frame| {
                    matches!(frame.kind, FrameKind::Form { .. })
                        && !frame.empty_task_form()
                        && !frame.is_extension
                        && frame.private.is_none()
                        && self.plugins.is_active(&frame.owner_plugin)
                });
            if should_stash {
                if let Some(mut form_frame) = stack.pop() {
                    if let FrameKind::Form { fields, validation_errors, .. } = &mut form_frame.kind {
                        for error in validation_errors.values_mut() {
                            error.zeroize();
                        }
                        validation_errors.clear();
                        for field in fields {
                            if matches!(field.kind, FormFieldKind::Password) {
                                field.value.zeroize();
                                field.value.clear();
                            }
                        }
                    }
                    self.clear_stashed_form();
                    self.stashed_form = Some((session_id, form_frame));
                }
            }
            for frame in &mut stack {
                zeroize_form_frame(frame);
            }
        }
        self.inline_results.clear();
        self.purge_root_files();
        self.clear_toast();
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub(crate) fn purge_root_files(&mut self) {
        Self::purge_rows(&mut self.root_file_results);
        Self::purge_rows(&mut self.root_calendar);
    }

    pub(crate) fn purge_rows(rows: &mut Vec<RootFileRow>) {
        for row in rows.iter_mut() {
            row.item.title.zeroize();
            row.item.subtitle.zeroize();
            zeroize_icon(&mut row.item.icon);
            for value in row.payload.values_mut() {
                value.zeroize();
            }
        }
        rows.clear();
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
        self.search_history = None;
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
                    FrameKind::List {
                        query,
                        sections,
                        detail_pane,
                        ..
                    } => {
                        query.zeroize();
                        for item in sections.iter_mut().flat_map(|s| &mut s.items) {
                            item.title.zeroize();
                            item.subtitle.zeroize();
                            zeroize_icon(&mut item.icon);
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
                        payloads.clear();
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
                    CoreEffect::SubmitPluginForm { values, .. }
                    | CoreEffect::ExtensionFormSubmit { values, .. } => {
                        for val in values.values_mut() {
                            val.zeroize();
                        }
                    }
                    CoreEffect::ExtensionQueryChanged { query, .. } => query.zeroize(),
                    _ => {}
                }
            }
        }
        for (_, result) in self.inline_results.values_mut() {
            result.copy_value.zeroize();
            for value in result.action_values.values_mut() {
                value.zeroize();
            }
            result.item.title.zeroize();
            result.item.subtitle.zeroize();
            zeroize_icon(&mut result.item.icon);
        }
        self.purge_root_files();
        self.clear_stashed_form();
        self.clear_toast();
        if let Some(hud) = &mut self.hud {
            hud.message.zeroize();
        }
        if let Some(hud) = &mut self.pending_hud {
            hud.zeroize();
        }
        if let Some((_, msg)) = &mut self.pending_toast {
            msg.zeroize();
        }
        self.pending_hud = None;
        self.pending_toast = None;
        self.ranked.clear();
        self.root_suggestions.clear();
        self.session_locked = true;
        self.lock_epoch += 1;
        self.overlay = OverlayState::Hidden {
            last_blur_hide_at: None,
            root_query: None,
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
        self.toast_deadline = None;
        self.toast_needs_deadline = false;
    }

    pub const TOAST_DURATION_MS: u64 = 3_000;

    pub fn show_toast(
        &mut self,
        style: ToastStyle,
        title: impl Into<String>,
        message: Option<String>,
    ) {
        self.clear_toast();
        self.hud = None;
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toast = Some(ToastModel {
            id: self.toast_seq,
            style,
            title: title.into(),
            message,
            transient: true,
        });
        self.toast_needs_deadline = true;
    }

    pub fn show_transient_toast(
        &mut self,
        style: ToastStyle,
        title: impl Into<String>,
        message: Option<String>,
        now: SimInstant,
    ) {
        self.show_toast(style, title, message);
        self.toast_needs_deadline = false;
        self.toast_deadline = Some(now.saturating_add_ms(Self::TOAST_DURATION_MS));
    }

    pub fn show_reload_toast(&mut self, now: SimInstant) {
        self.show_transient_toast(ToastStyle::Success, "Config reloaded", None, now);
    }

    pub fn toast_deadline(&self) -> Option<SimInstant> {
        self.toast_deadline
    }

    pub fn expire_toast(&mut self, now: SimInstant) -> bool {
        if self.toast_needs_deadline && self.toast.is_some() {
            self.toast_needs_deadline = false;
            self.toast_deadline = Some(now.saturating_add_ms(Self::TOAST_DURATION_MS));
            return false;
        }
        if self.toast_deadline.is_some_and(|deadline| now >= deadline) {
            self.clear_toast();
            true
        } else {
            false
        }
    }

    pub fn show_hud(&mut self, message: impl Into<String>) {
        self.clear_toast();
        self.hud = Some(HudModel {
            message: message.into(),
            icon: None,
        });
    }

    fn can_push_for_plugin(&self, plugin_id: &PluginId) -> bool {
        if self.session_locked {
            return false;
        }
        self.plugins
            .get(plugin_id)
            .is_none_or(|_| self.plugins.is_active(plugin_id))
    }

    pub fn push_detail(
        &mut self,
        owner: PluginId,
        title: String,
        markdown: String,
        metadata: Vec<(String, String)>,
    ) {
        self.push_detail_with_actions(owner, None, title, markdown, metadata, Vec::new(), BTreeMap::new());
    }

    pub fn push_detail_with_actions(
        &mut self,
        owner: PluginId,
        stable_key: Option<StableCommandKey>,
        title: String,
        markdown: String,
        metadata: Vec<(String, String)>,
        actions: Vec<ActionNode>,
        payload: BTreeMap<String, String>,
    ) {
        if let OverlayState::Visible { stack, .. } = &mut self.overlay {
            let frame_id = FrameId(self.next_frame_id);
            self.next_frame_id += 1;
            let view_gen = ViewGen(self.next_view_gen);
            self.next_view_gen += 1;
            let query_gen = allocate_query(&mut self.next_query_gen);
            let resolved_actions = if actions.is_empty() {
                vec![ActionNode {
                    id: ActionId("copy".into()),
                    title: "Copy Content".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }]
            } else {
                actions
            };
            stack.push(ViewFrame {
                is_extension: false,
                search: None,
                private: None,
                image_detail_lru: Vec::new(),
                filter: None,
                frame_id,
                view_gen,
                query_gen,
                owner_plugin: owner,
                kind: FrameKind::Detail {
                    stable_key,
                    payload,
                    title,
                    markdown,
                    metadata: metadata
                        .into_iter()
                        .map(|(label, value)| MetadataEntry { label, value })
                        .collect(),
                    is_loading: false,
                    actions: resolved_actions,
                },
                selected_index: None,
                completed_dir_path: None,
            });
        }
        debug_assert!(self.assert_invariants().is_ok());
    }

    /// Returns the active built-in `Detail` view's cancellation ticket, if any.
    pub fn active_detail_ticket(&self) -> Option<QueryTicket> {
        let OverlayState::Visible {
            session_id, stack, ..
        } = &self.overlay
        else {
            return None;
        };
        let f = stack.last()?;
        if f.is_extension {
            return None;
        }
        matches!(f.kind, FrameKind::Detail { .. }).then_some(QueryTicket {
            session: *session_id,
            frame: f.frame_id,
            generation: f.query_gen,
            epoch: self.lock_epoch,
        })
    }

    /// Returns the active built-in `Detail` view's `(SessionId, FrameId)` pair, if any.
    pub fn active_detail_target(&self) -> Option<(SessionId, FrameId)> {
        self.active_detail_ticket().map(|t| (t.session, t.frame))
    }

    /// Returns the active view's ticket across list, search, grid, and built-in detail views.
    pub fn active_action_ticket(&self) -> Option<QueryTicket> {
        self.active_list_ticket()
            .or_else(|| self.active_grid_query().map(|(t, ..)| t))
            .or_else(|| self.active_detail_ticket())
    }

    /// Push a built-in `Grid` view onto the navigation stack.
    pub fn push_grid_view(
        &mut self,
        plugin_id: PluginId,
        placeholder: String,
        columns: u8,
        initial_search: String,
        filter: Option<ListFilter>,
    ) -> Option<FrameId> {
        if !self.can_push_for_plugin(&plugin_id) {
            return None;
        }
        let OverlayState::Visible {
            stack,
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return None;
        };
        *action_panel = None;
        let frame_id = FrameId(self.next_frame_id);
        self.next_frame_id += 1;
        let view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        let query_gen = allocate_query(&mut self.next_query_gen);
        stack.push(ViewFrame {
            is_extension: false,
            search: None,
            private: None,
            image_detail_lru: Vec::new(),
            filter: None,
            frame_id,
            view_gen,
            query_gen,
            owner_plugin: plugin_id,
            kind: FrameKind::Grid {
                search_placeholder: placeholder,
                query: initial_search,
                columns: columns.clamp(2, 8),
                is_loading: false,
                all_sections: Vec::new(),
                sections: Vec::new(),
                empty_state: None,
                filter,
                payloads: HashMap::new(),
            },
            selected_index: None,
            completed_dir_path: None,
        });
        debug_assert!(self.assert_invariants().is_ok());
        Some(frame_id)
    }

    /// Populate or update the sections of a built-in `Grid` frame, applying active query/filter.
    pub fn set_grid_sections(
        &mut self,
        frame_id: FrameId,
        sections: Vec<ListSection>,
        is_loading: bool,
    ) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(frame) = stack
            .iter_mut()
            .rev()
            .find(|f| f.frame_id == frame_id && !f.is_extension)
        else {
            return false;
        };
        let FrameKind::Grid {
            query,
            is_loading: loading,
            all_sections,
            sections: rendered,
            filter,
            ..
        } = &mut frame.kind
        else {
            return false;
        };
        let prev_selected = frame
            .selected_index
            .and_then(|i| section_item_at(rendered, i))
            .map(|it| it.id.clone());
        *loading = is_loading;
        *all_sections = sections;
        *rendered = filter_grid_sections(all_sections, query, filter.as_ref());
        let total = section_item_count(rendered);
        frame.selected_index = if total == 0 {
            None
        } else {
            prev_selected
                .and_then(|id| section_item_index(rendered, &id))
                .or(Some(0))
        };
        self.next_view_gen += 1;
        frame.view_gen = ViewGen(self.next_view_gen);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    /// Attach optional per-item action payloads to a built-in `Grid` frame.
    pub fn set_grid_item_payloads(
        &mut self,
        frame_id: FrameId,
        new_payloads: HashMap<ItemId, BTreeMap<String, String>>,
    ) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(frame) = stack
            .iter_mut()
            .rev()
            .find(|f| f.frame_id == frame_id && !f.is_extension)
        else {
            return false;
        };
        if let FrameKind::Grid { payloads, .. } = &mut frame.kind {
            *payloads = new_payloads;
            return true;
        }
        false
    }

    /// Set custom empty state on a built-in `Grid` frame.
    pub fn set_grid_empty_state(
        &mut self,
        frame_id: FrameId,
        empty_state: Option<EmptyState>,
    ) -> bool {
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(frame) = stack
            .iter_mut()
            .rev()
            .find(|f| f.frame_id == frame_id && !f.is_extension)
        else {
            return false;
        };
        if let FrameKind::Grid {
            empty_state: slot, ..
        } = &mut frame.kind
        {
            *slot = empty_state;
            self.next_view_gen += 1;
            frame.view_gen = ViewGen(self.next_view_gen);
            return true;
        }
        false
    }

    /// Returns the active built-in `Grid` query ticket, owner, query, and selected filter ID.
    pub fn active_grid_query(&self) -> Option<(QueryTicket, &PluginId, &str, Option<&str>)> {
        let OverlayState::Visible {
            session_id, stack, ..
        } = &self.overlay
        else {
            return None;
        };
        let f = stack.last()?;
        if f.is_extension {
            return None;
        }
        let FrameKind::Grid { query, filter, .. } = &f.kind else {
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
            query.as_str(),
            filter.as_ref().map(|lf| lf.selected.as_str()),
        ))
    }

    /// Push a built-in `Form` view onto the navigation stack.
    pub fn push_form_view(
        &mut self,
        plugin_id: PluginId,
        stable_key: StableCommandKey,
        title: String,
        submit_label: String,
        fields: Vec<FormField>,
    ) -> Option<FrameId> {
        self.push_action_form(plugin_id, stable_key, None, title, submit_label, fields)
    }

    pub fn push_action_form(
        &mut self,
        plugin_id: PluginId,
        stable_key: StableCommandKey,
        action_id: Option<ActionId>,
        title: String,
        submit_label: String,
        fields: Vec<FormField>,
    ) -> Option<FrameId> {
        if !self.can_push_for_plugin(&plugin_id) {
            return None;
        }
        let OverlayState::Visible {
            stack,
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return None;
        };
        *action_panel = None;
        let frame_id = FrameId(self.next_frame_id);
        self.next_frame_id += 1;
        let view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        let query_gen = allocate_query(&mut self.next_query_gen);
        stack.push(ViewFrame {
            is_extension: false,
            search: None,
            private: None,
            image_detail_lru: Vec::new(),
            filter: None,
            frame_id,
            view_gen,
            query_gen,
            owner_plugin: plugin_id,
            kind: FrameKind::Form {
                stable_key: Some(stable_key),
                action_id,
                title,
                submit_label,
                fields,
                focused_index: 0,
                validation_errors: BTreeMap::new(),
            },
            selected_index: None,
            completed_dir_path: None,
        });
        debug_assert!(self.assert_invariants().is_ok());
        Some(frame_id)
    }

    pub fn active_extension_frame(&self) -> Option<(&PluginId, FrameId)> {
        let OverlayState::Visible { stack, .. } = &self.overlay else { return None };
        let frame = stack.last()?;
        frame.is_extension.then_some((&frame.owner_plugin, frame.frame_id))
    }

    pub fn visible_session(&self) -> Option<SessionId> {
        match &self.overlay {
            OverlayState::Visible { session_id, .. } => Some(*session_id),
            OverlayState::Hidden { .. } => None,
        }
    }

    pub fn has_extension_frame(&self, plugin: &PluginId, id: FrameId) -> bool {
        matches!(&self.overlay, OverlayState::Visible { stack, .. }
            if stack.iter().any(|f| f.is_extension && &f.owner_plugin == plugin && f.frame_id == id))
    }

    pub fn pending_extension_alert(&self) -> Option<u64> {
        match &self.overlay {
            OverlayState::Visible { confirmation: Some(ConfirmationState {
                confirm_gen, pending_effect: CoreEffect::ExtensionAlertConfirmed, ..
            }), .. } => Some(*confirm_gen),
            _ => None,
        }
    }

    /// Push an external extension-owned view frame (`List`, `Grid`, `Detail`, or `Form`).
    pub fn push_extension_view(&mut self, plugin_id: PluginId, view: ViewNode) -> Option<FrameId> {
        if !self.can_push_for_plugin(&plugin_id) {
            return None;
        }
        let OverlayState::Visible {
            stack,
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return None;
        };
        *action_panel = None;
        let frame_id = FrameId(self.next_frame_id);
        self.next_frame_id += 1;
        let view_gen = ViewGen(self.next_view_gen);
        self.next_view_gen += 1;
        let query_gen = allocate_query(&mut self.next_query_gen);
        let (kind, selected_index) = view_node_to_frame(view);
        stack.push(ViewFrame {
            is_extension: true,
            search: None,
            private: None,
            image_detail_lru: Vec::new(),
            filter: None,
            frame_id,
            view_gen,
            query_gen,
            owner_plugin: plugin_id,
            kind,
            selected_index,
            completed_dir_path: None,
        });
        debug_assert!(self.assert_invariants().is_ok());
        Some(frame_id)
    }

    /// Update an existing external extension-owned view frame in place.
    pub fn update_extension_view(
        &mut self,
        plugin_id: impl Borrow<PluginId>,
        frame_id: FrameId,
        view: ViewNode,
    ) -> bool {
        let plugin_id = plugin_id.borrow();
        if !self.can_push_for_plugin(plugin_id) {
            return false;
        }
        let OverlayState::Visible { stack, .. } = &mut self.overlay else {
            return false;
        };
        let Some(frame) = stack
            .iter_mut()
            .rev()
            .find(|f| f.is_extension && &f.owner_plugin == plugin_id && f.frame_id == frame_id)
        else {
            return false;
        };

        let prev_selected_id = match &frame.kind {
            FrameKind::List { sections, .. } | FrameKind::Grid { sections, .. } => frame
                .selected_index
                .and_then(|i| section_item_at(sections, i))
                .map(|it| it.id.clone()),
            _ => None,
        };
        let prev_filter_sel = match &frame.kind {
            FrameKind::List {
                filter: Some(f), ..
            }
            | FrameKind::Grid {
                filter: Some(f), ..
            } => Some(f.selected.clone()),
            _ => None,
        };
        let prev_form_focus = match &frame.kind {
            FrameKind::Form { focused_index, .. } => Some(*focused_index),
            _ => None,
        };

        let (mut next_kind, mut next_sel) = view_node_to_frame(view);
        match &mut next_kind {
            FrameKind::List {
                sections,
                filter,
                ..
            }
            | FrameKind::Grid {
                sections,
                filter,
                ..
            } => {
                if let Some(lf) = filter.as_mut() {
                    if lf.selected.is_empty() {
                        if let Some(prev_sel) = prev_filter_sel {
                            if lf.options.iter().any(|o| o.id == prev_sel) {
                                lf.selected = prev_sel;
                            }
                        }
                    }
                }
                let total = section_item_count(sections);
                next_sel = if total == 0 {
                    None
                } else {
                    prev_selected_id
                        .and_then(|id| section_item_index(sections, &id))
                        .or(next_sel)
                        .map(|i| i.min(total - 1))
                        .or(Some(0))
                };
            }
            FrameKind::Form {
                fields,
                focused_index,
                ..
            } => {
                if let Some(prev_idx) = prev_form_focus {
                    if *focused_index == 0 && !fields.is_empty() {
                        *focused_index = prev_idx.min(fields.len() - 1);
                    }
                }
            }
            _ => {}
        }

        frame.kind = next_kind;
        frame.selected_index = next_sel;
        self.next_view_gen += 1;
        frame.view_gen = ViewGen(self.next_view_gen);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    /// Pop the top view frame if stack depth > 1 (never violates `I1`).
    pub fn pop_view(&mut self) -> bool {
        let mut popped_to_root = false;
        let popped = if let OverlayState::Visible {
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        {
            if stack.len() <= 1 {
                false
            } else {
                *action_panel = None;
                *confirmation = None;
                if let Some(mut popped_frame) = stack.pop() {
                    zeroize_form_frame(&mut popped_frame);
                }
                popped_to_root = stack.len() == 1;
                true
            }
        } else {
            false
        };
        if popped_to_root {
            self.clear_toast();
        }
        debug_assert!(self.assert_invariants().is_ok());
        popped
    }

    /// Pop all pushed frames back to root search, optionally clearing the root search query.
    pub fn pop_to_root(&mut self, clear_query: bool) -> bool {
        let mut popped = false;
        let mut need_recompute = false;
        if let OverlayState::Visible {
            stack,
            action_panel,
            confirmation,
            ..
        } = &mut self.overlay
        {
            popped = stack.len() > 1;
            *action_panel = None;
            *confirmation = None;
            for mut popped_frame in stack.drain(1..) {
                zeroize_form_frame(&mut popped_frame);
            }
            if clear_query {
                if let Some(root) = stack.first_mut() {
                    root.completed_dir_path = None;
                    if let FrameKind::RootSearch { query, .. } = &mut root.kind {
                        if !query.is_empty() {
                            query.zeroize();
                            root.query_gen = allocate_query(&mut self.next_query_gen);
                            need_recompute = true;
                        }
                    }
                }
            }
        }
        if popped {
            self.clear_toast();
        }
        if need_recompute {
            self.inline_results.clear();
            self.purge_root_files();
            self.recompute_root_items(self.last_wall_now);
        }
        debug_assert!(self.assert_invariants().is_ok());
        popped || need_recompute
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
        self.last_wall_now = wall_now;
        if self.session_locked {
            return effects;
        }
        if matches!(&self.overlay, OverlayState::Visible { action_panel: Some(panel), .. } if panel.recorder.is_some())
            && !matches!(intent, UiIntent::Escape { .. } | UiIntent::BlurHide | UiIntent::EditShortcut { .. })
        {
            return effects;
        }
        if self.handle_search_input(&intent) {
            return effects;
        }

        match intent {
            UiIntent::EditShortcut { session_id, revision, edit } => {
                return self.edit_shortcut(session_id, revision, edit).into_iter().collect();
            }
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
                    if *active != session_id
                        || frame.frame_id != frame_id
                        || frame.view_gen != view_gen
                    {
                        return effects;
                    }
                    match &frame.kind {
                        FrameKind::List { sections, .. } | FrameKind::Grid { sections, .. } => {
                            if frame
                                .selected_index
                                .and_then(|i| section_item_at(sections, i))
                                .is_none_or(|item| item.id != target_item_id)
                            {
                                return effects;
                            }
                            (None, None)
                        }
                        FrameKind::RootSearch {
                            query,
                            rendered_items,
                        } => {
                            if frame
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
                                if open_completed.is_none() {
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
                        }
                        _ => return effects,
                    }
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
            UiIntent::ReplaceQuery { session_id, frame_id, panel_revision, serial, expected, query, typed } => {
                let OverlayState::Visible {
                    session_id: active, stack, action_panel, confirmation: None, ..
                } = &self.overlay else { return effects };
                if session_id != *active || serial <= self.edit_ack {
                    return effects;
                }
                // Acknowledge even a rejected replacement so the next snapshot
                // can retire optimistic input rather than pinning stale text.
                let consecutive = self.edit_ack.checked_add(1) == Some(serial);
                self.edit_ack = serial;
                let transfer = self.root_typeahead.take();
                let Some(frame) = stack.last() else { return effects };
                if frame_id != frame.frame_id {
                    // Preserve type-ahead across opening a search command, but
                    // never transfer a selection/replacement to another frame.
                    if typed && consecutive && panel_revision.is_none() && action_panel.is_none()
                        && let [parent, child] = stack.as_slice()
                        && parent.frame_id == frame_id
                        && let FrameKind::RootSearch { query: prefix, .. } = &parent.kind
                        && let Some((ticket, _, current)) = self.active_search()
                        && transfer == Some(ticket)
                        && expected.strip_prefix(prefix) == Some(current)
                        && query.strip_prefix(&expected).is_some_and(|s| !s.is_empty())
                    {
                        let next = &query[prefix.len()..];
                        let effects = self.handle_intent(UiIntent::QueryChanged {
                            session_id, frame_id: child.frame_id, query: next.into(),
                        }, now, wall_now);
                        self.root_typeahead = self.active_search()
                            .filter(|(_, _, applied)| *applied == next)
                            .map(|(ticket, ..)| ticket);
                        return effects;
                    }
                    return effects;
                }
                let change = match (action_panel, panel_revision) {
                    (Some(ap), Some(revision)) if ap.revision == revision && ap.filter_query == expected =>
                        UiIntent::ActionPanelQueryChanged { session_id, query },
                    (None, None) => {
                        let (FrameKind::RootSearch { query: current, .. }
                            | FrameKind::List { query: current, .. }
                            | FrameKind::Grid { query: current, .. }) = &frame.kind else { return effects };
                        if *current != expected { return effects; }
                        UiIntent::QueryChanged { session_id, frame_id, query }
                    }
                    _ => return effects,
                };
                return self.handle_intent(change, now, wall_now);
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
                        FrameKind::RootSearch { query, .. }
                        | FrameKind::List { query, .. }
                        | FrameKind::Grid { query, .. } => query.clone(),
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
                        FrameKind::RootSearch { query, .. }
                        | FrameKind::List { query, .. }
                        | FrameKind::Grid { query, .. } => query.clone(),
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
                if !self.cycle_list_filter(session_id, frame_id) {
                    if let OverlayState::Visible {
                        session_id: active,
                        stack,
                        action_panel: None,
                        confirmation: None,
                        ..
                    } = &mut self.overlay
                    {
                        if *active == session_id {
                            if let Some(frame) = stack.last_mut() {
                                if frame.frame_id == frame_id {
                                    let next_filter_id = match &mut frame.kind {
                                        FrameKind::List {
                                            filter: Some(lf), ..
                                        } => {
                                            if !lf.options.is_empty() {
                                                let cur = lf
                                                    .options
                                                    .iter()
                                                    .position(|o| o.id == lf.selected)
                                                    .unwrap_or(0);
                                                let next = (cur + 1) % lf.options.len();
                                                lf.selected = lf.options[next].id.clone();
                                                Some(lf.selected.clone())
                                            } else {
                                                None
                                            }
                                        }
                                        FrameKind::Grid {
                                            query,
                                            all_sections,
                                            sections,
                                            filter: Some(lf),
                                            ..
                                        } => {
                                            if !lf.options.is_empty() {
                                                let cur = lf
                                                    .options
                                                    .iter()
                                                    .position(|o| o.id == lf.selected)
                                                    .unwrap_or(0);
                                                let next = (cur + 1) % lf.options.len();
                                                lf.selected = lf.options[next].id.clone();
                                                if !frame.is_extension {
                                                    let prev_id = frame
                                                        .selected_index
                                                        .and_then(|i| section_item_at(sections, i))
                                                        .map(|it| it.id.clone());
                                                    *sections = filter_grid_sections(
                                                        all_sections,
                                                        query,
                                                        Some(lf),
                                                    );
                                                    let total = section_item_count(sections);
                                                    frame.selected_index = if total == 0 {
                                                        None
                                                    } else {
                                                        prev_id
                                                            .and_then(|id| {
                                                                section_item_index(sections, &id)
                                                            })
                                                            .or(Some(0))
                                                    };
                                                }
                                                Some(lf.selected.clone())
                                            } else {
                                                None
                                            }
                                        }
                                        _ => None,
                                    };
                                    if let Some(fid) = next_filter_id {
                                        self.next_view_gen += 1;
                                        frame.view_gen = ViewGen(self.next_view_gen);
                                        if frame.is_extension {
                                            effects.push(CoreEffect::ExtensionFilterChanged {
                                                plugin_id: frame.owner_plugin.clone(),
                                                frame_id: frame.frame_id,
                                                filter_id: fid,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::SetListFilter {
                session_id,
                frame_id,
                filter_id,
            } => {
                if !self.set_list_filter(session_id, frame_id, &filter_id) {
                    if let OverlayState::Visible {
                        session_id: active,
                        stack,
                        action_panel: None,
                        confirmation: None,
                        ..
                    } = &mut self.overlay
                    {
                        if *active == session_id {
                            if let Some(frame) = stack.last_mut() {
                                if frame.frame_id == frame_id {
                                    let updated = match &mut frame.kind {
                                        FrameKind::List {
                                            filter: Some(lf), ..
                                        } => {
                                            if lf.selected != filter_id
                                                && lf.options.iter().any(|o| o.id == filter_id)
                                            {
                                                lf.selected = filter_id.clone();
                                                true
                                            } else {
                                                false
                                            }
                                        }
                                        FrameKind::Grid {
                                            query,
                                            all_sections,
                                            sections,
                                            filter: Some(lf),
                                            ..
                                        } => {
                                            if lf.selected != filter_id
                                                && lf.options.iter().any(|o| o.id == filter_id)
                                            {
                                                lf.selected = filter_id.clone();
                                                if !frame.is_extension {
                                                    let prev_id = frame
                                                        .selected_index
                                                        .and_then(|i| section_item_at(sections, i))
                                                        .map(|it| it.id.clone());
                                                    *sections = filter_grid_sections(
                                                        all_sections,
                                                        query,
                                                        Some(lf),
                                                    );
                                                    let total = section_item_count(sections);
                                                    frame.selected_index = if total == 0 {
                                                        None
                                                    } else {
                                                        prev_id
                                                            .and_then(|id| {
                                                                section_item_index(sections, &id)
                                                            })
                                                            .or(Some(0))
                                                    };
                                                }
                                                true
                                            } else {
                                                false
                                            }
                                        }
                                        _ => false,
                                    };
                                    if updated {
                                        self.next_view_gen += 1;
                                        frame.view_gen = ViewGen(self.next_view_gen);
                                        if frame.is_extension {
                                            effects.push(CoreEffect::ExtensionFilterChanged {
                                                plugin_id: frame.owner_plugin.clone(),
                                                frame_id: frame.frame_id,
                                                filter_id,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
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
                    } else if let Some(frame) = stack.last_mut() {
                        let cleared_query = match &mut frame.kind {
                            FrameKind::RootSearch { query, .. } => {
                                frame.completed_dir_path = None;
                                if !query.is_empty()
                                    && self.config.general.escape_behavior == cast_config::EscapeBehavior::Clear
                                {
                                    query.zeroize();
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    need_recompute = true;
                                    true
                                } else {
                                    false
                                }
                            }
                            FrameKind::List { query, .. } => {
                                if !query.is_empty() {
                                    query.zeroize();
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    self.next_view_gen += 1;
                                    frame.view_gen = ViewGen(self.next_view_gen);
                                    if frame.is_extension {
                                        effects.push(CoreEffect::ExtensionQueryChanged {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            query_gen: frame.query_gen,
                                            query: String::new(),
                                        });
                                    }
                                    true
                                } else {
                                    false
                                }
                            }
                            FrameKind::Grid {
                                query,
                                all_sections,
                                sections,
                                filter,
                                ..
                            } => {
                                if !query.is_empty() {
                                    query.zeroize();
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    self.next_view_gen += 1;
                                    frame.view_gen = ViewGen(self.next_view_gen);
                                    if frame.is_extension {
                                        effects.push(CoreEffect::ExtensionQueryChanged {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            query_gen: frame.query_gen,
                                            query: String::new(),
                                        });
                                    } else {
                                        let prev_id = frame
                                            .selected_index
                                            .and_then(|i| section_item_at(sections, i))
                                            .map(|it| it.id.clone());
                                        *sections = filter_grid_sections(
                                            all_sections,
                                            query,
                                            filter.as_ref(),
                                        );
                                        let total = section_item_count(sections);
                                        frame.selected_index = if total == 0 {
                                            None
                                        } else {
                                            prev_id
                                                .and_then(|id| section_item_index(sections, &id))
                                                .or(Some(0))
                                        };
                                    }
                                    true
                                } else {
                                    false
                                }
                            }
                            FrameKind::Detail { .. } | FrameKind::Form { .. } => false,
                        };
                        if !cleared_query {
                            if stack.len() > 1 {
                                if let Some(mut popped) = stack.pop() {
                                    if popped.is_extension {
                                        effects.push(CoreEffect::ExtensionPopView {
                                            plugin_id: popped.owner_plugin.clone(),
                                            frame_id: popped.frame_id,
                                        });
                                    }
                                    zeroize_form_frame(&mut popped);
                                }
                                if stack.len() == 1 {
                                    popped_to_root = true;
                                }
                            } else {
                                should_hide = true;
                            }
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
                let mut root_changed = false;
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel,
                    confirmation,
                    root_query_completed,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid != session_id || confirmation.is_some() || action_panel.is_some() {
                        return effects;
                    }
                    let at_root = stack.len() == 1;
                    if let Some(frame) = stack.last_mut() {
                        if frame.frame_id == frame_id {
                            frame.completed_dir_path = None;
                            match &mut frame.kind {
                                FrameKind::RootSearch { query: q, .. } => {
                                    // Reset on edits, not on late provider updates after navigation.
                                    if *q != query {
                                        frame.selected_index = None;
                                    }
                                    q.zeroize();
                                    *q = query;
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    if at_root {
                                        *root_query_completed = false;
                                    }
                                    root_changed = true;
                                }
                                FrameKind::List { query: q, .. } => {
                                    if *q != query {
                                        frame.selected_index = frame.selected_index.map(|_| 0);
                                    }
                                    q.zeroize();
                                    *q = query.clone();
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    self.next_view_gen += 1;
                                    frame.view_gen = ViewGen(self.next_view_gen);
                                    if frame.is_extension {
                                        effects.push(CoreEffect::ExtensionQueryChanged {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            query_gen: frame.query_gen,
                                            query,
                                        });
                                    }
                                }
                                FrameKind::Grid {
                                    query: q,
                                    all_sections,
                                    sections,
                                    filter,
                                    ..
                                } => {
                                    q.zeroize();
                                    *q = query.clone();
                                    frame.query_gen = allocate_query(&mut self.next_query_gen);
                                    self.next_view_gen += 1;
                                    frame.view_gen = ViewGen(self.next_view_gen);
                                    if frame.is_extension {
                                        effects.push(CoreEffect::ExtensionQueryChanged {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            query_gen: frame.query_gen,
                                            query,
                                        });
                                    } else {
                                        *sections = filter_grid_sections(
                                            all_sections,
                                            q,
                                            filter.as_ref(),
                                        );
                                        frame.selected_index = (section_item_count(sections) > 0).then_some(0);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                if root_changed && !self.filter_private_list() {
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
                if delta == -1 && let Some(query) = self.recall_search(session_id, frame_id, view_gen) {
                    return self.handle_intent(UiIntent::QueryChanged {
                        session_id, frame_id, query,
                    }, now, wall_now);
                }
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
                            let previous = frame.selected_index;
                            match &frame.kind {
                                FrameKind::RootSearch { rendered_items, .. } => {
                                    frame.selected_index = move_bounded_index(
                                        frame.selected_index,
                                        rendered_items.len(),
                                        delta,
                                    );
                                }
                                FrameKind::List { sections, .. } => {
                                    let len = section_item_count(sections);
                                    frame.selected_index =
                                        move_bounded_index(frame.selected_index, len, delta);
                                }
                                FrameKind::Grid { sections, .. } => {
                                    let len = section_item_count(sections);
                                    frame.selected_index =
                                        move_grid_index(frame.selected_index, len, delta);
                                }
                                _ => {}
                            }
                            if frame.selected_index != previous {
                                if frame.owner_plugin.as_str() == "builtin.themes"
                                    && let Some(search) = &mut frame.search
                                {
                                    search.preview_active = frame.selected_index.is_some();
                                }
                                if frame.is_extension
                                    && let Some(index) = frame.selected_index
                                {
                                    effects.push(CoreEffect::ExtensionSelectionChanged {
                                        plugin_id: frame.owner_plugin.clone(), frame_id, view_gen, index,
                                    });
                                }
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
                            let len = match &frame.kind {
                                FrameKind::RootSearch { rendered_items, .. } => {
                                    rendered_items.len()
                                }
                                FrameKind::List { sections, .. }
                                | FrameKind::Grid { sections, .. } => section_item_count(sections),
                                _ => 0,
                            };
                            if index < len {
                                let changed = frame.selected_index != Some(index);
                                frame.selected_index = Some(index);
                                if frame.owner_plugin.as_str() == "builtin.themes"
                                    && let Some(search) = &mut frame.search
                                {
                                    search.preview_active = true;
                                }
                                if changed && frame.is_extension {
                                    effects.push(CoreEffect::ExtensionSelectionChanged {
                                        plugin_id: frame.owner_plugin.clone(), frame_id, view_gen, index,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            intent @ (UiIntent::ToggleActionPanel { session_id, frame_id }
                | UiIntent::ToggleSelectionActionPanel { session_id, frame_id, .. }) => {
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
                    if let Some(frame) = stack.last().filter(|frame| frame.frame_id == frame_id) {
                        let (target_id, actions) = match &frame.kind {
                            FrameKind::RootSearch { rendered_items, .. } => frame
                                .selected_index
                                .and_then(|i| rendered_items.get(i))
                                .map(|item| (Some(item.id.clone()), item.actions.as_slice()))
                                .unwrap_or((None, &[])),
                            FrameKind::List { sections, .. } | FrameKind::Grid { sections, .. } => frame
                                .selected_index
                                .and_then(|i| section_item_at(sections, i))
                                .map(|item| (Some(item.id.clone()), item.actions.as_slice()))
                                .unwrap_or((None, &[])),
                            FrameKind::Detail { actions, .. } => {
                                (Some(ItemId("detail".into())), actions.as_slice())
                            }
                            FrameKind::Form { .. } => (None, &[][..]),
                        };
                        if let UiIntent::ToggleSelectionActionPanel { view_gen, target_item_id, .. } = &intent
                            && (frame.view_gen != *view_gen || target_id.as_ref() != Some(target_item_id))
                        {
                            return effects;
                        }
                        self.root_typeahead = None;
                        if action_panel.is_some() {
                            *action_panel = None;
                        } else if !actions.is_empty() {
                            self.next_view_gen += 1;
                            let theme_picker = frame.search.as_ref()
                                .filter(|_| frame.owner_plugin.as_str() == "builtin.settings")
                                .and_then(|search| search.theme_picker(frame.selected_index?));
                            *action_panel = Some(ActionPanelState {
                                selected_index: initial_action_index(actions, theme_picker.as_ref()),
                                theme_picker,
                                recorder: None,
                                revision: self.next_view_gen,
                                system: HashMap::new(),
                                filter_query: String::new(),
                                filtered_actions: actions.to_vec(),
                                all_actions: actions.to_vec(),
                                target_item_id: target_id,
                            });
                            self.append_favorite_actions();
                            self.append_shortcut_actions();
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
                        let q_lower = ap.filter_query.trim().to_lowercase();
                        ap.filtered_actions = ap
                            .all_actions
                            .iter()
                            .filter(|a| shortcut_editor::action_matches(a, &q_lower))
                            .cloned()
                            .collect();
                        ap.selected_index = initial_action_index(
                            &ap.filtered_actions, ap.theme_picker.as_ref(),
                        );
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
                        let len = ap.filtered_actions.len();
                        ap.selected_index = match ap.selected_index {
                            None if len > 0 && delta > 0 => Some(0),
                            None if len > 0 && delta < 0 => Some(len - 1),
                            None => None,
                            index => move_bounded_index(index, len, delta),
                        };
                    }
                }
            }
            UiIntent::OpenSettings { session_id } => {
                if !matches!(&self.overlay, OverlayState::Visible {
                    session_id: active, confirmation: None, action_panel: None, ..
                } if *active == session_id) {
                    return effects;
                }
                let key = StableCommandKey::new("builtin.settings", "search");
                match self.focus_command(&key, None, now, wall_now) {
                    Ok(Some(run)) => return self.handle_intent(run, now, wall_now),
                    Ok(None) => return effects,
                    Err(message) => self.show_toast(ToastStyle::Info, message, None),
                }
            }
            UiIntent::ActionPanelClick { session_id, revision, index, action_id } => {
                let OverlayState::Visible {
                    session_id: active, action_panel: Some(panel), confirmation: None, ..
                } = &mut self.overlay else { return effects };
                if *active != session_id || panel.revision != revision
                    || panel.filtered_actions.get(index).is_none_or(|row| row.id != action_id)
                {
                    return effects;
                }
                panel.selected_index = Some(index);
                return self.handle_intent(
                    UiIntent::ActionPanelRunSelected { session_id, revision, action_id },
                    now, wall_now,
                );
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
                    if self.run_shortcut_action(&item_id, &action_id) {
                        return effects;
                    }
                    if let Some(effect) = self.run_favorite_action(&item_id, &action_id, wall_now) {
                        return vec![effect];
                    }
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
                            let actions = match &f.kind {
                                FrameKind::RootSearch { rendered_items, .. } => rendered_items
                                    .iter()
                                    .find(|it| it.id == target_item_id)?
                                    .actions
                                    .as_slice(),
                                FrameKind::List { sections, .. }
                                | FrameKind::Grid { sections, .. } => {
                                    find_section_item(sections, &target_item_id)?
                                        .actions
                                        .as_slice()
                                }
                                FrameKind::Detail { actions, .. } => actions.as_slice(),
                                _ => return None,
                            };
                            cast_protocol::LocalEnter::Mod
                                .resolve(actions)
                                .map(|(_, action)| action.id.clone())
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
                enum NonRootActivation {
                    DetailCopy(String),
                    Direct {
                        effect: CoreEffect,
                        confirm: Option<(String, String, String)>,
                    },
                }
                let non_root = if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &self.overlay
                {
                    if *cur_sid == session_id {
                        stack.last().and_then(|frame| {
                            if frame.frame_id != frame_id {
                                return None;
                            }
                            match &frame.kind {
                                FrameKind::Detail {
                                    stable_key,
                                    payload,
                                    title,
                                    markdown,
                                    actions,
                                    ..
                                } => {
                                    let action = actions.iter().find(|a| a.id == action_id)?;
                                    if frame.is_extension {
                                        let effect = CoreEffect::ExtensionActivate {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            target_item_id: None,
                                            action_id: action_id.clone(),
                                        };
                                        let confirm = action.destructive.then(|| {
                                            (
                                                format!("Confirm: {}", action.title),
                                                format!("Execute `{}` on {}?", action.title, title),
                                                "Run".into(),
                                            )
                                        });
                                        Some(NonRootActivation::Direct { effect, confirm })
                                    } else if target_item_id.0 == "detail" && action_id.0 == "copy"
                                    {
                                        Some(NonRootActivation::DetailCopy(markdown.clone()))
                                    } else if target_item_id.0 == "detail" {
                                        let key = stable_key.clone()?;
                                        let effect = CoreEffect::ExecutePluginAction {
                                            plugin_id: frame.owner_plugin.clone(),
                                            stable_key: key,
                                            action_id: action_id.clone(),
                                            payload: payload.clone(),
                                            fallback_text: None,
                                        };
                                        let confirm = action.destructive.then(|| {
                                            let subject = payload
                                                .get("name")
                                                .filter(|s| !s.is_empty())
                                                .map(String::as_str)
                                                .unwrap_or(title.as_str());
                                            (
                                                format!("{title}?"),
                                                format!(
                                                    "{} for {subject}?",
                                                    action.title
                                                ),
                                                action.title.clone(),
                                            )
                                        });
                                        Some(NonRootActivation::Direct { effect, confirm })
                                    } else {
                                        None
                                    }
                                }
                                FrameKind::List { sections, .. } => {
                                    let item = find_section_item(sections, &target_item_id)?;
                                    let action = item.actions.iter().find(|a| a.id == action_id)?;
                                    let effect = if frame.is_extension {
                                        CoreEffect::ExtensionActivate {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            target_item_id: Some(target_item_id.clone()),
                                            action_id: action_id.clone(),
                                        }
                                    } else {
                                        CoreEffect::ExecutePluginAction {
                                            plugin_id: frame.owner_plugin.clone(),
                                            stable_key: item.stable_key.clone(),
                                            action_id: action_id.clone(),
                                            payload: BTreeMap::new(),
                                            fallback_text: None,
                                        }
                                    };
                                    let confirm = action.destructive.then(|| {
                                        (
                                            format!("Confirm: {}", item.title),
                                            format!("Execute `{}`?", action.title),
                                            "Run".into(),
                                        )
                                    });
                                    Some(NonRootActivation::Direct { effect, confirm })
                                }
                                FrameKind::Grid {
                                    query,
                                    sections,
                                    payloads,
                                    ..
                                } => {
                                    let item = find_section_item(sections, &target_item_id)?;
                                    let action = item.actions.iter().find(|a| a.id == action_id)?;
                                    let effect = if frame.is_extension {
                                        CoreEffect::ExtensionActivate {
                                            plugin_id: frame.owner_plugin.clone(),
                                            frame_id: frame.frame_id,
                                            target_item_id: Some(target_item_id.clone()),
                                            action_id: action_id.clone(),
                                        }
                                    } else {
                                        CoreEffect::ExecutePluginAction {
                                            plugin_id: frame.owner_plugin.clone(),
                                            stable_key: item.stable_key.clone(),
                                            action_id: action_id.clone(),
                                            payload: payloads
                                                .get(&item.id)
                                                .cloned()
                                                .unwrap_or_default(),
                                            fallback_text: if query.is_empty() {
                                                None
                                            } else {
                                                Some(query.clone())
                                            },
                                        }
                                    };
                                    let confirm = action.destructive.then(|| {
                                        (
                                            format!("Confirm: {}", item.title),
                                            format!("Execute `{}`?", action.title),
                                            "Run".into(),
                                        )
                                    });
                                    Some(NonRootActivation::Direct { effect, confirm })
                                }
                                _ => None,
                            }
                        })
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some(activation) = non_root {
                    match activation {
                        NonRootActivation::DetailCopy(md) => {
                            effects.push(CoreEffect::CopyToClipboard {
                                text: md,
                                concealed: false,
                            });
                            if !self.private_detail() {
                                self.show_hud("Copied Detail Content");
                            }
                            self.mark_action_completed();
                        }
                        NonRootActivation::Direct { effect, confirm } => {
                            if let Some((title, msg, confirm_label)) = confirm {
                                self.request_confirmation(
                                    title,
                                    msg,
                                    confirm_label,
                                    true,
                                    effect,
                                    now,
                                );
                            } else {
                                effects.push(effect);
                            }
                        }
                    }
                    debug_assert!(self.assert_invariants().is_ok());
                    return effects;
                }

                // Resolve a one-shot shortcut against the current catalog. Replacement
                // invalidates its generational entry ID even if the key is reused.
                let direct = match &mut self.overlay {
                    OverlayState::Visible { session_id: current, pending_command, .. }
                        if *current == session_id => pending_command.take(),
                    _ => None,
                }.and_then(|(frame, id, action)| {
                    (frame == frame_id && action == action_id && self.entries.contains_key(id))
                        .then(|| self.catalog_item(id))
                });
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
                                let item = rendered_items.iter().find(|it| it.id == target_item_id)
                                    .or_else(|| direct.as_ref().filter(|item| item.id == target_item_id && query.is_empty()))?;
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
                    let stable_key = self.app_action_entry(&stable_key, &action_id)
                        .map(|id| self.entries[id].stable_key.clone())
                        .unwrap_or(stable_key);
                    if stable_key.as_str() == "builtin.settings:search"
                        && (matches!(action_id.0.as_str(), "find-fallback" | "find-commands")
                            || action_id.0.starts_with("find-commands:"))
                    {
                        let query = match action_id.0.as_str() {
                            "find-fallback" => "fallback ".to_owned(),
                            "find-commands" => "commands ".to_owned(),
                            scoped => format!("commands {}: ", &scoped["find-commands:".len()..]),
                        };
                        return self.handle_intent(UiIntent::QueryChanged {
                            session_id, frame_id, query,
                        }, now, wall_now);
                    }
                    if stable_key.plugin_id() == Some("builtin.settings")
                        && let Some(field) = action_id.0.strip_prefix("edit-color:")
                        && cast_protocol::appearance::COLORS.contains(&field)
                    {
                        return self.handle_intent(UiIntent::QueryChanged {
                            session_id, frame_id, query: format!("{field} #"),
                        }, now, wall_now);
                    }
                    if let Some(effect) = self.search_action(&target_item_id, &action_id) {
                        if stable_key.as_str() == "builtin.settings:search" && action_id.0 == "reset-search-history" {
                            self.search_history = None;
                            self.show_toast(ToastStyle::Info, "Search history cleared", None);
                            return effects;
                        }
                        if self.open_shortcut_editor(&effect, &item_title) {
                            return effects;
                        }
                        if is_destructive {
                            self.request_confirmation(
                                format!("Confirm {item_title}?"),
                                format!("Are you sure you want to run this action on {item_title}?"),
                                "Confirm".into(),
                                true,
                                effect,
                                now,
                            );
                        } else {
                            effects.push(effect);
                        }
                        return effects;
                    }
                    if let Some(row) = self
                        .root_file_results
                        .iter()
                        .chain(&self.root_calendar)
                        .find(|r| r.item.id == target_item_id)
                        .filter(|r| self.plugins.is_active(&r.plugin_id))
                    {
                        let effect = CoreEffect::ExecutePluginAction {
                            plugin_id: row.plugin_id.clone(),
                            stable_key: row.item.stable_key.clone(),
                            action_id: action_id.clone(),
                            payload: row.payload.clone(),
                            fallback_text: None,
                        };
                        if is_destructive {
                            self.request_confirmation(
                                format!("Confirm {item_title}?"),
                                format!("Are you sure you want to run this action on {item_title}?"),
                                "Confirm".into(),
                                true,
                                effect,
                                now,
                            );
                        } else {
                            effects.push(effect);
                        }
                        return effects;
                    }
                    if !target_item_id.0.starts_with("fallback:")
                        && action_id.0 == "open"
                        && !is_destructive
                    {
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
                        // The rendered item's action list was checked above. Resolve
                        // alternate formats only from that same live inline result.
                        let Some(action) = inline.item.actions.iter().find(|a| a.id == action_id) else {
                            return effects;
                        };
                        let copy_val = match action.id.0.as_str() {
                            "copy" | "paste" => inline.copy_value.clone(),
                            "copy-expression" => query.clone(),
                            "copy-equation" => {
                                let formatted = inline.action_values.get("copy-formatted")
                                    .unwrap_or(&inline.copy_value);
                                format!("{query} = {formatted}")
                            }
                            id => match inline.action_values.get(id).filter(|v| !v.is_empty()) {
                                Some(value) => value.clone(),
                                None => return effects,
                            },
                        };
                        if matches!(inline.plugin_id.as_str(), "builtin.calc" | "builtin.math" | "builtin.calc-history")
                            && self.plugins.is_active(&PluginId::new("builtin.calc-history"))
                            && let Some((_, expression)) = self.active_root_query()
                        {
                            effects.push(CoreEffect::RecordCalculation {
                                expression: expression.to_owned(),
                                value: inline.copy_value.clone(),
                            });
                        }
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
                        self.hide_after_action(now);
                    } else if let Some(entry) = self
                        .by_key
                        .get(&stable_key)
                        .and_then(|id| self.entries.get(*id))
                        .filter(|e| self.plugins.is_active(&e.plugin_id))
                        .cloned()
                    {
                        if let OverlayState::Visible { catalog_target, .. } = &mut self.overlay {
                            *catalog_target = Some((
                                FrameId(self.next_frame_id),
                                self.by_key[&stable_key],
                                action_id.clone(),
                            ));
                        }
                        let needs_confirm = is_destructive
                            || entry
                                .payload
                                .get("needs_confirmation")
                                .is_some_and(|v| v == "true");
                        if !needs_confirm && target_item_id.0.starts_with("catalog:") {
                            self.remember_search(&entry, &query);
                        }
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
            UiIntent::FormFocusField {
                session_id,
                frame_id,
                index,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                if let FrameKind::Form {
                                    fields,
                                    focused_index,
                                    validation_errors,
                                    ..
                                } = &mut frame.kind
                                {
                                    if index < fields.len() {
                                        let prev_idx = *focused_index;
                                        let next_idx = index;
                                        if prev_idx != next_idx {
                                            if let Some(leaving) = fields.get(prev_idx) {
                                                if !leaving.value.trim().is_empty() {
                                                    match validate_form_field(leaving) {
                                                        Some(err) => {
                                                            if let Some(mut old) = validation_errors
                                                                .insert(leaving.id.clone(), err)
                                                            {
                                                                old.zeroize();
                                                            }
                                                        }
                                                        None => {
                                                            if let Some(mut old) =
                                                                validation_errors.remove(&leaving.id)
                                                            {
                                                                old.zeroize();
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        *focused_index = next_idx;
                                        self.next_view_gen += 1;
                                        frame.view_gen = ViewGen(self.next_view_gen);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::FormMoveFocus {
                session_id,
                frame_id,
                delta,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                if let FrameKind::Form {
                                    fields,
                                    focused_index,
                                    validation_errors,
                                    ..
                                } = &mut frame.kind
                                {
                                    if !fields.is_empty() {
                                        let prev_idx = *focused_index;
                                        let len = fields.len() as isize;
                                        let next_idx = ((*focused_index as isize)
                                            + (delta as isize))
                                            .rem_euclid(len)
                                            as usize;
                                        if prev_idx != next_idx {
                                            if let Some(leaving) = fields.get(prev_idx) {
                                                if !leaving.value.trim().is_empty() {
                                                    match validate_form_field(leaving) {
                                                        Some(err) => {
                                                            if let Some(mut old) = validation_errors
                                                                .insert(leaving.id.clone(), err)
                                                            {
                                                                old.zeroize();
                                                            }
                                                        }
                                                        None => {
                                                            if let Some(mut old) =
                                                                validation_errors.remove(&leaving.id)
                                                            {
                                                                old.zeroize();
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        *focused_index = next_idx;
                                        self.next_view_gen += 1;
                                        frame.view_gen = ViewGen(self.next_view_gen);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::FormEditField {
                session_id,
                frame_id,
                field_id,
                value,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                if let FrameKind::Form {
                                    fields,
                                    validation_errors,
                                    ..
                                } = &mut frame.kind
                                {
                                    if let Some(field) =
                                        fields.iter_mut().find(|f| f.id == field_id)
                                    {
                                        field.value.zeroize();
                                        field.value = value;
                                        if let Some(mut err) = validation_errors.remove(&field_id) {
                                            err.zeroize();
                                        }
                                        self.next_view_gen += 1;
                                        frame.view_gen = ViewGen(self.next_view_gen);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::FormToggleField {
                session_id,
                frame_id,
                field_id,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                if let FrameKind::Form {
                                    fields,
                                    validation_errors,
                                    ..
                                } = &mut frame.kind
                                {
                                    if let Some(field) =
                                        fields.iter_mut().find(|f| f.id == field_id)
                                    {
                                        let toggled = match &field.kind {
                                            FormFieldKind::Checkbox => {
                                                let next = if field
                                                    .value
                                                    .eq_ignore_ascii_case("true")
                                                {
                                                    "false"
                                                } else {
                                                    "true"
                                                };
                                                field.value.zeroize();
                                                field.value = next.into();
                                                true
                                            }
                                            FormFieldKind::Dropdown { options } => {
                                                if !options.is_empty() {
                                                    let cur = options
                                                        .iter()
                                                        .position(|(val, _)| val == &field.value);
                                                    let next = cur
                                                        .map(|i| (i + 1) % options.len())
                                                        .unwrap_or(0);
                                                    field.value.zeroize();
                                                    field.value = options[next].0.clone();
                                                    true
                                                } else {
                                                    false
                                                }
                                            }
                                            FormFieldKind::TagPicker { options } => {
                                                if !options.is_empty() {
                                                    let mut selected: Vec<String> = field
                                                        .value
                                                        .split(',')
                                                        .map(str::trim)
                                                        .filter(|s| !s.is_empty())
                                                        .map(str::to_owned)
                                                        .collect();
                                                    cycle_tags(&mut selected, options);
                                                    field.value.zeroize();
                                                    field.value = selected.join(",");
                                                    true
                                                } else {
                                                    false
                                                }
                                            }
                                            _ => false,
                                        };
                                        if toggled {
                                            if let Some(mut err) =
                                                validation_errors.remove(&field_id)
                                            {
                                                err.zeroize();
                                            }
                                            self.next_view_gen += 1;
                                            frame.view_gen = ViewGen(self.next_view_gen);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            UiIntent::FormSubmit {
                session_id,
                frame_id,
            } => {
                if let OverlayState::Visible {
                    session_id: cur_sid,
                    stack,
                    action_panel: None,
                    confirmation: None,
                    ..
                } = &mut self.overlay
                {
                    if *cur_sid == session_id {
                        if let Some(frame) = stack.last_mut() {
                            if frame.frame_id == frame_id {
                                let is_ext = frame.is_extension;
                                let owner = frame.owner_plugin.clone();
                                if let FrameKind::Form {
                                    stable_key,
                                    action_id,
                                    fields,
                                    focused_index,
                                    validation_errors,
                                    ..
                                } = &mut frame.kind
                                {
                                    for err in validation_errors.values_mut() {
                                        err.zeroize();
                                    }
                                    validation_errors.clear();
                                    let mut first_invalid = None;
                                    for (idx, field) in fields.iter().enumerate() {
                                        if let Some(err) = validate_form_field(field) {
                                            validation_errors.insert(field.id.clone(), err);
                                            if first_invalid.is_none() {
                                                first_invalid = Some(idx);
                                            }
                                        }
                                    }
                                    self.next_view_gen += 1;
                                    frame.view_gen = ViewGen(self.next_view_gen);
                                    if let Some(bad_idx) = first_invalid {
                                        *focused_index = bad_idx;
                                    } else {
                                        let values: BTreeMap<String, String> = fields
                                            .iter()
                                            .map(|f| (f.id.clone(), f.value.clone()))
                                            .collect();
                                        if is_ext {
                                            effects.push(CoreEffect::ExtensionFormSubmit {
                                                plugin_id: owner,
                                                frame_id: frame.frame_id,
                                                values,
                                            });
                                        } else {
                                            let key = stable_key.clone().unwrap_or_else(|| {
                                                StableCommandKey::new(owner.as_str(), "form")
                                            });
                                            effects.push(CoreEffect::SubmitPluginForm {
                                                plugin_id: owner,
                                                stable_key: key,
                                                action_id: action_id.clone(),
                                                frame_id: frame.frame_id,
                                                values,
                                            });
                                        }
                                    }
                                }
                            }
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
                edit_ack: self.edit_ack,
                lock_epoch: self.lock_epoch,
                visible: false,
                session_id: None,
                active_view: None,
                breadcrumbs: Vec::new(),
                breadcrumb_labels: Vec::new(),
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
                        settings: f.search.is_some() && f.owner_plugin.as_str() == "builtin.settings",
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        search_placeholder: f.search.as_ref().map(|s| s.placeholder.clone())
                            .unwrap_or_else(|| if f.owner_plugin.as_str() == "builtin.connections" { "Filter connections locally…".into() } else if f.private.is_some() { "Search clipboard history…".into() } else { "Search apps, commands, calculations...".into() }),
                        query: query.clone(),
                        is_loading: f.search.as_ref().is_some_and(|s| s.loading),
                        sections: if let Some(search) = f.search.as_ref().filter(|_| matches!(f.owner_plugin.as_str(), "builtin.settings" | "builtin.shortcuts")) {
                            search.grouped_sections(rendered_items)
                        } else if rendered_items.is_empty() {
                            Vec::new()
                        } else if f.private.is_some() {
                            f.private_sections(rendered_items)
                        } else if f.search.is_none() {
                            let mut sections: Vec<ListSection> = Vec::new();
                            let mut seen_files = false;
                            let mut seen_favorites = false;
                            let mut seen_suggestions = false;
                            let favorites = self.favorite_ranks(query);
                            let empty_root = query.trim().is_empty() && self.scope(query).is_none();
                            for item in rendered_items {
                                let is_file = item.id.0.starts_with("root_file:");
                                let is_fallback = item.id.0.starts_with("fallback:");
                                if is_file {
                                    seen_files = true;
                                }
                                let title = if item.id.0.starts_with("root_calendar:") {
                                    Some(if empty_root { "Up Next" } else { "Calendar" }.into())
                                } else if is_fallback {
                                    Some(format!("Use \"{}\" with…", query.trim()))
                                } else if item.id.0.starts_with("catalog:")
                                    && favorites.contains_key(&item.stable_key)
                                {
                                    seen_favorites = true;
                                    Some("Favorites".to_string())
                                } else if empty_root
                                    && item.id.0.starts_with("catalog:")
                                    && self.root_suggestions.contains(&item.stable_key)
                                {
                                    seen_suggestions = true;
                                    Some("Suggestions".to_string())
                                } else if is_file {
                                    Some(if item.stable_key.plugin_id() == Some("builtin.contacts") {
                                        "Contacts"
                                    } else {
                                        "Files"
                                    }.to_string())
                                } else if seen_files {
                                    Some("Commands".to_string())
                                } else if seen_favorites || seen_suggestions {
                                    Some("Apps and Commands".to_string())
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
                        detail_pane: if f.checklist().is_some() {
                            None
                        } else {
                            f.detail_pane(self.config.clipboard.recognize_types)
                        },
                        empty_state: Some(if let Some(search) = &f.search {
                            search.empty(&f.owner_plugin, query)
                        } else {
                            EmptyState {
                                title: "No Results".into(),
                                description: if f.owner_plugin.as_str() == "builtin.connections" { "Try another filter.".into() } else if f.private.is_some() { "Copy an item or try another query.".into() } else { "Try a different query or add a Quicklink in ~/.aerocast.toml".into() },
                            }
                        }),
                        filter: f.list_filter(),
                        checklist: f.checklist(),
                    },
                    FrameKind::List {
                        search_placeholder,
                        query,
                        is_loading,
                        sections,
                        detail_pane,
                        empty_state,
                        filter,
                    } => ViewNode::List {
                        settings: false,
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        search_placeholder: search_placeholder.clone(),
                        query: query.clone(),
                        is_loading: *is_loading,
                        sections: sections.clone(),
                        selected_index: f.selected_index,
                        detail_pane: detail_pane.clone(),
                        empty_state: empty_state.clone(),
                        filter: filter.clone(),
                        checklist: None,
                    },
                    FrameKind::Grid {
                        search_placeholder,
                        query,
                        columns,
                        is_loading,
                        sections,
                        empty_state,
                        filter,
                        ..
                    } => ViewNode::Grid {
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        search_placeholder: search_placeholder.clone(),
                        query: query.clone(),
                        columns: *columns,
                        is_loading: *is_loading,
                        sections: sections.clone(),
                        selected_index: f.selected_index,
                        empty_state: empty_state.clone().or_else(|| {
                            Some(EmptyState {
                                title: "No Results".into(),
                                description: "Try a different query or filter.".into(),
                            })
                        }),
                        filter: filter.clone(),
                    },
                    FrameKind::Detail {
                        title,
                        markdown,
                        metadata,
                        is_loading,
                        actions,
                        ..
                    } => ViewNode::Detail {
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        title: title.clone(),
                        markdown: markdown.clone(),
                        metadata: metadata.clone(),
                        is_loading: *is_loading,
                        actions: actions.clone(),
                    },
                    FrameKind::Form {
                        title,
                        submit_label,
                        fields,
                        focused_index,
                        validation_errors,
                        ..
                    } => ViewNode::Form {
                        frame_id: f.frame_id,
                        view_gen: f.view_gen,
                        title: title.clone(),
                        submit_label: if f.owner_plugin.as_str() == "builtin.calendar" {
                            match fields.iter().find(|field| field.id == "destination").map(|field| field.value.as_str()) {
                                Some("google") => "Review in Google Calendar".into(),
                                Some("ical") => "Open in Calendar".into(),
                                Some("local") => "Create Event".into(),
                                Some(id) if id.starts_with("connected:")
                                    && fields.iter().any(|f| f.id == "attendees" && !f.value.trim().is_empty()) =>
                                    "Create & Send Invites".into(),
                                _ => submit_label.clone(),
                            }
                        } else {
                            submit_label.clone()
                        },
                        fields: fields.clone(),
                        focused_index: *focused_index,
                        validation_errors: validation_errors.clone(),
                    },
                });

                UiSnapshot {
                    edit_ack: self.edit_ack,
                    lock_epoch: self.lock_epoch,
                    visible: true,
                    session_id: Some(*session_id),
                    active_view: active,
                    breadcrumbs: stack.iter().map(|f| f.owner_plugin.0.clone()).collect(),
                    breadcrumb_labels: stack
                        .iter()
                        .map(|f| {
                            if f.owner_plugin.as_str() == "core.root" {
                                String::new()
                            } else {
                                self.plugins
                                    .get(&f.owner_plugin)
                                    .map(|p| p.manifest.name.clone())
                                    .unwrap_or_default()
                            }
                        })
                        .collect(),
                    action_panel: action_panel.as_ref().map(|ap| ActionPanelModel {
                        theme_picker: ap.theme_picker.clone(),
                        recorder: ap.recorder.clone(),
                        revision: ap.revision,
                        filter_query: ap.filter_query.clone(),
                        actions: self.panel_actions(ap, stack.last()),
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
        if self.session_locked && self.stashed_form.is_some() {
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
                match &frame.kind {
                    FrameKind::RootSearch { rendered_items, .. } => {
                        match (rendered_items.is_empty(), frame.selected_index) {
                            (true, Some(_)) => return Err(InvariantError::SelectionOutOfBounds),
                            (false, None) => return Err(InvariantError::SelectionOutOfBounds),
                            (false, Some(i)) if i >= rendered_items.len() => {
                                return Err(InvariantError::SelectionOutOfBounds)
                            }
                            _ => {}
                        }
                    }
                    FrameKind::List { sections, .. } | FrameKind::Grid { sections, .. } => {
                        let total = section_item_count(sections);
                        match (total == 0, frame.selected_index) {
                            (true, Some(_)) => return Err(InvariantError::SelectionOutOfBounds),
                            (false, None) => return Err(InvariantError::SelectionOutOfBounds),
                            (false, Some(i)) if i >= total => {
                                return Err(InvariantError::SelectionOutOfBounds)
                            }
                            _ => {}
                        }
                    }
                    FrameKind::Form {
                        fields,
                        focused_index,
                        ..
                    } => {
                        if fields.is_empty() {
                            if *focused_index != 0 {
                                return Err(InvariantError::SelectionOutOfBounds);
                            }
                        } else if *focused_index >= fields.len() {
                            return Err(InvariantError::SelectionOutOfBounds);
                        }
                    }
                    FrameKind::Detail { .. } => {}
                }
            }
            if let Some(ap) = action_panel {
                match (ap.filtered_actions.is_empty(), ap.selected_index) {
                    (true, Some(_)) => return Err(InvariantError::SelectionOutOfBounds),
                    (false, None) if ap.theme_picker.as_ref().is_some_and(|p| p.current.is_none()) => {}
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
        for row in self.root_file_results.iter().chain(&self.root_calendar) {
            if !self.plugins.is_active(&row.plugin_id) {
                return Err(InvariantError::DisabledPluginEntry);
            }
        }
        if let Some((_, f)) = &self.stashed_form {
            if !self.plugins.is_active(&f.owner_plugin) {
                return Err(InvariantError::DisabledPluginEntry);
            }
        }
        Ok(())
    }
}

fn zeroize_form_frame(frame: &mut ViewFrame) {
    if let FrameKind::Form {
        title,
        fields,
        validation_errors,
        ..
    } = &mut frame.kind
    {
        title.zeroize();
        for field in fields {
            field.value.zeroize();
        }
        for err in validation_errors.values_mut() {
            err.zeroize();
        }
        validation_errors.clear();
    }
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn is_valid_calendar_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let Ok(year) = s[0..4].parse::<u32>() else {
        return false;
    };
    let Ok(month) = s[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = s[8..10].parse::<u32>() else {
        return false;
    };
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn is_valid_hh_mm(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 5
        || b[2] != b':'
        || !b[0].is_ascii_digit()
        || !b[1].is_ascii_digit()
        || !b[3].is_ascii_digit()
        || !b[4].is_ascii_digit()
    {
        return false;
    }
    let hour = (b[0] - b'0') * 10 + (b[1] - b'0');
    let minute = (b[3] - b'0') * 10 + (b[4] - b'0');
    hour <= 23 && minute <= 59
}

fn is_valid_12h_time(s: &str) -> bool {
    let s = s.trim();
    if !s.is_ascii() || s.len() < 6 || s.len() > 8 {
        return false;
    }
    let suffix = &s[s.len() - 2..];
    if !suffix.eq_ignore_ascii_case("AM") && !suffix.eq_ignore_ascii_case("PM") {
        return false;
    }
    let clock = s[..s.len() - 2].trim_end_matches(' ');
    let Some((h_str, m_str)) = clock.split_once(':') else {
        return false;
    };
    if !(1..=2).contains(&h_str.len())
        || m_str.len() != 2
        || !h_str.bytes().all(|b| b.is_ascii_digit())
        || !m_str.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let Ok(hour) = h_str.parse::<u8>() else {
        return false;
    };
    let Ok(minute) = m_str.parse::<u8>() else {
        return false;
    };
    (1..=12).contains(&hour) && minute <= 59
}

fn is_valid_iso_datetime_suffix(rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let mut s = rest;
    if let Some(after_colon) = s.strip_prefix(':') {
        let b = after_colon.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_digit() || !b[1].is_ascii_digit() {
            return false;
        }
        let sec = (b[0] - b'0') * 10 + (b[1] - b'0');
        if sec > 60 {
            return false;
        }
        s = &after_colon[2..];
        if let Some(after_dot) = s.strip_prefix('.') {
            let digits = after_dot
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if digits == 0 || digits > 9 {
                return false;
            }
            s = &after_dot[digits..];
        }
    }
    if s.is_empty() || s == "Z" || s == "z" {
        return true;
    }
    if let Some(offset) = s.strip_prefix('+').or_else(|| s.strip_prefix('-')) {
        return is_valid_hh_mm(offset);
    }
    false
}

// Reflected Gray code changes one tag per press and reaches every subset.
// The last singleton wraps to the empty set without a separate cursor.
fn cycle_tags(selected: &mut Vec<String>, options: &[(String, String)]) {
    let next = if selected.len() % 2 == 0 {
        0
    } else {
        options.iter().position(|(v, _)| selected.contains(v))
            .map_or(0, |i| (i + 1).min(options.len() - 1))
    };
    let tag = &options[next].0;
    if selected.contains(tag) {
        selected.retain(|v| v != tag);
    } else {
        selected.push(tag.clone());
    }
}

fn validate_form_field(field: &FormField) -> Option<String> {
    if field.required {
        let missing = match field.kind {
            FormFieldKind::Checkbox => !field.value.eq_ignore_ascii_case("true"),
            FormFieldKind::TagPicker { .. } => field
                .value
                .split(',')
                .map(str::trim)
                .all(str::is_empty),
            _ => field.value.trim().is_empty(),
        };
        if missing {
            return Some("This field is required".into());
        }
    }
    if field.value.trim().is_empty() {
        return None;
    }
    match &field.kind {
        FormFieldKind::Checkbox => None,
        FormFieldKind::DatePicker => {
            if field.value.len() > 64 || field.value.chars().any(char::is_control) {
                return Some("Enter a valid date (YYYY-MM-DD)".into());
            }
            let v = field.value.trim();
            let valid_date = is_valid_calendar_date(v);
            let valid_iso_datetime = v.len() >= 16
                && v.len() <= 64
                && v.is_ascii()
                && is_valid_calendar_date(&v[0..10])
                && matches!(v.as_bytes()[10], b'T' | b't')
                && is_valid_hh_mm(&v[11..16])
                && is_valid_iso_datetime_suffix(&v[16..]);
            if valid_date || valid_iso_datetime {
                None
            } else {
                Some("Enter a valid date (YYYY-MM-DD)".into())
            }
        }
        FormFieldKind::TimePicker => {
            if field.value.len() > 16 || field.value.chars().any(char::is_control) {
                return Some("Enter a valid time (e.g. 9:30 AM) or All Day".into());
            }
            let v = field.value.trim();
            if v.eq_ignore_ascii_case("all-day") || is_valid_hh_mm(v) || is_valid_12h_time(v) {
                None
            } else {
                Some("Enter a valid time (e.g. 9:30 AM) or All Day".into())
            }
        }
        FormFieldKind::Dropdown { options } => {
            if field.value.len() > 4096 || field.value.chars().any(char::is_control) {
                return Some("Select a valid option".into());
            }
            let trimmed = field.value.trim();
            if !options.is_empty() && !options.iter().any(|(v, _)| v == trimmed) {
                Some("Select a valid option".into())
            } else {
                None
            }
        }
        FormFieldKind::TagPicker { options } => {
            if field.value.len() > 4096 || field.value.chars().any(char::is_control) {
                return Some("Select valid options".into());
            }
            if !options.is_empty() {
                for token in field.value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if !options.iter().any(|(v, _)| v.as_str() == token) {
                        return Some("Select valid options".into());
                    }
                }
            }
            None
        }
        FormFieldKind::Text | FormFieldKind::Password => {
            if field.value.len() > 4096 {
                Some("Value is too long (max 4096 bytes)".into())
            } else if field.value.chars().any(char::is_control) {
                Some("Value contains invalid control characters".into())
            } else {
                None
            }
        }
        FormFieldKind::TextArea => {
            if field.value.len() > 16384 {
                Some("Value is too long (max 16384 bytes)".into())
            } else if field
                .value
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            {
                Some("Value contains invalid control characters".into())
            } else {
                None
            }
        }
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

fn move_grid_index(current: Option<usize>, len: usize, delta: i32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if delta.abs() <= 1 {
        return move_bounded_index(current, len, delta);
    }
    let cur = current.unwrap_or(0) as isize;
    let next = (cur + delta as isize).clamp(0, (len - 1) as isize) as usize;
    Some(next)
}

fn section_item_count(sections: &[ListSection]) -> usize {
    sections.iter().map(|s| s.items.len()).sum()
}

fn section_item_at(sections: &[ListSection], index: usize) -> Option<&ListItem> {
    sections.iter().flat_map(|s| s.items.iter()).nth(index)
}

fn find_section_item<'a>(sections: &'a [ListSection], id: &ItemId) -> Option<&'a ListItem> {
    sections
        .iter()
        .flat_map(|s| s.items.iter())
        .find(|it| &it.id == id)
}

fn section_item_index(sections: &[ListSection], id: &ItemId) -> Option<usize> {
    sections
        .iter()
        .flat_map(|s| s.items.iter())
        .position(|it| &it.id == id)
}

fn filter_grid_sections(
    all_sections: &[ListSection],
    query: &str,
    filter: Option<&ListFilter>,
) -> Vec<ListSection> {
    let q_lower = query.trim().to_ascii_lowercase();
    let local_filter_applies = filter.is_some_and(|f| {
        f.options.iter().any(|opt| {
            !opt.id.eq_ignore_ascii_case("all")
                && all_sections.iter().any(|sec| {
                    sec.title.as_deref().is_some_and(|t| {
                        t.eq_ignore_ascii_case(&opt.id) || t.eq_ignore_ascii_case(&opt.label)
                    }) || sec.items.iter().any(|it| {
                        it.accessories.iter().any(|a| {
                            a.text.eq_ignore_ascii_case(&opt.id)
                                || a.text.eq_ignore_ascii_case(&opt.label)
                        })
                    })
                })
        })
    });
    let active_filter = if local_filter_applies {
        filter
            .filter(|f| !f.selected.is_empty() && !f.selected.eq_ignore_ascii_case("all"))
            .map(|f| {
                let id = f.selected.clone();
                let label = f
                    .options
                    .iter()
                    .find(|o| o.id == f.selected)
                    .map(|o| o.label.clone());
                (id, label)
            })
    } else {
        None
    };

    let mut out = Vec::new();
    for sec in all_sections {
        let sec_matches_filter = match &active_filter {
            None => true,
            Some((id, label)) => sec.title.as_deref().is_some_and(|t| {
                t.eq_ignore_ascii_case(id)
                    || label.as_deref().is_some_and(|l| t.eq_ignore_ascii_case(l))
            }),
        };
        let items: Vec<ListItem> = sec
            .items
            .iter()
            .filter(|item| {
                let filter_ok = match &active_filter {
                    None => true,
                    Some((id, label)) => {
                        sec_matches_filter
                            || item.accessories.iter().any(|a| {
                                a.text.eq_ignore_ascii_case(id)
                                    || label
                                        .as_deref()
                                        .is_some_and(|l| a.text.eq_ignore_ascii_case(l))
                            })
                    }
                };
                if !filter_ok {
                    return false;
                }
                if q_lower.is_empty() {
                    return true;
                }
                item.title.to_ascii_lowercase().contains(&q_lower)
                    || fuzzy_score(&q_lower, &item.title).is_some()
                    || item
                        .subtitle
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q_lower))
                    || item
                        .accessories
                        .iter()
                        .any(|a| a.text.to_ascii_lowercase().contains(&q_lower))
            })
            .cloned()
            .collect();
        if !items.is_empty() {
            out.push(ListSection {
                title: sec.title.clone(),
                items,
            });
        }
    }
    out
}

fn view_node_to_frame(view: ViewNode) -> (FrameKind, Option<usize>) {
    match view {
        ViewNode::List {
            search_placeholder,
            query,
            is_loading,
            sections,
            selected_index,
            detail_pane,
            empty_state,
            filter,
            ..
        } => {
            let total = section_item_count(&sections);
            let sel = if total == 0 {
                None
            } else {
                Some(selected_index.unwrap_or(0).min(total - 1))
            };
            (
                FrameKind::List {
                    search_placeholder,
                    query,
                    is_loading,
                    sections,
                    detail_pane,
                    empty_state,
                    filter,
                },
                sel,
            )
        }
        ViewNode::Grid {
            search_placeholder,
            query,
            columns,
            is_loading,
            sections,
            selected_index,
            empty_state,
            filter,
            ..
        } => {
            let total = section_item_count(&sections);
            let sel = if total == 0 {
                None
            } else {
                Some(selected_index.unwrap_or(0).min(total - 1))
            };
            (
                FrameKind::Grid {
                    search_placeholder,
                    query,
                    columns: columns.clamp(2, 8),
                    is_loading,
                    all_sections: Vec::new(),
                    sections,
                    empty_state,
                    filter,
                    payloads: HashMap::new(),
                },
                sel,
            )
        }
        ViewNode::Detail {
            title,
            markdown,
            metadata,
            is_loading,
            actions,
            ..
        } => (
            FrameKind::Detail {
                stable_key: None,
                payload: BTreeMap::new(),
                title,
                markdown,
                metadata,
                is_loading,
                actions,
            },
            None,
        ),
        ViewNode::Form {
            title,
            submit_label,
            fields,
            focused_index,
            validation_errors,
            ..
        } => {
            let clamped = if fields.is_empty() {
                0
            } else {
                focused_index.min(fields.len() - 1)
            };
            (
                FrameKind::Form {
                    stable_key: None,
                    action_id: None,
                    title,
                    submit_label,
                    fields,
                    focused_index: clamped,
                    validation_errors,
                },
                None,
            )
        }
    }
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
    let val = arg_value.unwrap_or_default();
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

    let expanded = match arg_value {
        Some(_) => template.replace("{argument name=\"query\"}", val),
        None => template.to_owned(),
    };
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
        if seg.trim_end_matches(' ') == ".." {
            return Err("expanded path traversal '..' is forbidden".into());
        }
        let trimmed = seg.trim_end_matches([' ', '.']);
        let stem = trimmed.split('.').next().unwrap_or(trimmed).trim_end().to_ascii_uppercase();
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

    pub(super) fn test_manifest(id: &str) -> PluginManifest {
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
    fn inline_actions_use_selected_text_but_record_the_canonical_value() {
        let now = SimInstant(100);
        let wall = SimWallTime(100);
        for (id, expected) in [
            ("copy", "1000"),
            ("copy-formatted", "1,000"),
            ("copy-expression", "10^3"),
            ("copy-equation", "10^3 = 1,000"),
            ("copy-hex", "0x3E8"),
            ("paste", "1000"),
        ] {
            let mut state = LauncherState::new(
                AeroCastConfig::default_for_profile(OsProfile::Macos),
                BackendCapabilities::all(),
            );
            state.configure_plugins(
                [test_manifest("builtin.calc"), test_manifest("builtin.calc-history")],
                &HashMap::new(),
            ).unwrap();
            state.show(Some(FrontmostApp {
                pid: 42,
                process_start_time: 100,
                app_id: "editor".into(),
                name: "Editor".into(),
            }), now, wall);
            let ticket = state.current_ticket().unwrap();
            state.handle_intent(UiIntent::QueryChanged {
                session_id: ticket.session,
                frame_id: ticket.frame,
                query: "10^3".into(),
            }, now, wall);
            let ticket = state.active_root_query().unwrap().0;
            let pid = PluginId::new("builtin.calc");
            let result = InlineProviderResult {
                plugin_id: pid.clone(),
                item: ListItem {
                    id: ItemId("inline".into()),
                    stable_key: StableCommandKey::new("builtin.calc", "inline"),
                    title: "= 1,000".into(),
                    subtitle: Some("10^3 · explanation".into()),
                    icon: IconSpec::Symbol("=".into()),
                    accessories: vec![],
                    actions: vec![ActionNode {
                        id: ActionId(id.into()),
                        title: id.into(),
                        shortcut: None,
                        destructive: false,
                        section: None,
                    }],
                },
                copy_value: "1000".into(),
                action_values: BTreeMap::from([
                    ("copy-formatted".into(), "1,000".into()),
                    ("copy-hex".into(), "0x3E8".into()),
                    ("copy-hidden".into(), "not advertised".into()),
                ]),
            };
            state.set_inline_results(ticket, [(pid.clone(), Some(result))]);
            let target = state.inline_results[&pid].1.item.id.clone();
            let activate = |action: &str| UiIntent::Activate {
                session_id: ticket.session,
                frame_id: ticket.frame,
                target_item_id: target.clone(),
                action_id: ActionId(action.into()),
            };
            assert!(state.handle_intent(activate("copy-hidden"), now, wall).is_empty());
            let effects = state.handle_intent(activate(id), now, wall);
            assert!(effects.iter().any(|e| matches!(e,
                CoreEffect::RecordCalculation { expression, value } if expression == "10^3" && value == "1000"
            )));
            assert!(effects.iter().any(|e| match e {
                CoreEffect::PasteToOriginApp { text, origin_app } =>
                    id == "paste" && origin_app.pid == 42 && text == expected,
                CoreEffect::CopyToClipboard { text, .. } => id != "paste" && text == expected,
                _ => false,
            }));
        }
    }

    #[test]
    fn static_paths_obey_expanded_quicklink_rules() {
        for path in ["-flag", "/tmp/CON.txt", "/tmp/LPT1 ", "/tmp/.. /file"] {
            assert!(sanitize_quicklink_path(path, None).is_err(), "{path}");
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
    fn checklist_rows_render_full_width_with_counts_over_all_rows() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let pid = PluginId::new("builtin.connections");
        state
            .plugins
            .register(test_manifest("builtin.connections"), true, 5)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let mk = |id: &str, title: &str, checked: Option<bool>| PrivateRow {
            group: None,
            checked,
            image_request: None,
            image_detail: None,
            image_bytes: None,
            characters: 0,
            words: 0,
            pinned: false,
            item: ListItem {
                id: ItemId(id.into()),
                stable_key: StableCommandKey::new("builtin.connections", id),
                title: title.into(),
                subtitle: Some(String::new()),
                icon: IconSpec::Symbol("calendar".into()),
                accessories: vec![],
                actions: vec![],
            },
            preview: Zeroizing::new(title.into()),
        };
        state.show_private_list(
            pid.clone(),
            vec![
                mk("a", "Family", Some(true)),
                mk("b", "Work", Some(false)),
                mk("c", "Cancel setup", None),
            ],
        );
        let snap = state.snapshot();
        let (sid, fid) = match snap.active_view.unwrap() {
            ViewNode::List {
                checklist,
                detail_pane,
                frame_id,
                ..
            } => {
                let c = checklist.expect("checklist");
                assert_eq!((c.selected, c.total), (1, 2));
                assert_eq!(c.checked, vec![ItemId("a".into())]);
                assert_eq!(c.unchecked, vec![ItemId("b".into())]);
                assert!(detail_pane.is_none(), "checklists are full width");
                (snap.session_id.unwrap(), frame_id)
            }
            _ => panic!("expected list"),
        };
        // Filtering narrows the rendered sets but not the counts.
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "work".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::List { checklist, .. } => {
                let c = checklist.unwrap();
                assert_eq!((c.selected, c.total), (1, 2));
                assert!(c.checked.is_empty());
                assert_eq!(c.unchecked, vec![ItemId("b".into())]);
            }
            _ => panic!("expected list"),
        }
        // Rows without checkbox state keep the normal detail layout.
        state.show_private_list(pid, vec![mk("d", "Google Calendar", None)]);
        match state.snapshot().active_view.unwrap() {
            ViewNode::List {
                checklist,
                detail_pane,
                ..
            } => {
                assert!(checklist.is_none());
                assert!(detail_pane.is_some());
            }
            _ => panic!("expected list"),
        }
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
            group: None,
            checked: None,
            image_request: None,
            image_detail: None,
            image_bytes: None,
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

        let mut img_row = mk("ab", "Image", "\0PNG 20×20\nJ:20:20:AAAA", true);
        img_row.image_bytes = Some(255 * 1024);
        state.show_private_list(
            PluginId::new("builtin.clipboard"),
            vec![img_row, mk("cd", "Note", "note", true)],
        );
        // Size metadata must be present immediately before image_detail arrives
        // so the anchored metadata block does not grow and shift rows later.
        let before_meta = match state.snapshot().active_view {
            Some(ViewNode::List {
                detail_pane: Some(pane),
                ..
            }) => pane.metadata,
            other => panic!("expected detail pane, got {other:?}"),
        };
        assert!(before_meta
            .iter()
            .any(|m| m.label == "Size" && m.value == "255 KB"));
        let (_, token) = state.request_clipboard_image().unwrap();
        assert!(state.request_clipboard_image().is_none());
        state.apply_clipboard_image(
            token.clone(),
            (
                Zeroizing::new("\0PNG 20×20\nJ:20:20:BBBB".into()),
                255 * 1024,
            ),
        );
        let after_meta = match state.snapshot().active_view {
            Some(ViewNode::List {
                detail_pane: Some(pane),
                ..
            }) => pane.metadata,
            other => panic!("expected detail pane, got {other:?}"),
        };
        assert_eq!(before_meta, after_meta);
        // Navigating away and back reuses cached image_detail without refetching.
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "note".into(),
            },
            SimInstant(8),
            SimWallTime(1000),
        );
        assert!(state.request_clipboard_image().is_none());
        assert_eq!(token.strong_count(), 0);
        state.apply_clipboard_image(token, (Zeroizing::new("stale".into()), 1024));
        assert!(matches!(state.snapshot().active_view,
            Some(ViewNode::List { detail_pane: Some(pane), .. }) if pane.markdown == "note"));
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: String::new(),
            },
            SimInstant(9),
            SimWallTime(1000),
        );
        assert!(
            state.request_clipboard_image().is_none(),
            "cached image_detail should be reused without re-requesting"
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::List { detail_pane: Some(pane), .. })
                if pane.markdown == "\0PNG 20×20\nJ:20:20:BBBB"
        ));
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
        let Some(ViewNode::List { view_gen, .. }) = state.snapshot().active_view else {
            unreachable!()
        };
        state.handle_intent(
            UiIntent::SelectIndex {
                session_id: sid,
                frame_id: fid,
                view_gen,
                index: 7,
            },
            SimInstant(1),
            SimWallTime(1000),
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::List {
                selected_index: Some(7),
                ..
            })
        ));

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
            ViewNode::List {
                sections,
                selected_index: Some(0),
                ..
            } => sections.iter().map(|s| s.items.len()).sum::<usize>(),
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
    fn calendar_home_enter_dispatches_private_meeting_and_rejects_stale_rows() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        state.plugins.register(test_manifest("builtin.calendar"), true, 10).unwrap();
        state.show(None, SimInstant(1), SimWallTime(1000));
        let (ticket, _) = state.active_root_query().unwrap();
        let row = CatalogEntry {
            plugin_id: PluginId::new("builtin.calendar"),
            stable_key: StableCommandKey::new("builtin.calendar", "search"),
            title: "Daily sync".into(),
            subtitle: Some("In 5m".into()),
            keywords: vec![],
            category: "Event".into(),
            priority: 0,
            icon: IconSpec::Symbol("calendar".into()),
            actions: vec![ActionNode {
                id: ActionId("join".into()), title: "Join Meeting".into(),
                shortcut: Some("Enter".into()), destructive: false, section: None,
            }],
            payload: BTreeMap::from([("meeting".into(), "https://meet.google.com/abc-defg-hij".into())]),
        };
        assert!(state.set_root_calendar(ticket, vec![row.clone()]));
        let snap = state.snapshot();
        let ViewNode::List { frame_id, view_gen, sections, selected_index, .. } = snap.active_view.unwrap() else { panic!() };
        assert_eq!(selected_index, Some(0));
        assert_eq!(sections[0].title.as_deref(), Some("Up Next"));
        let session_id = snap.session_id.unwrap();
        let effects = state.handle_intent(UiIntent::ActivateSelection {
            session_id, frame_id, view_gen, target_item_id: sections[0].items[0].id.clone(),
            action_id: ActionId("join".into()),
        }, SimInstant(2), SimWallTime(1000));
        assert!(matches!(&effects[..], [CoreEffect::ExecutePluginAction { payload, .. }] if payload == &row.payload));
        state.handle_intent(UiIntent::QueryChanged {
            session_id, frame_id, query: "other".into(),
        }, SimInstant(3), SimWallTime(1000));
        assert!(state.root_calendar.is_empty());
        assert!(!state.set_root_calendar(ticket, vec![row]));
    }

    #[test]
    fn folder_name_or_path_enter_autocompletes_then_second_enter_opens_folder() {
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

        // 1. A partial name without a path prefix also enters directory browsing.
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "Downlo".into(),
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
        assert!(fx1.is_empty(), "first Enter on a folder must autocomplete, not open");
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
    fn navigation_escape_preference_only_skips_root_query_clear() {
        for (behavior, visible) in [("clear", true), ("hide", false)] {
            let config = AeroCastConfig::parse_for_profile(
                &format!("[general]\nescape-behavior = '{behavior}'"),
                OsProfile::Macos,
            ).unwrap();
            let mut state = LauncherState::new(config, BackendCapabilities::GLOBAL_HOTKEYS);
            assert!(state.show(None, SimInstant(1), SimWallTime(1)));
            let snap = state.snapshot();
            let session_id = snap.session_id.unwrap();
            let Some(ViewNode::List { frame_id, .. }) = snap.active_view else { panic!() };
            state.handle_intent(
                UiIntent::QueryChanged { session_id, frame_id, query: "search".into() },
                SimInstant(2), SimWallTime(2),
            );
            state.handle_intent(UiIntent::Escape { session_id }, SimInstant(3), SimWallTime(3));
            assert_eq!(state.is_visible(), visible);
            if visible {
                assert!(matches!(state.snapshot().active_view, Some(ViewNode::List { query, .. }) if query.is_empty()));
            }
        }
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

    #[test]
    fn grid_view_navigation_filtering_activation_and_escape() {
        use cast_protocol::FilterOption;
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let pid = PluginId::new("builtin.emoji");
        state
            .plugins
            .register(test_manifest("builtin.emoji"), true, 10)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();

        let filter = ListFilter {
            options: vec![
                FilterOption {
                    id: "all".into(),
                    label: "All".into(),
                },
                FilterOption {
                    id: "smileys".into(),
                    label: "Smileys".into(),
                },
                FilterOption {
                    id: "objects".into(),
                    label: "Objects".into(),
                },
            ],
            selected: "all".into(),
        };
        let fid = state
            .push_grid_view(
                pid.clone(),
                "Search emojis…".into(),
                4,
                String::new(),
                Some(filter),
            )
            .expect("grid frame pushed");

        let mk_item = |id: &str, title: &str, emoji: &str| ListItem {
            id: ItemId(id.into()),
            stable_key: StableCommandKey::new("builtin.emoji", id),
            title: title.into(),
            subtitle: None,
            icon: IconSpec::Emoji(emoji.into()),
            accessories: vec![],
            actions: vec![
                ActionNode {
                    id: ActionId("copy".into()),
                    title: "Copy".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                },
                ActionNode {
                    id: ActionId("paste".into()),
                    title: "Paste".into(),
                    shortcut: Some("Mod+Enter".into()),
                    destructive: false,
                    section: None,
                },
            ],
        };

        let mut unbound = mk_item("g0", "Grin", "😀");
        unbound.actions[1].shortcut = None;
        unbound.actions[1].destructive = true;
        let mut reordered = mk_item("g5", "Fire", "🔥");
        reordered.actions.swap(0, 1);
        assert!(state.set_grid_sections(
            fid,
            vec![
                ListSection {
                    title: Some("Smileys".into()),
                    items: vec![
                        unbound,
                        mk_item("g1", "Joy", "😂"),
                        mk_item("g2", "Wink", "😉"),
                        mk_item("g3", "Cool", "😎"),
                    ],
                },
                ListSection {
                    title: Some("Objects".into()),
                    items: vec![mk_item("g4", "Rocket", "🚀"), reordered],
                },
            ],
            false,
        ));
        assert!(state.assert_invariants().is_ok());

        let vgen = match state.snapshot().active_view.unwrap() {
            ViewNode::Grid {
                columns,
                selected_index,
                view_gen,
                ..
            } => {
                assert_eq!(columns, 4);
                assert_eq!(selected_index, Some(0));
                view_gen
            }
            _ => panic!("expected grid"),
        };

        // An unbound destructive action must not inherit the second slot.
        let fx = state.handle_intent(
            UiIntent::ActivateSecondary {
                session_id: sid,
                frame_id: fid,
                target_item_id: ItemId("g0".into()),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        assert!(fx.is_empty());
        assert!(state.snapshot().confirmation.is_none());

        // Right (+1) -> 1, Down (+4) -> 5, Left (-1) -> 4, Up (-4) -> 0
        state.handle_intent(
            UiIntent::MoveSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen,
                delta: 1,
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::MoveSelection {
                session_id: sid,
                frame_id: fid,
                view_gen: vgen,
                delta: 4,
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::Grid {
                selected_index: Some(5),
                ..
            })
        ));
        // Mod+Enter follows the explicit binding even when paste is first.
        let fx = state.handle_intent(
            UiIntent::ActivateSecondary {
                session_id: sid,
                frame_id: fid,
                target_item_id: ItemId("g5".into()),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        assert!(matches!(
            fx.as_slice(),
            [CoreEffect::ExecutePluginAction {
                stable_key,
                action_id,
                ..
            }] if stable_key.as_str() == "builtin.emoji:g5" && action_id.0 == "paste"
        ));

        // Cycle filter -> Smileys (4 items), then query "wink" -> 1 item
        state.handle_intent(
            UiIntent::CycleListFilter {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Grid {
                filter, sections, ..
            } => {
                assert_eq!(filter.unwrap().selected, "smileys");
                assert_eq!(section_item_count(&sections), 4);
            }
            _ => panic!("expected grid"),
        }
        state.handle_intent(
            UiIntent::EditQuery {
                session_id: sid,
                frame_id: fid,
                panel: false,
                insert: Some("wink".into()),
            },
            SimInstant(6),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Grid {
                query, sections, ..
            } => {
                assert_eq!(query, "wink");
                assert_eq!(section_item_count(&sections), 1);
            }
            _ => panic!("expected grid"),
        }

        // First Escape clears query; second Escape pops grid back to root
        state.handle_intent(
            UiIntent::Escape { session_id: sid },
            SimInstant(7),
            SimWallTime(1000),
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::Grid { ref query, .. }) if query.is_empty()
        ));
        state.handle_intent(
            UiIntent::Escape { session_id: sid },
            SimInstant(8),
            SimWallTime(1000),
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::List { .. })
        ));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn form_view_focus_validation_submission_and_lock_zeroization() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        let pid = PluginId::new("builtin.snippets");
        state
            .plugins
            .register(test_manifest("builtin.snippets"), true, 10)
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();

        let fields = vec![
            FormField {
                id: "name".into(),
                label: "Name".into(),
                placeholder: "Enter name".into(),
                kind: FormFieldKind::Text,
                value: String::new(),
                required: true,
            },
            FormField {
                id: "secret".into(),
                label: "API Token".into(),
                placeholder: "Secret".into(),
                kind: FormFieldKind::Password,
                value: String::new(),
                required: true,
            },
            FormField {
                id: "enabled".into(),
                label: "Enabled".into(),
                placeholder: String::new(),
                kind: FormFieldKind::Checkbox,
                value: "false".into(),
                required: false,
            },
            FormField {
                id: "role".into(),
                label: "Role".into(),
                placeholder: String::new(),
                kind: FormFieldKind::Dropdown {
                    options: vec![("dev".into(), "Developer".into()), ("ops".into(), "Ops".into())],
                },
                value: "dev".into(),
                required: false,
            },
            FormField {
                id: "tags".into(),
                label: "Tags".into(),
                placeholder: String::new(),
                kind: FormFieldKind::TagPicker {
                    options: vec![("rust".into(), "Rust".into()), ("ui".into(), "UI".into())],
                },
                value: String::new(),
                required: false,
            },
        ];

        let fid = state
            .push_form_view(
                pid.clone(),
                StableCommandKey::new("builtin.snippets", "create"),
                "Create Token".into(),
                "Save".into(),
                fields,
            )
            .expect("form pushed");
        assert!(state.assert_invariants().is_ok());

        // Move focus backward wraps around to last field (index 4)
        state.handle_intent(
            UiIntent::FormMoveFocus {
                session_id: sid,
                frame_id: fid,
                delta: -1,
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::Form {
                focused_index: 4, ..
            })
        ));

        // Submit with empty required fields populates validation_errors and emits no effects
        let empty_fx = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(empty_fx.is_empty());
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                validation_errors,
                focused_index,
                ..
            } => {
                assert!(validation_errors.contains_key("name"));
                assert!(validation_errors.contains_key("secret"));
                assert_eq!(focused_index, 0);
            }
            _ => panic!("expected form"),
        }

        // Editing "name" clears its validation error; toggling checkbox/dropdown/tagpicker works
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "name".into(),
                value: "deploy-key".into(),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "secret".into(),
                value: "super-secret-token".into(),
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormToggleField {
                session_id: sid,
                frame_id: fid,
                field_id: "enabled".into(),
            },
            SimInstant(6),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormToggleField {
                session_id: sid,
                frame_id: fid,
                field_id: "role".into(),
            },
            SimInstant(7),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormToggleField {
                session_id: sid,
                frame_id: fid,
                field_id: "tags".into(),
            },
            SimInstant(8),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormToggleField {
                session_id: sid,
                frame_id: fid,
                field_id: "tags".into(),
            },
            SimInstant(9),
            SimWallTime(1000),
        );

        for expected in ["ui", "", "rust", "rust,ui"] {
            state.handle_intent(
                UiIntent::FormToggleField {
                    session_id: sid,
                    frame_id: fid,
                    field_id: "tags".into(),
                },
                SimInstant(9),
                SimWallTime(1000),
            );
            let Some(ViewNode::Form { fields, .. }) = state.snapshot().active_view else {
                panic!()
            };
            assert_eq!(fields.last().unwrap().value, expected);
        }
        let fx = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(10),
            SimWallTime(1000),
        );
        match fx.as_slice() {
            [CoreEffect::SubmitPluginForm {
                plugin_id,
                stable_key,
                action_id: None,
                frame_id,
                values,
            }] => {
                assert_eq!(plugin_id, &pid);
                assert_eq!(stable_key.as_str(), "builtin.snippets:create");
                assert_eq!(*frame_id, fid);
                assert_eq!(values.get("name").map(String::as_str), Some("deploy-key"));
                assert_eq!(
                    values.get("secret").map(String::as_str),
                    Some("super-secret-token")
                );
                assert_eq!(values.get("enabled").map(String::as_str), Some("true"));
                assert_eq!(values.get("role").map(String::as_str), Some("ops"));
                assert_eq!(values.get("tags").map(String::as_str), Some("rust,ui"));
            }
            other => panic!("unexpected form effects: {other:?}"),
        }

        // Session lock purges overlay and terminates external plugins cleanly
        let lock_fx = state.on_session_locked();
        assert!(matches!(
            lock_fx.as_slice(),
            [CoreEffect::TerminateAllExternalPlugins]
        ));
        assert!(!state.is_visible());
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn extension_view_frames_emit_extension_effects_and_pop_to_root() {
        use cast_protocol::FilterOption;
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::GLOBAL_HOTKEYS,
        );
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();
        let ext_pid = PluginId::new("ext.github");

        let mut ext_grid = ViewNode::Grid {
            frame_id: FrameId(0),
            view_gen: ViewGen(0),
            search_placeholder: "Search repos…".into(),
            query: String::new(),
            columns: 3,
            is_loading: false,
            sections: vec![ListSection {
                title: Some("Repos".into()),
                items: vec![ListItem {
                    id: ItemId("repo-1".into()),
                    stable_key: StableCommandKey::new("ext.github", "repo-1"),
                    title: "aerocast".into(),
                    subtitle: Some("Rust".into()),
                    icon: IconSpec::Symbol("GH".into()),
                    accessories: vec![],
                    actions: vec![ActionNode {
                        id: ActionId("open-pr".into()),
                        title: "Open PR".into(),
                        shortcut: Some("Enter".into()),
                        destructive: false,
                        section: None,
                    }],
                }],
            }],
            selected_index: Some(0),
            empty_state: None,
            filter: Some(ListFilter {
                options: vec![
                    FilterOption {
                        id: "all".into(),
                        label: "All".into(),
                    },
                    FilterOption {
                        id: "mine".into(),
                        label: "Mine".into(),
                    },
                ],
                selected: "all".into(),
            }),
        };

        if let ViewNode::Grid { sections, .. } = &mut ext_grid {
            let mut second = sections[0].items[0].clone();
            second.id = ItemId("repo-2".into());
            sections[0].items.push(second);
        }
        let fid = state
            .push_extension_view(ext_pid.clone(), ext_grid.clone())
            .expect("extension grid pushed");

        // Query change emits ExtensionQueryChanged
        let q_fx = state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "aero".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        assert!(matches!(
            q_fx.as_slice(),
            [CoreEffect::ExtensionQueryChanged {
                plugin_id,
                frame_id,
                query,
                ..
            }] if plugin_id == &ext_pid && *frame_id == fid && query == "aero"
        ));

        assert!(state.update_extension_view(&ext_pid, fid, ext_grid));
        let Some(ViewNode::Grid { query, view_gen, .. }) = state.snapshot().active_view else {
            panic!()
        };
        for (delta, expected) in [(1, 1), (-1, 0)] {
            let effects = state.handle_intent(
                UiIntent::MoveSelection { session_id: sid, frame_id: fid, view_gen, delta },
                SimInstant(2), SimWallTime(1000),
            );
            assert!(matches!(effects.as_slice(),
                [CoreEffect::ExtensionSelectionChanged { plugin_id, frame_id, index, .. }]
                    if plugin_id == &ext_pid && *frame_id == fid && *index == expected
            ));
        }
        assert_eq!(query, "");
        // Filter cycle emits ExtensionFilterChanged
        let f_fx = state.handle_intent(
            UiIntent::CycleListFilter {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        assert!(matches!(
            f_fx.as_slice(),
            [CoreEffect::ExtensionFilterChanged {
                plugin_id,
                frame_id,
                filter_id,
            }] if plugin_id == &ext_pid && *frame_id == fid && filter_id == "mine"
        ));

        // Activate emits ExtensionActivate
        let a_fx = state.handle_intent(
            UiIntent::Activate {
                session_id: sid,
                frame_id: fid,
                target_item_id: ItemId("repo-1".into()),
                action_id: ActionId("open-pr".into()),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        assert!(matches!(
            a_fx.as_slice(),
            [CoreEffect::ExtensionActivate {
                plugin_id,
                frame_id,
                target_item_id: Some(item),
                action_id,
            }] if plugin_id == &ext_pid && *frame_id == fid && item.0 == "repo-1" && action_id.0 == "open-pr"
        ));

        // Push extension Form on top, submit emits ExtensionFormSubmit, Escape emits ExtensionPopView
        let form_fid = state
            .push_extension_view(
                ext_pid.clone(),
                ViewNode::Form {
                    frame_id: FrameId(0),
                    view_gen: ViewGen(0),
                    title: "New Issue".into(),
                    submit_label: "Create".into(),
                    fields: vec![FormField {
                        id: "title".into(),
                        label: "Title".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Text,
                        value: "Fix bug".into(),
                        required: true,
                    }],
                    focused_index: 0,
                    validation_errors: BTreeMap::new(),
                },
            )
            .expect("extension form pushed");
        let sub_fx = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: form_fid,
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        assert!(matches!(
            sub_fx.as_slice(),
            [CoreEffect::ExtensionFormSubmit {
                plugin_id,
                frame_id,
                values,
            }] if plugin_id == &ext_pid && *frame_id == form_fid && values.get("title").map(String::as_str) == Some("Fix bug")
        ));
        let esc_fx = state.handle_intent(
            UiIntent::Escape { session_id: sid },
            SimInstant(6),
            SimWallTime(1000),
        );
        assert!(matches!(
            esc_fx.as_slice(),
            [CoreEffect::ExtensionPopView {
                plugin_id,
                frame_id,
            }] if plugin_id == &ext_pid && *frame_id == form_fid
        ));

        // pop_to_root(true) returns to root and clears root query
        assert!(state.pop_to_root(true));
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::List { .. })
        ));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn multi_fallback_commands_preserve_order_and_pass_fallback_text() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        cfg.search.fallback_commands = vec![
            "builtin.quicklinks:google".into(),
            "builtin.quicklinks:github".into(),
            "builtin.quicklinks:docs".into(),
        ];
        let mut state = LauncherState::new(cfg, BackendCapabilities::GLOBAL_HOTKEYS);
        let apps_pid = PluginId::new("builtin.apps");
        let ql_pid = PluginId::new("builtin.quicklinks");
        state
            .configure_plugins(
                [test_manifest("builtin.apps"), test_manifest("builtin.quicklinks")],
                &HashMap::new(),
            )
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
                &ql_pid,
                vec![
                    CatalogEntry {
                        plugin_id: ql_pid.clone(),
                        stable_key: StableCommandKey::new("builtin.quicklinks", "docs"),
                        title: "Search Docs".into(),
                        subtitle: None,
                        keywords: vec![],
                        category: "Quicklink".into(),
                        priority: 10,
                        icon: IconSpec::Symbol("DOC".into()),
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
                        plugin_id: ql_pid.clone(),
                        stable_key: StableCommandKey::new("builtin.quicklinks", "google"),
                        title: "Search Google".into(),
                        subtitle: None,
                        keywords: vec![],
                        category: "Quicklink".into(),
                        priority: 10,
                        icon: IconSpec::Symbol("G".into()),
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
                        plugin_id: ql_pid.clone(),
                        stable_key: StableCommandKey::new("builtin.quicklinks", "github"),
                        title: "Search GitHub".into(),
                        subtitle: None,
                        keywords: vec![],
                        category: "Quicklink".into(),
                        priority: 10,
                        icon: IconSpec::Symbol("GH".into()),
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
        let sid = state.snapshot().session_id.unwrap();
        let fid = match state.snapshot().active_view.unwrap() {
            ViewNode::List { frame_id, .. } => frame_id,
            _ => panic!("expected list"),
        };

        // 1. With local match ("saf" -> Safari), fallback section still appears at bottom in configured order
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "saf".into(),
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => {
                assert_eq!(sections.len(), 2);
                assert_eq!(sections[0].items[0].title, "Safari");
                assert_eq!(sections[1].title.as_deref(), Some("Use \"saf\" with…"));
                let keys: Vec<&str> = sections[1]
                    .items
                    .iter()
                    .map(|i| i.stable_key.as_str())
                    .collect();
                assert_eq!(
                    keys,
                    vec![
                        "builtin.quicklinks:google",
                        "builtin.quicklinks:github",
                        "builtin.quicklinks:docs",
                    ]
                );
            }
            _ => panic!("expected list"),
        }

        // 2. With no local match ("rust gpui"), fallback section is the primary section and passes fallback_text
        state.handle_intent(
            UiIntent::QueryChanged {
                session_id: sid,
                frame_id: fid,
                query: "rust gpui".into(),
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        let github_fb_id = match state.snapshot().active_view.unwrap() {
            ViewNode::List { sections, .. } => {
                assert_eq!(sections.len(), 1);
                assert_eq!(
                    sections[0].title.as_deref(),
                    Some("Use \"rust gpui\" with…")
                );
                sections[0].items[1].id.clone()
            }
            _ => panic!("expected list"),
        };
        let fx = state.handle_intent(
            UiIntent::Activate {
                session_id: sid,
                frame_id: fid,
                target_item_id: github_fb_id,
                action_id: ActionId("open".into()),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        assert!(fx.iter().any(|e| matches!(
            e,
            CoreEffect::ExecutePluginAction {
                stable_key,
                fallback_text: Some(text),
                ..
            } if stable_key.as_str() == "builtin.quicklinks:github" && text == "rust gpui"
        )));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn form_validation_checks_dates_times_textarea_dropdown_and_tag_picker() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        let pid = PluginId::new("builtin.reminders");
        state
            .configure_plugins([test_manifest("builtin.reminders")], &HashMap::new())
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();
        let fid = state
            .push_form_view(
                pid.clone(),
                StableCommandKey::new("builtin.reminders", "create"),
                "Create Reminder".into(),
                "Create".into(),
                vec![
                    FormField {
                        id: "due_date".into(),
                        label: "Due Date".into(),
                        placeholder: "YYYY-MM-DD".into(),
                        kind: FormFieldKind::DatePicker,
                        value: "2026-12-233".into(),
                        required: false,
                    },
                    FormField {
                        id: "due_time".into(),
                        label: "Due Time".into(),
                        placeholder: "HH:MM".into(),
                        kind: FormFieldKind::TimePicker,
                        value: "39999999".into(),
                        required: false,
                    },
                    FormField {
                        id: "notes".into(),
                        label: "Notes".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::TextArea,
                        value: "line 1\nline 2\tindented".into(),
                        required: false,
                    },
                    FormField {
                        id: "priority".into(),
                        label: "Priority".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Dropdown {
                            options: vec![("low".into(), "Low".into()), ("high".into(), "High".into())],
                        },
                        value: "urgent".into(),
                        required: false,
                    },
                    FormField {
                        id: "tags".into(),
                        label: "Tags".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::TagPicker {
                            options: vec![("work".into(), "Work".into()), ("home".into(), "Home".into())],
                        },
                        value: "work,bogus".into(),
                        required: false,
                    },
                ],
            )
            .unwrap();

        // Submit rejects invalid DatePicker, TimePicker, Dropdown, TagPicker; allows newlines in TextArea
        let fx = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        assert!(fx.is_empty());
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                focused_index,
                validation_errors,
                ..
            } => {
                assert_eq!(focused_index, 0);
                assert!(validation_errors.contains_key("due_date"));
                assert!(validation_errors.contains_key("due_time"));
                assert!(!validation_errors.contains_key("notes"));
                assert!(validation_errors.contains_key("priority"));
                assert!(validation_errors.contains_key("tags"));
            }
            _ => panic!("expected form"),
        }

        // Invalid calendar date (Feb 30) and invalid hour (25:00) also rejected
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "due_date".into(),
                value: "2026-02-30".into(),
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "due_time".into(),
                value: "25:00".into(),
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "priority".into(),
                value: "high".into(),
            },
            SimInstant(5),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "tags".into(),
                value: "work, home".into(),
            },
            SimInstant(6),
            SimWallTime(1000),
        );
        let fx2 = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(7),
            SimWallTime(1000),
        );
        assert!(fx2.is_empty());
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                validation_errors, ..
            } => {
                assert!(validation_errors.contains_key("due_date"));
                assert!(validation_errors.contains_key("due_time"));
                assert!(!validation_errors.contains_key("priority"));
                assert!(!validation_errors.contains_key("tags"));
            }
            _ => panic!("expected form"),
        }

        // Valid YYYY-MM-DD and HH:MM pass
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "due_date".into(),
                value: "2026-12-28".into(),
            },
            SimInstant(8),
            SimWallTime(1000),
        );
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "due_time".into(),
                value: "09:30".into(),
            },
            SimInstant(9),
            SimWallTime(1000),
        );
        let fx3 = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(10),
            SimWallTime(1000),
        );
        assert!(matches!(fx3.as_slice(), [CoreEffect::SubmitPluginForm { .. }]));

        // ISO-8601 date-time also passes DatePicker validation
        state.handle_intent(
            UiIntent::FormEditField {
                session_id: sid,
                frame_id: fid,
                field_id: "due_date".into(),
                value: "2026-12-28T15:41:28.000Z".into(),
            },
            SimInstant(11),
            SimWallTime(1000),
        );
        let fx4 = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(12),
            SimWallTime(1000),
        );
        assert!(matches!(fx4.as_slice(), [CoreEffect::SubmitPluginForm { .. }]));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn form_focus_leave_validates_non_empty_field_only_when_changing_focus() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        let pid = PluginId::new("builtin.reminders");
        state
            .configure_plugins([test_manifest("builtin.reminders")], &HashMap::new())
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();
        let fid = state
            .push_form_view(
                pid,
                StableCommandKey::new("builtin.reminders", "create"),
                "Create".into(),
                "Save".into(),
                vec![
                    FormField {
                        id: "due_date".into(),
                        label: "Due Date".into(),
                        placeholder: "YYYY-MM-DD".into(),
                        kind: FormFieldKind::DatePicker,
                        value: "not-a-date".into(),
                        required: false,
                    },
                    FormField {
                        id: "title".into(),
                        label: "Title".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Text,
                        value: String::new(),
                        required: true,
                    },
                ],
            )
            .unwrap();

        // Clicking the already-focused field (0 -> 0) must NOT trigger validation
        state.handle_intent(
            UiIntent::FormFocusField {
                session_id: sid,
                frame_id: fid,
                index: 0,
            },
            SimInstant(2),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                validation_errors, ..
            } => assert!(validation_errors.is_empty()),
            _ => panic!("expected form"),
        }

        // Moving focus away (0 -> 1) validates the non-empty invalid field 0
        state.handle_intent(
            UiIntent::FormMoveFocus {
                session_id: sid,
                frame_id: fid,
                delta: 1,
            },
            SimInstant(3),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                focused_index,
                validation_errors,
                ..
            } => {
                assert_eq!(focused_index, 1);
                assert!(validation_errors.contains_key("due_date"));
            }
            _ => panic!("expected form"),
        }

        // Leaving empty required field 1 back to 0 must NOT mark field 1 invalid yet
        state.handle_intent(
            UiIntent::FormFocusField {
                session_id: sid,
                frame_id: fid,
                index: 0,
            },
            SimInstant(4),
            SimWallTime(1000),
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                validation_errors, ..
            } => {
                assert!(!validation_errors.contains_key("title"));
            }
            _ => panic!("expected form"),
        }
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn form_stash_persists_builtin_values_zeroizes_passwords_and_wipes_on_lock() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        let pid = PluginId::new("builtin.reminders");
        let ext_pid = PluginId::new("ext.sample");
        let mut ext_manifest = test_manifest("ext.sample");
        ext_manifest.runtime = PluginRuntimeKind::NodeCompat;
        state
            .configure_plugins(
                [test_manifest("builtin.reminders"), ext_manifest],
                &HashMap::new(),
            )
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid1 = state.snapshot().session_id.unwrap();
        let fid1 = state
            .push_form_view(
                pid.clone(),
                StableCommandKey::new("builtin.reminders", "create"),
                "Create".into(),
                "Save".into(),
                vec![
                    FormField {
                        id: "title".into(),
                        label: "Title".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Text,
                        value: "Buy milk".into(),
                        required: true,
                    },
                    FormField {
                        id: "secret".into(),
                        label: "Secret".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Password,
                        value: "hunter2".into(),
                        required: false,
                    },
                ],
            )
            .unwrap();

        assert!(state.set_form_validation_errors(sid1, fid1, BTreeMap::from([
            ("secret".into(), "stale".into())
        ])));
        // Hide -> Show resumes built-in form with fresh frame_id, intact text, cleared password
        state.hide(false, SimInstant(2));
        assert!(state.show(None, SimInstant(3), SimWallTime(1000)));
        let sid2 = state.snapshot().session_id.unwrap();
        assert_ne!(sid1, sid2);
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                frame_id, fields, validation_errors, ..
            } => {
                assert_ne!(frame_id, fid1);
                assert!(validation_errors.is_empty());
                assert_eq!(fields[0].value, "Buy milk");
                assert_eq!(fields[1].value, "");
            }
            _ => panic!("expected resumed form"),
        }

        // Hide again, then session lock wipes stashed form completely
        state.hide(false, SimInstant(4));
        state.on_session_locked();
        assert!(state.stashed_form.is_none());
        assert!(state.assert_invariants().is_ok());
        state.on_session_unlocked();
        assert!(state.show(None, SimInstant(5), SimWallTime(1000)));
        assert!(matches!(
            state.snapshot().active_view.unwrap(),
            ViewNode::List { .. }
        ));

        // Extension forms must NOT be stashed across hide/show
        let _ext_fid = state
            .push_extension_view(
                ext_pid,
                ViewNode::Form {
                    frame_id: FrameId(0),
                    view_gen: ViewGen(0),
                    title: "Ext Form".into(),
                    submit_label: "Go".into(),
                    fields: vec![FormField {
                        id: "q".into(),
                        label: "Q".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Text,
                        value: "draft".into(),
                        required: false,
                    }],
                    focused_index: 0,
                    validation_errors: BTreeMap::new(),
                },
            )
            .unwrap();
        state.hide(false, SimInstant(6));
        assert!(state.stashed_form.is_none());
        assert!(state.show(None, SimInstant(7), SimWallTime(1000)));
        assert!(matches!(
            state.snapshot().active_view.unwrap(),
            ViewNode::List { .. }
        ));
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn set_form_validation_errors_focuses_first_invalid_and_rejects_mismatched_keys() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        let pid = PluginId::new("builtin.reminders");
        state
            .configure_plugins([test_manifest("builtin.reminders")], &HashMap::new())
            .unwrap();
        assert!(state.show(None, SimInstant(1), SimWallTime(1000)));
        let sid = state.snapshot().session_id.unwrap();
        let fid = state
            .push_form_view(
                pid,
                StableCommandKey::new("builtin.reminders", "create"),
                "Create".into(),
                "Save".into(),
                vec![
                    FormField {
                        id: "title".into(),
                        label: "Title".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::Text,
                        value: "Task".into(),
                        required: true,
                    },
                    FormField {
                        id: "due_date".into(),
                        label: "Due Date".into(),
                        placeholder: String::new(),
                        kind: FormFieldKind::DatePicker,
                        value: "2026-12-28".into(),
                        required: false,
                    },
                ],
            )
            .unwrap();

        // Unknown field keys return false
        assert!(!state.set_form_validation_errors(
            sid,
            fid,
            BTreeMap::from([("nonexistent".into(), "bad".into())]),
        ));
        // Wrong session or frame returns false
        assert!(!state.set_form_validation_errors(
            SessionId(sid.0 + 99),
            fid,
            BTreeMap::from([("due_date".into(), "bad".into())]),
        ));
        // Matching key sets error, filters unknown keys, focuses field index 1
        assert!(state.set_form_validation_errors(
            sid,
            fid,
            BTreeMap::from([
                ("due_date".into(), "Date must be in the future".into()),
                ("ignored".into(), "Ignored".into()),
            ]),
        ));
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                focused_index,
                validation_errors,
                ..
            } => {
                assert_eq!(focused_index, 1);
                assert_eq!(
                    validation_errors.get("due_date").map(String::as_str),
                    Some("Date must be in the future")
                );
                assert!(!validation_errors.contains_key("ignored"));
            }
            _ => panic!("expected form"),
        }
        assert!(state.assert_invariants().is_ok());
    }

    #[test]
    fn form_validation_handles_multibyte_utf8_and_blank_tag_picker_and_focus_command_resumes_stash()
    {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        let pid = PluginId::new("builtin.calendar");
        state
            .configure_plugins([test_manifest("builtin.calendar")], &HashMap::new())
            .unwrap();
        let entry = CatalogEntry {
            stable_key: StableCommandKey::new("builtin.calendar", "create"),
            plugin_id: pid.clone(),
            title: "Create Calendar Event".into(),
            subtitle: None,
            keywords: vec![],
            icon: IconSpec::Emoji("📅".into()),
            category: "Calendar".into(),
            priority: 10,
            actions: vec![ActionNode {
                id: ActionId("open".into()),
                title: "Open".into(),
                shortcut: None,
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        };
        state
            .set_plugin_entries(&pid, vec![entry.clone()], SimWallTime(1000))
            .unwrap();

        let _ = state.show(None, SimInstant(100), SimWallTime(1000));
        let sid = state.snapshot().session_id.unwrap();
        let fid = state
            .push_form_view(
                pid,
                entry.stable_key.clone(),
                "Test".into(),
                "Save".into(),
                vec![
                    FormField {
                        id: "date".into(),
                        label: "Date".into(),
                        kind: FormFieldKind::DatePicker,
                        value: "🎉🎉🎉🎉".into(),
                        placeholder: String::new(),
                        required: true,
                    },
                    FormField {
                        id: "time".into(),
                        label: "Time".into(),
                        kind: FormFieldKind::TimePicker,
                        value: "🎉🎉🎉🎉".into(),
                        placeholder: String::new(),
                        required: true,
                    },
                    FormField {
                        id: "tags".into(),
                        label: "Tags".into(),
                        kind: FormFieldKind::TagPicker {
                            options: vec![
                                ("work".into(), "Work".into()),
                                ("home".into(), "Home".into()),
                            ],
                        },
                        value: ",,,".into(),
                        placeholder: String::new(),
                        required: true,
                    },
                ],
            )
            .unwrap();
        let effs = state.handle_intent(
            UiIntent::FormSubmit {
                session_id: sid,
                frame_id: fid,
            },
            SimInstant(200),
            SimWallTime(1000),
        );
        assert!(
            !effs
                .iter()
                .any(|e| matches!(e, CoreEffect::SubmitPluginForm { .. })),
            "invalid UTF-8 date/time and blank TagPicker must block submit without panicking"
        );
        match state.snapshot().active_view.unwrap() {
            ViewNode::Form {
                validation_errors, ..
            } => {
                assert!(validation_errors.contains_key("date"));
                assert!(validation_errors.contains_key("time"));
                assert!(validation_errors.contains_key("tags"));
            }
            _ => panic!("expected form"),
        }

        // Reopening the same command restores the draft without invoking the plugin.
        let _ = state.hide(false, SimInstant(300));
        assert!(state.stashed_form.is_some());
        assert!(state
            .focus_command(&entry.stable_key, None, SimInstant(400), SimWallTime(1000))
            .unwrap().is_none());
        assert!(state.stashed_form.is_none());
        assert!(matches!(
            state.snapshot().active_view,
            Some(ViewNode::Form { .. })
        ));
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
