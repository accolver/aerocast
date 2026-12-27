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
use slotmap::{new_key_type, SlotMap};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use thiserror::Error;
use url::Url;
use zeroize::Zeroizing;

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
pub struct RegisteredPlugin {
    pub manifest: PluginManifest,
    pub enabled: bool,
    pub priority: i32,
    pub approved_cap_hash: Option<[u8; 32]>,
}

impl RegisteredPlugin {
    pub fn is_authorized(&self) -> bool {
        if self.manifest.id.is_builtin() || self.manifest.capabilities.is_empty() {
            return true;
        }
        self.approved_cap_hash == Some(self.manifest.capabilities.canonical_hash())
    }
}

/// Universal microkernel registry for Tier 0–3 plugins (`I11`).
#[derive(Debug, Clone, Default)]
pub struct PluginRegistry {
    plugins: BTreeMap<PluginId, RegisteredPlugin>,
    superseded: HashSet<PluginId>,
}

impl PluginRegistry {
    pub fn register(&mut self, manifest: PluginManifest, enabled: bool, priority: i32) {
        if enabled {
            if let Some(target) = &manifest.replaces {
                self.superseded.insert(target.clone());
            }
        }
        self.plugins.insert(
            manifest.id.clone(),
            RegisteredPlugin {
                manifest,
                enabled,
                priority,
                approved_cap_hash: None,
            },
        );
    }

    pub fn approve_capabilities(&mut self, id: &PluginId, hash: [u8; 32]) {
        if let Some(p) = self.plugins.get_mut(id) {
            p.approved_cap_hash = Some(hash);
        }
    }

    pub fn is_active(&self, id: &PluginId) -> bool {
        if self.superseded.contains(id) {
            return false;
        }
        self.plugins
            .get(id)
            .map(|p| p.enabled && p.is_authorized())
            .unwrap_or(false)
    }

    pub fn priority_of(&self, id: &PluginId) -> i32 {
        self.plugins.get(id).map(|p| p.priority).unwrap_or(0)
    }

    pub fn iter(&self) -> impl Iterator<Item = &RegisteredPlugin> {
        self.plugins.values()
    }

    pub fn get(&self, id: &PluginId) -> Option<&RegisteredPlugin> {
        self.plugins.get(id)
    }
}

#[derive(Debug, Clone)]
pub enum CoreEffect {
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
    frame_id: FrameId,
    view_gen: ViewGen,
    query_gen: QueryGen,
    owner_plugin: PluginId,
    kind: FrameKind,
    selected_index: Option<usize>,
}

