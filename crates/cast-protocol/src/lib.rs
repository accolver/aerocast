#![forbid(unsafe_code)]

//! Declarative UI AST (`ViewNode`, `ActionNode`, `ConfirmationDialog`, `Toast`, `Hud`),
//! identity/generation-tagged `UiIntent`, IPC `v1` wire messages, and `aerocast-plugin-v1`
//! JSON-RPC protocol types.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod appearance;

/// Display-only data. Never include action payloads or private source URLs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSection {
    pub heading: &'static str,
    pub title_lines: usize,
    pub items: Vec<(String, String)>,
    pub empty: &'static str,
}

/// The launcher menu and the shortcut catalog share these destinations.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppMenuEntry {
    Feedback,
    Manual,
    Changelog,
    About,
    Settings,
}

impl AppMenuEntry {
    pub const LINKS: [Self; 4] = [Self::Feedback, Self::Manual, Self::Changelog, Self::About];

    pub fn label(self) -> &'static str {
        match self {
            Self::Feedback => "Send Feedback",
            Self::Manual => "Manual",
            Self::Changelog => "Changelog",
            Self::About => "About AeroCast",
            Self::Settings => "Settings",
        }
    }

    pub fn action(self) -> &'static str {
        match self {
            Self::Feedback => "feedback",
            Self::Manual => "manual",
            Self::Changelog => "changelog",
            Self::About => "about",
            Self::Settings => "search",
        }
    }

    pub fn url(self) -> Option<&'static str> {
        match self {
            Self::Feedback => Some("https://github.com/accolver/aerocast/issues/new"),
            Self::Manual => Some("https://github.com/accolver/aerocast#readme"),
            Self::Changelog => Some("https://github.com/accolver/aerocast/commits/main/"),
            Self::About => Some("https://github.com/accolver/aerocast"),
            Self::Settings => None,
        }
    }
}

/// Monotonic overlay session identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId(pub u64);

/// Monotonic navigation frame identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FrameId(pub u64);

/// Monotonic view render generation for index-relative navigation safety.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ViewGen(pub u64);

/// Monotonic query generation for async result superseding (`I8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct QueryGen(pub u64);

/// Stable item identifier within a frame (`I6` target-identity safety).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ItemId(pub String);

/// Stable action identifier within an item's ActionPanel.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ActionId(pub String);

/// Canonical collision-free command key scoped by `<plugin-id>:<command-id>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct StableCommandKey(pub String);

impl StableCommandKey {
    pub fn new(plugin_id: &str, command_id: &str) -> Self {
        Self(format!("{plugin_id}:{command_id}"))
    }

    pub fn plugin_id(&self) -> Option<&str> {
        self.0.split_once(':').map(|(p, _)| p)
    }