#[derive(Debug, Clone)]
struct ActionPanelState {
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
pub struct LauncherState {
    pub config: AeroCastConfig,
    pub capabilities: BackendCapabilities,
    pub plugins: PluginRegistry,
    entries: SlotMap<EntryId, CatalogEntry>,
    inline_results: BTreeMap<PluginId, (QueryGen, InlineProviderResult)>,
    frecency: HashMap<StableCommandKey, FrecencyRecord>,
    clipboard_index: VecDeque<ClipboardSearchEntry>,
    paste_echo: VecDeque<PasteEchoGuard>,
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

impl LauncherState {
    pub fn new(config: AeroCastConfig, capabilities: BackendCapabilities) -> Self {
        Self {
            config,
            capabilities,
            plugins: PluginRegistry::default(),
            entries: SlotMap::with_key(),
            inline_results: BTreeMap::new(),
            frecency: HashMap::new(),
            clipboard_index: VecDeque::new(),
            paste_echo: VecDeque::new(),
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

    pub fn register_plugin(&mut self, manifest: PluginManifest) {
        let enabled = self.config.is_plugin_enabled(manifest.id.as_str());
        let priority = self
            .config
            .plugin_overrides
            .get(manifest.id.as_str())
            .map(|o| o.priority)
            .unwrap_or(0);
        self.plugins.register(manifest, enabled, priority);
        // Immediately purge entries of any newly superseded or inactive plugin (I11)
        let plugins = &self.plugins;
        self.entries.retain(|_, e| plugins.is_active(&e.plugin_id));
        debug_assert!(self.assert_invariants().is_ok());
    }

    /// Replaces all cached catalog entries belonging to `plugin_id` (`I11` enforced).
    pub fn set_plugin_entries(
        &mut self,
        plugin_id: &PluginId,
        new_entries: Vec<CatalogEntry>,
        wall_now: SimWallTime,
    ) {
        self.entries.retain(|_, e| &e.plugin_id != plugin_id);
        if self.plugins.is_active(plugin_id) {
            for entry in new_entries {
                if &entry.plugin_id == plugin_id {
                    self.entries.insert(entry);
                }
            }
        }
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
    }

    /// Accepts an async/live inline-provider result only if `query_gen` matches active root frame (`I8`).
    pub fn set_inline_result(
        &mut self,
        query_gen: QueryGen,
        result: Option<InlineProviderResult>,
        plugin_id: &PluginId,
        wall_now: SimWallTime,
    ) {
        if !self.plugins.is_active(plugin_id) {
            self.inline_results.remove(plugin_id);
            return;
        }
        let active_qgen = match &self.overlay {
            OverlayState::Visible { stack, .. } => stack.first().map(|f| f.query_gen),
            OverlayState::Hidden { .. } => None,
        };
        if active_qgen != Some(query_gen) {
            return;
        }
        match result {
            Some(r) => {
                self.inline_results.insert(plugin_id.clone(), (query_gen, r));
            }
            None => {
                self.inline_results.remove(plugin_id);
            }
        }
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub fn active_root_query(&self) -> Option<(QueryGen, String)> {
        if let OverlayState::Visible { stack, .. } = &self.overlay {
            if let Some(ViewFrame {
                query_gen,
                kind: FrameKind::RootSearch { query, .. },
                ..
            }) = stack.first()
            {
                return Some((*query_gen, query.clone()));
            }
        }
        None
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
        let query_gen = QueryGen(self.next_query_gen);
        self.next_query_gen += 1;

        self.inline_results.clear();
        self.toast = None;
        self.hud = None;

        self.overlay = OverlayState::Visible {
            session_id,
            origin_app,
            stack: vec![ViewFrame {
                frame_id,
                view_gen,
                query_gen,
                owner_plugin: PluginId::new("core.root"),
                kind: FrameKind::RootSearch {
                    query: String::new(),
                    rendered_items: Vec::new(),
                },
                selected_index: None,
            }],
            action_panel: None,
            confirmation: None,
        };
        self.recompute_root_items(wall_now);
        debug_assert!(self.assert_invariants().is_ok());
        true
    }

    pub fn hide(&mut self, blur_triggered: bool, now: SimInstant) {
        self.overlay = OverlayState::Hidden {
            last_blur_hide_at: if blur_triggered { Some(now) } else { None },
        };
        self.inline_results.clear();
        debug_assert!(self.assert_invariants().is_ok());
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
        self.session_locked = true;
        self.lock_epoch += 1;
        self.overlay = OverlayState::Hidden {
            last_blur_hide_at: None,
        };
        self.inline_results.clear();
        self.clipboard_index.clear();
        self.paste_echo.clear();
        self.toast = None;
        self.hud = None;
        debug_assert!(self.assert_invariants().is_ok());
        vec![CoreEffect::TerminateAllExternalPlugins]
    }

    /// Arms a 128-bit nonce + normalized-content hash echo guard before AeroCast writes the clipboard.
    pub fn arm_paste_echo(&mut self, echo_nonce: [u8; 16], text: &str, now: SimInstant) {
        self.paste_echo.retain(|g| g.expires_at > now);
        while self.paste_echo.len() >= PASTE_ECHO_MAX_SLOTS {
            self.paste_echo.pop_front();
        }
        let normalized_hash = normalized_clipboard_hash(text);
        self.paste_echo.push_back(PasteEchoGuard {
            echo_nonce,
            normalized_hash,
            expires_at: now.saturating_add_ms(PASTE_ECHO_TTL_MS),
        });
        debug_assert!(self.assert_invariants().is_ok());
    }

    /// Evaluates an incoming OS clipboard capture against `I4` (lock/concealed/denylist),
    /// multi-slot echo suppression, size cap, deduplication, and `I7` bounds.
    pub fn on_clipboard_capture(
        &mut self,
        capture: ClipboardCapture,
        now: SimInstant,
        wall_now: SimWallTime,
    ) -> Option<CoreEffect> {
        if !self.config.clipboard.enabled || self.session_locked {
            return None; // I4: never capture while locked
        }
        if capture.sensitivity != ClipboardSensitivity::Normal {
            return None; // I4: reject Concealed / Transient / AutoGenerated
        }
        let effective_source = capture
            .source_app_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match effective_source {
            Some(app) => {
                let norm = app.to_ascii_lowercase();
                if self.config.clipboard.excluded_apps.iter().any(|d| d == &norm) {
                    return None; // I4: denylisted password manager
                }
            }
            None if !self.config.clipboard.allow_unknown_source => {
                return None; // I4: strict unknown-source policy
            }
            None => {}
        }

        // Gate 2: Multi-slot echo guard (survives OS \n -> \r\n normalization)
        self.paste_echo.retain(|g| g.expires_at > now);
        let norm_hash = normalized_clipboard_hash(&capture.text);
        if let Some(pos) = self.paste_echo.iter().position(|g| {
            capture.echo_nonce == Some(g.echo_nonce) || g.normalized_hash == norm_hash
        }) {
            self.paste_echo.remove(pos);
            return None;
        }

        // Gate 3: Per-item size cap
        let max_bytes = self.config.clipboard.max_item_mb * 1024 * 1024;
        if capture.text.is_empty() || capture.text.len() > max_bytes {
            return None;
        }

        // Deduplicate & preserve pinned status
        if let Some(pos) = self
            .clipboard_index
            .iter()
            .position(|e| e.dedup_hash == norm_hash)
        {
            if let Some(mut existing) = self.clipboard_index.remove(pos) {
                existing.last_used_epoch_secs = wall_now.epoch_secs();
                self.clipboard_index.push_front(existing);
            }
        } else {
            let preview = truncate_utf8_core(&capture.text, CLIPBOARD_PREVIEW_MAX_BYTES);
            self.clipboard_index.push_front(ClipboardSearchEntry {
                dedup_hash: norm_hash,
                preview: Zeroizing::new(preview),
                source_app_id: capture.source_app_id.clone(),
                last_used_epoch_secs: wall_now.epoch_secs(),
                pinned: false,
            });
            // Evict oldest unpinned beyond max_items (I7)
            while self.clipboard_index.len() > self.config.clipboard.max_items {
                if let Some(idx) = self.clipboard_index.iter().rposition(|e| !e.pinned) {
                    self.clipboard_index.remove(idx);
                } else {
                    break;
                }
            }
        }

        debug_assert!(self.assert_invariants().is_ok());
        Some(CoreEffect::PersistClipboard {
            text: capture.text,
            source_app_id: capture.source_app_id,
            wall_now_secs: wall_now.epoch_secs(),
        })
    }

    /// Toggles pin status enforcing the `I7` pinned sub-quota (`pinned <= max_items / 2`).
    pub fn set_clipboard_pin(&mut self, dedup_hash: [u8; 32], pin: bool) -> bool {
        let max_pinned = (self.config.clipboard.max_items / 2).max(1);
        let cur_pinned = self.clipboard_index.iter().filter(|e| e.pinned).count();
        if let Some(entry) = self
            .clipboard_index
            .iter_mut()
            .find(|e| e.dedup_hash == dedup_hash)
        {
            if pin && !entry.pinned && cur_pinned >= max_pinned {
                self.show_toast(
                    ToastStyle::Warning,
                    "Pinned clipboard quota reached",
                    Some(format!("Unpin an item first (max {max_pinned} pinned)")),
                );
                return false;
            }
            entry.pinned = pin;
            debug_assert!(self.assert_invariants().is_ok());
            return true;
        }
        false
    }

    pub fn clipboard_entries(&self) -> &VecDeque<ClipboardSearchEntry> {
        &self.clipboard_index
    }

    pub fn on_session_unlocked(&mut self) {
        self.session_locked = false;
        debug_assert!(self.assert_invariants().is_ok());
    }

    pub fn show_toast(&mut self, style: ToastStyle, title: impl Into<String>, message: Option<String>) {
        self.toast = Some(ToastModel {
            style,
            title: title.into(),
            message,
        });
    }

    pub fn show_hud(&mut self, message: impl Into<String>) {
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
            let query_gen = QueryGen(self.next_query_gen);
            self.next_query_gen += 1;
            stack.push(ViewFrame {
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

        match intent {
            UiIntent::BlurHide => {
                if self.config.general.dismiss_on_blur && self.is_visible() {
                    self.hide(true, now);
                }
            }
            UiIntent::Escape { session_id } => {
                let mut should_hide = false;
                let mut need_recompute = false;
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
                        ..
                    }) = stack.last_mut()
                    {
                        if !query.is_empty() {
                            query.clear();
                            self.next_query_gen += 1;
                            *query_gen = QueryGen(self.next_query_gen);
                            need_recompute = true;
                        } else {
                            should_hide = true;
                        }
                    } else if stack.len() > 1 {
                        stack.pop();
                    } else {
                        should_hide = true;
                    }
                }
                if need_recompute {
                    self.inline_results.clear();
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
                            if let FrameKind::RootSearch {
                                query: ref mut q, ..
                            } = frame.kind
                            {
                                *q = query;
                                self.next_query_gen += 1;
                                frame.query_gen = QueryGen(self.next_query_gen);
                                changed = true;
                            }
                        }
                    }
                }
                if changed {
                    self.inline_results.clear();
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
                                FrameKind::Detail { actions, .. } => (None, actions.clone()),
                            };
                            if !actions.is_empty() {
                                *action_panel = Some(ActionPanelState {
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
            UiIntent::ActionPanelRunSelected { session_id } => {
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
                                if let FrameKind::Detail { markdown, .. } = &frame.kind {
                                    if action_id.0 == "copy" {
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
                    self.show_hud("Copied Detail Content");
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
                        .entries
                        .values()
                        .find(|e| e.stable_key == stable_key)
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

    fn record_usage(&mut self, key: &StableCommandKey, wall_now: SimWallTime) -> FrecencyRecord {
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

    fn recompute_root_items(&mut self, wall_now: SimWallTime) {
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

        // 1. Live inline-provider results (top of root search)
        for (_, (_, res)) in &self.inline_results {
            items.push(res.item.clone());
        }

        // 2. Indexed root catalog ranked deterministically (I3)
        let q_trim = query.trim();
        let q_lower = q_trim.to_ascii_lowercase();

        let mut scored: Vec<(
            bool,   // exact alias
            bool,   // exact prefix
            i64,    // fuzzy score
            i64,    // frecency scaled
            i32,    // plugin + entry priority
            String, // lowercase title
            StableCommandKey,
            &CatalogEntry,
        )> = Vec::new();

        for entry in self.entries.values() {
            if !self.plugins.is_active(&entry.plugin_id) {
                continue;
            }
            let alias_match = self
                .config
                .aliases
                .get(entry.stable_key.as_str())
                .is_some_and(|a| !q_lower.is_empty() && a.eq_ignore_ascii_case(&q_lower));

            let fuzzy = if q_lower.is_empty() {
                Some(0)
            } else if alias_match {
                Some(10_000)
            } else {
                let title_score = fuzzy_score(&q_lower, &entry.title);
                let kw_score = entry
                    .keywords
                    .iter()
                    .filter_map(|k| fuzzy_score(&q_lower, k))
                    .max();
                match (title_score, kw_score) {
                    (Some(a), Some(b)) => Some(a.max(b - 5)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b - 5),
                    (None, None) => None,
                }
            };

            let Some(fuzzy_pts) = fuzzy else { continue };
            let title_lower = entry.title.to_ascii_lowercase();
            let prefix_match = !q_lower.is_empty() && title_lower.starts_with(&q_lower);
            let frecency_pts = self
                .frecency
                .get(&entry.stable_key)
                .map(|r| (decay_frecency(r, wall_now) * 1000.0) as i64)
                .unwrap_or(0);
            let priority = entry.priority + self.plugins.priority_of(&entry.plugin_id);

            scored.push((
                alias_match,
                prefix_match,
                fuzzy_pts,
                frecency_pts,
                priority,
                title_lower,
                entry.stable_key.clone(),
                entry,
            ));
        }

        // Canonical total ordering (I3)
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.4.cmp(&a.4))
                .then_with(|| a.5.cmp(&b.5))
                .then_with(|| a.6.cmp(&b.6))
        });

        let limit = self.config.search.max_results;
        for (_, _, _, _, _, _, _, entry) in scored.into_iter().take(limit) {
            items.push(ListItem {
                id: ItemId(entry.stable_key.0.clone()),
                stable_key: entry.stable_key.clone(),
                title: entry.title.clone(),
                subtitle: entry.subtitle.clone(),
                icon: entry.icon.clone(),
                accessories: vec![cast_protocol::Accessory {
                    text: entry.category.clone(),
                    tag: false,
                }],
                actions: entry.actions.clone(),
            });
        }

        // 3. Fallback commands when query is non-empty and no local hits matched
        if !q_lower.is_empty() && items.is_empty() {
            for fb_key in &self.config.search.fallback_commands {
                if let Some(entry) = self
                    .entries
                    .values()
                    .find(|e| e.stable_key.as_str() == fb_key)
                {
                    items.push(ListItem {
                        id: ItemId(format!("fallback:{}", entry.stable_key.0)),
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
        }

        if let OverlayState::Visible { stack, .. } = &mut self.overlay {
            if let Some(frame) = stack.first_mut() {
                self.next_view_gen += 1;
                frame.view_gen = ViewGen(self.next_view_gen);
                let new_len = items.len();
                if let FrameKind::RootSearch { rendered_items, .. } = &mut frame.kind {
                    *rendered_items = items;
                }
                frame.selected_index = if new_len == 0 {
                    None
                } else {
                    Some(frame.selected_index.unwrap_or(0).min(new_len - 1))
                };
            }
        }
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
                        search_placeholder: "Search apps, commands, calculations...".into(),
                        query: query.clone(),
                        is_loading: false,
                        sections: if rendered_items.is_empty() {
                            Vec::new()
                        } else {
                            vec![ListSection {
                                title: None,
                                items: rendered_items.clone(),
                            }]
                        },
                        selected_index: f.selected_index,
                        detail_pane: None,
                        empty_state: Some(EmptyState {
                            title: "No Results".into(),
                            description: "Try a different query or add a Quicklink in ~/.aerocast.toml".into(),
                        }),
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
        Ok(())
    }
}

pub fn decay_frecency(record: &FrecencyRecord, wall_now: SimWallTime) -> f64 {
    let dt_secs = (wall_now.epoch_secs() - record.last_used_epoch_secs).max(0) as f64;
    record.score * 0.5_f64.powf(dt_secs / (7.0 * 86400.0))
}

fn move_bounded_index(current: Option<usize>, len: usize, delta: i32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let cur = current.unwrap_or(0) as isize;
    let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
    Some(next)
}

/// Deterministic subsequence fuzzy scorer with word-boundary & consecutive match bonuses (`I3`).
pub fn fuzzy_score(query_lower: &str, candidate: &str) -> Option<i64> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let q_chars: Vec<char> = query_lower.chars().collect();
    let c_chars: Vec<char> = candidate.chars().collect();
    let c_lower: Vec<char> = candidate.chars().map(|c| c.to_ascii_lowercase()).collect();

    let mut qi = 0usize;
    let mut score: i64 = 0;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_lower.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            score += 10;
            if ci == 0 {
                score += 25;
            } else if prev_match == Some(ci - 1) {
                score += 15;
            } else {
                let prev = c_chars[ci - 1];
                if prev == ' ' || prev == '-' || prev == '_' || prev == '.' || (prev.is_lowercase() && c_chars[ci].is_uppercase()) {
                    score += 20;
                }
            }
            if let Some(pm) = prev_match {
                score -= (ci - pm - 1) as i64;
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        Some(score - (c_chars.len() as i64 / 4))
    } else {
        None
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

fn normalized_clipboard_hash(text: &str) -> [u8; 32] {
    let norm = text.replace("\r\n", "\n");
    *blake3::hash(norm.as_bytes()).as_bytes()
}

fn truncate_utf8_core(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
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

    proptest! {
        #[test]
        fn proptest_invariants_hold_under_random_ui_sequences(
            ops in prop::collection::vec(0u8..8, 1..60)
        ) {
            let cfg = AeroCastConfig::default_for_profile(OsProfile::Macos);
            let mut state = LauncherState::new(cfg, BackendCapabilities::all());
            let pid = PluginId::new("builtin.apps");
            state.register_plugin(test_manifest("builtin.apps"));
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
            );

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