    pub fn command_id(&self) -> Option<&str> {
        self.0.split_once(':').map(|(_, c)| c)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Complete declarative snapshot sent from Brain (`cast-daemon`) to UI (`cast-ui`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiSnapshot {
    /// Last native query edit processed (including rejected edits).
    #[serde(default)]
    pub edit_ack: u64,
    pub lock_epoch: u64,
    pub visible: bool,
    pub session_id: Option<SessionId>,
    pub active_view: Option<ViewNode>,
    pub breadcrumbs: Vec<String>,
    #[serde(default)]
    pub breadcrumb_labels: Vec<String>,
    pub action_panel: Option<ActionPanelModel>,
    pub confirmation: Option<ConfirmationDialogModel>,
    pub toast: Option<ToastModel>,
    pub hud: Option<HudModel>,
}

impl UiSnapshot {
    pub fn hidden(lock_epoch: u64) -> Self {
        Self {
            edit_ack: 0,
            lock_epoch,
            visible: false,
            session_id: None,
            active_view: None,
            breadcrumbs: Vec::new(),
            breadcrumb_labels: Vec::new(),
            action_panel: None,
            confirmation: None,
            toast: None,
            hud: None,
        }
    }
}

/// Declarative view primitives rendered natively by GPUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewNode {
    List {
        #[serde(default)]
        settings: bool,
        frame_id: FrameId,
        view_gen: ViewGen,
        search_placeholder: String,
        query: String,
        is_loading: bool,
        sections: Vec<ListSection>,
        selected_index: Option<usize>,
        detail_pane: Option<DetailPane>,
        empty_state: Option<EmptyState>,
        #[serde(default)]
        filter: Option<ListFilter>,
        #[serde(default)]
        checklist: Option<Checklist>,
    },
    Grid {
        frame_id: FrameId,
        view_gen: ViewGen,
        search_placeholder: String,
        query: String,
        columns: u8,
        is_loading: bool,
        sections: Vec<ListSection>,
        selected_index: Option<usize>,
        #[serde(default)]
        empty_state: Option<EmptyState>,
        #[serde(default)]
        filter: Option<ListFilter>,
    },
    Detail {
        frame_id: FrameId,
        view_gen: ViewGen,
        title: String,
        markdown: String,
        metadata: Vec<MetadataEntry>,
        is_loading: bool,
        actions: Vec<ActionNode>,
    },
    Form {
        frame_id: FrameId,
        view_gen: ViewGen,
        title: String,
        submit_label: String,
        fields: Vec<FormField>,
        #[serde(default)]
        focused_index: usize,
        validation_errors: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListSection {
    pub title: Option<String>,
    pub items: Vec<ListItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilterOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListFilter {
    pub options: Vec<FilterOption>,
    pub selected: String,
}

/// Multi-select presentation for a list. `checked`/`unchecked` cover the
/// currently rendered rows; `selected`/`total` count every row, filtered or not.
/// Rows in neither set render normally.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checklist {
    pub checked: Vec<ItemId>,
    pub unchecked: Vec<ItemId>,
    pub selected: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListItem {
    pub id: ItemId,
    pub stable_key: StableCommandKey,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: IconSpec,
    pub accessories: Vec<Accessory>,
    pub actions: Vec<ActionNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IconSpec {
    Emoji(String),
    Symbol(String),
    AppPath(String),
    FilePath { path: String, is_dir: bool },
    Badge { text: String, accent: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accessory {
    pub text: String,
    pub tag: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailPane {
    /// Nearby clipboard rows only. Private thumbnails never cross the wire.
    #[serde(skip)]
    pub thumbnails: BTreeMap<String, String>,
    pub markdown: String,
    pub metadata: Vec<MetadataEntry>,
    /// Render literal text without inspecting links, colors or local paths.
    #[serde(default)]
    pub plain_text: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataEntry {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyState {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionNode {
    pub id: ActionId,
    pub title: String,
    pub shortcut: Option<String>,
    pub destructive: bool,
    pub section: Option<String>,
}

/// Local action keys are independent of user-configured global hotkeys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalEnter {
    Plain,
    Mod,
    ModShift,
}

impl LocalEnter {
    /// Plain Enter runs the primary action. Modified Enter must be explicitly
    /// and uniquely assigned, even when filtering or reordering actions.
    pub fn resolve(self, actions: &[ActionNode]) -> Option<(usize, &ActionNode)> {
        let hint = match self {
            Self::Plain => return actions.first().map(|action| (0, action)),
            Self::Mod => "Mod+Enter",
            Self::ModShift => "Mod+Shift+Enter",
        };
        let mut matches = actions
            .iter()
            .enumerate()
            .filter(|(_, action)| action.shortcut.as_deref() == Some(hint));
        let found = matches.next()?;
        matches.next().is_none().then_some(found)
    }
}

#[test]
fn modified_enter_never_inherits_an_action_by_position() {
    let action = |id: &str, shortcut: Option<&str>, destructive| ActionNode {
        id: ActionId(id.into()),
        title: id.into(),
        shortcut: shortcut.map(str::to_owned),
        destructive,
        section: None,
    };
    let mut actions = vec![
        action("open", None, false),
        action("delete", None, true),
        action("reset", Some("mod-enter"), true),
    ];
    assert_eq!(LocalEnter::Plain.resolve(&actions), Some((0, &actions[0])));
    assert_eq!(LocalEnter::Mod.resolve(&actions), None);
    assert_eq!(LocalEnter::ModShift.resolve(&actions), None);
    actions.push(action("copy", Some("Mod+Enter"), false));
    assert_eq!(LocalEnter::Mod.resolve(&actions), Some((3, &actions[3])));
    assert_eq!(LocalEnter::ModShift.resolve(&actions), None);
    actions[1].shortcut = Some("Mod+Enter".into());
    assert_eq!(LocalEnter::Mod.resolve(&actions), None);
    actions.pop();
    assert_eq!(LocalEnter::Mod.resolve(&actions), Some((1, &actions[1])));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionPanelModel {
    #[serde(default)]
    pub theme_picker: Option<ThemePicker>,
    #[serde(default)]
    pub recorder: Option<ShortcutRecorder>,
    pub revision: u64,
    pub filter_query: String,
    pub actions: Vec<ActionNode>,
    pub selected_index: Option<usize>,
    pub target_item_id: Option<ItemId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePicker {
    /// System and custom palettes have no matching fixed preset.
    pub current: Option<ActionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutRecorder {
    pub key: String,
    pub title: String,
    pub alias: bool,
    pub current: Option<String>,
    pub candidate: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShortcutEdit {
    Start(ActionId),
    Input(String),
    Backspace,
    Clear,
    Save,
}

impl ActionPanelModel {
    pub fn run_selected(&self, session_id: SessionId) -> Option<UiIntent> {
        Some(UiIntent::ActionPanelRunSelected {
            session_id,
            revision: self.revision,
            action_id: self.actions.get(self.selected_index?)?.id.clone(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmFocus {
    Cancel,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfirmationDialogModel {
    pub confirm_gen: u64,
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub destructive: bool,
    pub focus: ConfirmFocus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToastStyle {
    Info,
    Success,
    Warning,
    Failure,
    Animated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToastModel {
    #[serde(default)]
    pub id: u64,
    pub style: ToastStyle,
    pub title: String,
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transient: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudModel {
    pub message: String,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormField {
    pub id: String,
    pub label: String,
    pub placeholder: String,
    pub kind: FormFieldKind,
    pub value: String,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FormFieldKind {
    Text,
    Password,
    TextArea,
    Checkbox,
    DatePicker,
    TimePicker,
    Dropdown { options: Vec<(String, String)> },
    TagPicker { options: Vec<(String, String)> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryDeleteUnit {
    Word,
    Line,
}

/// Typed user interaction intents emitted from `cast-ui` to Brain (`cast-daemon`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiIntent {
    ReplaceQuery {
        session_id: SessionId,
        frame_id: FrameId,
        panel_revision: Option<u64>,
        serial: u64,
        expected: String,
        query: String,
        typed: bool,
    },
    EditShortcut {
        session_id: SessionId,
        revision: u64,
        edit: ShortcutEdit,
    },
    /// Apply against the state owner's current text, not the last painted frame.
    /// None is backspace.
    EditQuery {
        session_id: SessionId,
        frame_id: FrameId,
        panel: bool,
        insert: Option<String>,
    },
    /// Delete a word (`Alt+Backspace` / Linux `Ctrl+Backspace`) or full line (`Cmd+Backspace`).
    DeleteQuery {
        session_id: SessionId,
        frame_id: FrameId,
        panel: bool,
        unit: QueryDeleteUnit,
    },
    /// Auto-complete the selected directory item into the query bar (`Tab`).
    AutocompleteSelection {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
        target_item_id: ItemId,
    },
    /// Open the completed directory path when `Enter` is pressed on an empty directory listing.
    SubmitCurrentPath {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
    },
    /// Cycle the top-right list filter dropdown (`Cmd+P` on macOS, `Alt+P` on Linux).
    CycleListFilter {
        session_id: SessionId,
        frame_id: FrameId,
    },
    /// Explicitly select a filter option by id from the top-right dropdown.
    SetListFilter {
        session_id: SessionId,
        frame_id: FrameId,
        filter_id: String,
    },
    QueryChanged {
        session_id: SessionId,
        frame_id: FrameId,
        query: String,
    },
    MoveSelection {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
        delta: i32,
    },
    SelectIndex {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
        index: usize,
    },
    /// Keyboard and double-click activations must still match the painted selection.
    ActivateSelection {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
        target_item_id: ItemId,
        action_id: ActionId,
    },
    /// Resolved action, including calls from the action panel.
    Activate {
        session_id: SessionId,
        frame_id: FrameId,
        target_item_id: ItemId,
        action_id: ActionId,
    },
    /// Secondary activation (`Mod+Enter`).
    ActivateSecondary {
        session_id: SessionId,
        frame_id: FrameId,
        target_item_id: ItemId,
    },
    ToggleActionPanel {
        session_id: SessionId,
        frame_id: FrameId,
    },
    ToggleSelectionActionPanel {
        session_id: SessionId,
        frame_id: FrameId,
        view_gen: ViewGen,
        target_item_id: ItemId,
    },
    ActionPanelQueryChanged {
        session_id: SessionId,
        query: String,
    },
    ActionPanelMove {
        session_id: SessionId,
        delta: i32,
    },
    OpenSettings {
        session_id: SessionId,
    },
    ActionPanelClick {
        session_id: SessionId,
        revision: u64,
        index: usize,
        action_id: ActionId,
    },
    ActionPanelRunSelected {
        session_id: SessionId,
        revision: u64,
        action_id: ActionId,
    },
    ConfirmationToggleFocus {
        session_id: SessionId,
        confirm_gen: u64,
    },
    ConfirmationConfirm {
        session_id: SessionId,
        confirm_gen: u64,
    },
    ConfirmationCancel {
        session_id: SessionId,
        confirm_gen: u64,
    },
    /// Focus a specific field in an active `ViewNode::Form`.
    FormFocusField {
        session_id: SessionId,
        frame_id: FrameId,
        index: usize,
    },
    /// Move focus forward (`+1`, `Tab`) or backward (`-1`, `Shift+Tab`) in a `ViewNode::Form`.
    FormMoveFocus {
        session_id: SessionId,
        frame_id: FrameId,
        delta: i32,
    },
    /// Replace the value of a field in an active `ViewNode::Form`.
    FormEditField {
        session_id: SessionId,
        frame_id: FrameId,
        field_id: String,
        value: String,
    },
    /// Toggle a checkbox or cycle dropdown/tag option in an active `ViewNode::Form`.
    FormToggleField {
        session_id: SessionId,
        frame_id: FrameId,
        field_id: String,
    },
    /// Submit an active `ViewNode::Form` (`Mod+Enter`).
    FormSubmit {
        session_id: SessionId,
        frame_id: FrameId,
    },
    Escape {
        session_id: SessionId,
    },
    BlurHide,
}

/// Messages sent from Brain to UI over mailbox / private `socketpair`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrainToUi {
    Snapshot(UiSnapshot),
    SessionLockedPurge {
        lock_epoch: u64,
    },
    /// UI-assisted clipboard write (used on Wayland / stock GNOME without `wl-copy`).
    WriteClipboard {
        lock_epoch: u64,
        text: String,
    },
    /// Trigger celebratory confetti particle overlay in GPUI.
    Confetti {
        lock_epoch: u64,
    },
}

/// CLI / Daemon IPC v1 requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Toggle,
    Show,
    Hide,
    Status,
    Doctor,
    ReloadConfig,
    PluginList,
    PluginGrant { plugin_id: String },
    PluginRevoke { plugin_id: String },
    OpenDeeplink { url: String },
    RunCommand { stable_key: String, args: Vec<String> },
}

/// CLI / Daemon IPC v1 responses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok {
        message: Option<String>,
        data: Option<serde_json::Value>,
    },
    Error {
        code: String,
        message: String,
    },
}

/// Wire protocol messages for `aerocast-plugin-v1` (out-of-process Tier 2/3 plugin hosts).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum PluginRpcToGuest {
    Init {
        plugin_id: String,
        preferences: BTreeMap<String, String>,
        capabilities: Vec<String>,
        #[serde(default)]
        support_path: String,
        #[serde(default)]
        assets_path: String,
        #[serde(default)]
        appearance: String,
    },
    InvokeCommand {
        session_id: SessionId,
        command_id: String,
        arguments: BTreeMap<String, String>,
        fallback_text: Option<String>,
        #[serde(default)]
        launch_context: Option<serde_json::Value>,
    },
    QueryChanged {
        session_id: SessionId,
        frame_id: FrameId,
        query_gen: QueryGen,
        query: String,
    },
    FilterChanged {
        session_id: SessionId,
        frame_id: FrameId,
        filter_id: String,
    },
    ExecuteAction {
        session_id: SessionId,
        frame_id: FrameId,
        target_item_id: Option<ItemId>,
        action_id: ActionId,
    },
    SubmitForm {
        session_id: SessionId,
        frame_id: FrameId,
        values: BTreeMap<String, String>,
    },
    PopView {
        session_id: SessionId,
        frame_id: FrameId,
    },
    UiIntent {
        intent: UiIntent,
    },
    HostResponse {
        request_id: u64,
        ok: bool,
        #[serde(default)]
        result: Option<serde_json::Value>,
        #[serde(default)]
        error: Option<String>,
    },
    IndexRefresh,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum PluginRpcToHost {
    RenderTree {
        session_id: SessionId,
        frame_id: FrameId,
        view: ViewNode,
    },
    PushView {
        session_id: SessionId,
        frame_id: FrameId,
        view: ViewNode,
    },
    PopView {
        session_id: SessionId,
    },
    PopToRoot {
        session_id: SessionId,
        #[serde(default)]
        clear_search_bar: bool,
    },
    CloseMainWindow {
        session_id: SessionId,
        #[serde(default)]
        clear_root_search: bool,
    },
    ShowToast(ToastModel),
    ShowHud(HudModel),
    HostRequest {
        request_id: u64,
        op: String,
        #[serde(default)]
        params: serde_json::Value,
    },
    CommandComplete,
    Error {
        message: String,
    },
}
