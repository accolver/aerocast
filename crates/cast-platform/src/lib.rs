#![forbid(unsafe_code)]

//! Pure platform abstraction traits, capability bitflags, and deterministic injected clocks
//! (`SimInstant`, `SimWallTime`) so `cast-core` has zero direct OS clock or syscall reads (`I9`).

use bitflags::bitflags;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use thiserror::Error;
use zeroize::Zeroizing;
pub mod app_icon;
pub mod clipboard;
pub mod hotkey;

pub mod system;

/// Deterministic monotonic timestamp in milliseconds (replaces `std::time::Instant` in core).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct SimInstant(pub u64);

impl SimInstant {
    pub const fn from_millis(ms: u64) -> Self {
        Self(ms)
    }

    pub const fn as_millis(self) -> u64 {
        self.0
    }

    pub const fn saturating_add_ms(self, delta_ms: u64) -> Self {
        Self(self.0.saturating_add(delta_ms))
    }

    pub const fn saturating_duration_since(self, earlier: Self) -> u64 {
        self.0.saturating_sub(earlier.0)
    }
}

/// Deterministic wall-clock Unix epoch timestamp in seconds (replaces `std::time::SystemTime` in core).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct SimWallTime(pub i64);

impl SimWallTime {
    pub const fn from_epoch_secs(secs: i64) -> Self {
        Self(secs)
    }

    pub const fn epoch_secs(self) -> i64 {
        self.0
    }
}

/// Deterministic clock trait injected into core & tests.
pub trait Clock: Send + Sync {
    fn monotonic_now(&self) -> SimInstant;
    fn wall_now(&self) -> SimWallTime;
}

/// Controllable in-memory clock for L1/L4 deterministic testing.
#[derive(Debug, Clone, Default)]
pub struct SimClock {
    inner: Arc<Mutex<(SimInstant, SimWallTime)>>,
}

impl SimClock {
    pub fn new(monotonic_ms: u64, wall_secs: i64) -> Self {
        Self {
            inner: Arc::new(Mutex::new((
                SimInstant::from_millis(monotonic_ms),
                SimWallTime::from_epoch_secs(wall_secs),
            ))),
        }
    }

    pub fn advance_ms(&self, delta_ms: u64) {
        let mut guard = self.inner.lock().expect("sim clock poisoned");
        guard.0 = guard.0.saturating_add_ms(delta_ms);
        guard.1 = SimWallTime(guard.1.0.saturating_add((delta_ms / 1000) as i64));
    }

    pub fn set_wall(&self, wall: SimWallTime) {
        let mut guard = self.inner.lock().expect("sim clock poisoned");
        guard.1 = wall;
    }
}

impl Clock for SimClock {
    fn monotonic_now(&self) -> SimInstant {
        self.inner.lock().expect("sim clock poisoned").0
    }

    fn wall_now(&self) -> SimWallTime {
        self.inner.lock().expect("sim clock poisoned").1
    }
}

/// Operating system profile for 5-profile config layering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OsProfile {
    Macos,
    LinuxWaylandLayerShell,
    LinuxWaylandGnome,
    LinuxX11,
    Windows,
}

impl OsProfile {
    pub const ALL: [OsProfile; 5] = [
        OsProfile::Macos,
        OsProfile::LinuxWaylandLayerShell,
        OsProfile::LinuxWaylandGnome,
        OsProfile::LinuxX11,
        OsProfile::Windows,
    ];

    pub fn current_default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            Self::LinuxWaylandLayerShell
        }
    }

    pub fn family(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::LinuxWaylandLayerShell | Self::LinuxWaylandGnome | Self::LinuxX11 => "linux",
            Self::Windows => "windows",
        }
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub struct BackendCapabilities: u32 {
        const GLOBAL_HOTKEYS        = 1 << 0;
        const CLIPBOARD_WATCH       = 1 << 1;
        const CLIPBOARD_SOURCE_APP  = 1 << 2;
        const SYNTHETIC_PASTE       = 1 << 3;
        const LAYER_SHELL           = 1 << 4;
        const DARK_MODE_TOGGLE      = 1 << 5;
        const AUDIO_SWITCH          = 1 << 6;
        const FILE_SEARCH           = 1 << 7;
        /// Foreground text with source, format, size and deadline checks.
        const FILTERED_CLIPBOARD_TEXT = 1 << 8;
        const CONCEALED_CLIPBOARD_WRITE = 1 << 9;
        const CLIPBOARD_ECHO_NONCE = 1 << 10;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontmostApp {
    pub pid: u32,
    pub process_start_time: u64,
    pub app_id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledApp {
    pub app_id: String,
    pub name: String,
    pub path: PathBuf,
    pub keywords: Vec<String>,
}

mod app_commands;
pub mod settings;
pub use app_commands::{AppCommand, NamedNote};

/// Final argument check for explicit desktop launchers. The extension host
/// separately authorizes the domain or canonical filesystem root.
pub fn validate_open_with_target(target: &str) -> Result<(), PlatformError> {
    if !target.chars().any(char::is_control)
        && (std::path::Path::new(target).is_absolute()
            || (target.starts_with("https://") || target.starts_with("http://"))
                && url::Url::parse(target).is_ok_and(|url| {
                    url.has_host() && url.username().is_empty() && url.password().is_none()
                }))
    {
        return Ok(());
    }
    Err(PlatformError::Failed("invalid application target".into()))
}

/// One menu item from the currently active application's menu bar hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppMenuItem {
    pub path: Vec<String>,
    pub title: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardSensitivity {
    Normal,
    Concealed,
    Transient,
    AutoGenerated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardCapture {
    pub text: String,
    pub sensitivity: ClipboardSensitivity,
    pub source_app_id: Option<String>,
    pub echo_nonce: Option<[u8; 16]>,
}

/// Contract for foreground plain-text clipboard access. Providers must enforce
/// the deadline, source/format checks and size limit *before* reading payloads.
/// Recheck `live` after blocking steps and before requesting or fetching text.
/// File lists, URI offers, concealed/transient data and unattributed offers
/// are not eligible even when the OS can coerce them into strings.
pub struct ClipboardTextPolicy {
    pub excluded_apps: Vec<String>,
    pub max_bytes: usize,
    pub deadline: std::time::Instant,
    pub cancelled: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl ClipboardTextPolicy {
    pub fn live(&self) -> bool {
        std::time::Instant::now() < self.deadline && !(self.cancelled)()
    }

    pub fn permits(&self, capture: &ClipboardCapture) -> bool {
        self.live()
            && capture.sensitivity == ClipboardSensitivity::Normal
            && !capture.text.is_empty()
            && capture.text.len() <= self.max_bytes
            && capture.source_app_id.as_deref().map(str::trim).is_some_and(|app| {
                !app.is_empty()
                    && !self.excluded_apps.iter().any(|s| s.trim().eq_ignore_ascii_case(app))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteOutcome {
    Pasted,
    FallbackCopiedOnly { reason: String },
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("unsupported on this platform: {0}")]
    Unsupported(String),
    #[error("operation failed: {0}")]
    Failed(String),
}

#[derive(Debug, Error)]
pub enum KeychainError {
    #[error("keychain is locked")]
    Locked,
    #[error("keychain unavailable")]
    Unavailable,
    #[error("keychain access denied")]
    AccessDenied,
    #[error("keychain io error: {0}")]
    Io(String),
}

pub const MAX_SEARCH_QUERY_BYTES: usize = 1024;

/// Native collectors and command actions must agree on which paths can be
/// displayed and dispatched unchanged, before charging the result quota.
pub fn valid_file_search_path(path: &str) -> bool {
    std::path::Path::new(path).is_absolute()
        && path.len() <= 4096
        && path.trim() == path
        && !path.chars().any(|c| {
            c.is_control()
                || matches!(c as u32, 0x061c | 0x200b..=0x200f | 0x2028..=0x202e
                    | 0x2066..=0x2069 | 0xfeff)
        })
}

#[derive(Clone, Debug, Default)]
pub struct FileSearchOptions {
    pub scopes: Vec<std::path::PathBuf>,
    pub ignores: Vec<String>,
    pub show_hidden: bool,
    /// Include Spotlight-indexed text for plain (non-path) queries on macOS.
    pub search_contents: bool,
}

impl FileSearchOptions {
    pub fn allows(&self, path: &std::path::Path, explicit_path: bool) -> bool {
        if !self.scopes.is_empty() && !self.scopes.iter().any(|root| path.starts_with(root)) {
            return false;
        }
        if path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        {
            return false;
        }
        let relative = self
            .scopes
            .iter()
            .find_map(|root| path.strip_prefix(root).ok())
            .unwrap_or(path);
        if !explicit_path
            && !self.show_hidden
            && relative.iter().any(|s| s.as_encoded_bytes().starts_with(b"."))
        {
            return false;
        }
        !self.ignores.iter().any(|rule| {
            if std::path::Path::new(rule).is_absolute() {
                path.starts_with(rule)
            } else if let Some(suffix) = rule.strip_prefix('*') {
                path.iter()
                    .any(|s| s.as_encoded_bytes().ends_with(suffix.as_bytes()))
            } else {
                path.iter().any(|s| s == rule.as_str())
            }
        })
    }
}

pub trait FileSearchBackend: Send + Sync {
    fn search_files_with_options(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        options: &FileSearchOptions,
    ) -> Result<Vec<String>, PlatformError> {
        // Adapters without native scope support may return a curated list for
        // empty input. Preserve those explicit entries, subject to exclusions.
        let explicit = query.is_empty() || query.starts_with(['/', '~']);
        let mut paths = self.search_files(query, limit.max(400), cancelled)?;
        paths.retain(|p| options.allows(p.as_ref(), explicit));
        paths.truncate(limit);
        Ok(paths)
    }

    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, PlatformError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepEvent {
    Unavailable,
    Awake,
    Preparing,
}

/// Core platform backend trait implemented per OS (`cast-backend-macos`, etc.) and mocked in tests.
pub trait PlatformBackend: Send + Sync {
    fn file_search(&self) -> Option<&dyn FileSearchBackend> {
        None
    }
    fn system(&self) -> Option<&dyn system::SystemActionsBackend> {
        None
    }
    /// Native media metadata for opt-in widgets, never queried during indexing.
    fn now_playing(&self, _cancelled: &dyn Fn() -> bool) -> Option<(String, String)> {
        None
    }
    fn watch_sleep(&self, notify: &mut dyn FnMut(SleepEvent)) {
        notify(SleepEvent::Unavailable);
    }
    fn watch_clipboard(&self, _watch: &dyn clipboard::Watch) {}
    fn profile(&self) -> OsProfile;
    fn capabilities(&self) -> BackendCapabilities;
    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError>;
    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError>;
    fn supports_app_command(&self, _app: &InstalledApp, _command: AppCommand) -> bool {
        false
    }
    /// Run only in the selected application, never through a default handler.
    fn run_app_command(
        &self,
        _app: &InstalledApp,
        _command: AppCommand,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("application command".into()))
    }
    fn run_named_note(&self, _app: &InstalledApp, _note: &NamedNote) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("named note".into()))
    }
    fn open_url_or_path(&self, target: &str) -> Result<(), PlatformError>;
    /// Open an authorized target using an entry returned by `discover_apps`.
    /// Never fall back to the default handler for an explicit app selection.
    fn open_url_or_path_with(
        &self,
        _target: &str,
        _app: &InstalledApp,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("named application".into()))
    }
    fn frontmost_app(&self) -> Option<FrontmostApp>;
    /// Return only verified, bounded plain text. No raw UI clipboard fallback.
    fn read_filtered_text(&self, _policy: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
        None
    }
    /// Concealed writes must fail closed. Ordinary writes carry the nonce only
    /// when CLIPBOARD_ECHO_NONCE is advertised.
    fn write_clipboard(
        &self,
        text: &str,
        concealed: bool,
        echo_nonce: [u8; 16],
    ) -> Result<(), PlatformError>;
    fn paste_to_origin_app(
        &self,
        expected: &FrontmostApp,
        text: &str,
        echo_nonce: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError>;
    /// Read currently selected text from the frontmost application (AX/primary selection).
    fn selected_text(&self) -> Result<String, PlatformError> {
        Err(PlatformError::Unsupported(
            "selected text is unavailable on this backend".into(),
        ))
    }
    /// Read currently selected file paths from Finder or the active file manager.
    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, PlatformError> {
        Err(PlatformError::Unsupported(
            "file manager selection is unavailable on this backend".into(),
        ))
    }
    /// Enumerate menu bar items of the frontmost application.
    fn app_menu_items(&self) -> Result<Vec<AppMenuItem>, PlatformError> {
        Err(PlatformError::Unsupported(
            "application menu search is unavailable on this backend".into(),
        ))
    }
    /// Invoke a menu bar item by its breadcrumb path on the frontmost application.
    fn invoke_app_menu_item(&self, _path: &[String]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "application menu invocation is unavailable on this backend".into(),
        ))
    }
    /// Sample a pixel color from the screen via a native eyedropper (`#RRGGBB`).
    fn pick_screen_color(&self) -> Result<String, PlatformError> {
        Err(PlatformError::Unsupported(
            "screen eyedropper is unavailable on this backend".into(),
        ))
    }
    /// Safely move user-owned paths to the OS Trash (never `rm -rf`).
    fn trash_paths(&self, _paths: &[PathBuf]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "trash operation is unavailable on this backend".into(),
        ))
    }
    fn is_session_locked(&self) -> bool;

    /// None means unavailable: purge the session, but never claim a verified lock.
    fn watch_session_observations(&self, notify: &mut dyn FnMut(Option<bool>)) {
        self.watch_session(&mut |locked| notify(Some(locked)));
    }

    /// Runs on a dedicated watcher thread, never the UI or state owner.
    fn watch_session(&self, notify: &mut dyn FnMut(bool)) {
        loop {
            notify(self.is_session_locked());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

pub trait KeychainBackend: Send + Sync {
    fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError>;
    fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError>;
}

/// Deterministic mock platform backend for L1/L4 tests and headless Linux development.
#[derive(Debug, Default)]
pub struct MockPlatformBackend {
    pub files: Mutex<Vec<String>>,
    pub profile: Option<OsProfile>,
    pub caps: Option<BackendCapabilities>,
    pub apps: Mutex<Vec<InstalledApp>>,
    pub frontmost: Mutex<Option<FrontmostApp>>,
    pub launched: Mutex<Vec<String>>,
    pub opened: Mutex<Vec<String>>,
    pub opened_with: Mutex<Vec<(String, String)>>,
    pub clipboard: Mutex<Option<String>>,
    pub clipboard_capture: Mutex<Option<ClipboardCapture>>,
    pub clipboard_write_unavailable: bool,
    pub fail_clipboard_write: Mutex<bool>,
    pub locked: Mutex<bool>,
    pub selected_text: Mutex<Option<String>>,
    pub selected_finder_items: Mutex<Vec<PathBuf>>,
    pub menu_items: Mutex<Vec<AppMenuItem>>,
    pub invoked_menu_items: Mutex<Vec<Vec<String>>>,
    pub picked_color: Mutex<Option<String>>,
    pub trashed_paths: Mutex<Vec<PathBuf>>,
}

impl MockPlatformBackend {
    pub fn with_apps(apps: Vec<InstalledApp>) -> Self {
        Self {
            apps: Mutex::new(apps),
            ..Default::default()
        }
    }
}

impl FileSearchBackend for MockPlatformBackend {
    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, PlatformError> {
        Ok(self.files.lock().unwrap().iter()
            .filter(|p| !cancelled() && p.contains(query))
            .take(limit)
            .cloned()
            .collect())
    }
}

impl PlatformBackend for MockPlatformBackend {
    fn file_search(&self) -> Option<&dyn FileSearchBackend> {
        Some(self)
    }
    fn profile(&self) -> OsProfile {
        self.profile.unwrap_or_else(OsProfile::current_default)
    }

    fn capabilities(&self) -> BackendCapabilities {
        self.caps.unwrap_or(
            BackendCapabilities::GLOBAL_HOTKEYS
                | BackendCapabilities::CLIPBOARD_WATCH
                | BackendCapabilities::CLIPBOARD_SOURCE_APP
                | BackendCapabilities::SYNTHETIC_PASTE,
        )
    }

    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        Ok(self.apps.lock().expect("mock apps").clone())
    }

    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError> {
        self.launched.lock().expect("mock launched").push(app.app_id.clone());
        Ok(())
    }

    fn open_url_or_path(&self, target: &str) -> Result<(), PlatformError> {
        self.opened.lock().expect("mock opened").push(target.to_string());
        Ok(())
    }

    fn open_url_or_path_with(&self, target: &str, app: &InstalledApp) -> Result<(), PlatformError> {
        validate_open_with_target(target)?;
        self.opened_with.lock().expect("mock opened_with")
            .push((target.to_string(), app.app_id.clone()));
        Ok(())
    }

    fn frontmost_app(&self) -> Option<FrontmostApp> {
        self.frontmost.lock().expect("mock frontmost").clone()
    }

    fn read_filtered_text(&self, policy: &ClipboardTextPolicy) -> Option<ClipboardCapture> {
        self.clipboard_capture.lock().unwrap().as_ref()
            .filter(|capture| policy.permits(capture)).cloned()
    }

    fn write_clipboard(
        &self,
        text: &str,
        _concealed: bool,
        _echo_nonce: [u8; 16],
    ) -> Result<(), PlatformError> {
        if self.clipboard_write_unavailable {
            return Err(PlatformError::Unsupported("clipboard unavailable".into()));
        }
        if *self.fail_clipboard_write.lock().unwrap() {
            return Err(PlatformError::Failed("mock write rejected".into()));
        }
        *self.clipboard.lock().expect("mock clipboard") = Some(text.to_string());
        Ok(())
    }

    fn paste_to_origin_app(
        &self,
        _expected: &FrontmostApp,
        text: &str,
        _echo_nonce: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        *self.clipboard.lock().expect("mock clipboard") = Some(text.to_string());
        if self.capabilities().contains(BackendCapabilities::SYNTHETIC_PASTE) {
            Ok(PasteOutcome::Pasted)
        } else {
            Ok(PasteOutcome::FallbackCopiedOnly {
                reason: "synthetic paste unavailable".into(),
            })
        }
    }

    fn selected_text(&self) -> Result<String, PlatformError> {
        self.selected_text
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| PlatformError::Failed("no text selected".into()))
    }

    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, PlatformError> {
        Ok(self.selected_finder_items.lock().unwrap().clone())
    }

    fn app_menu_items(&self) -> Result<Vec<AppMenuItem>, PlatformError> {
        Ok(self.menu_items.lock().unwrap().clone())
    }

    fn invoke_app_menu_item(&self, path: &[String]) -> Result<(), PlatformError> {
        self.invoked_menu_items
            .lock()
            .unwrap()
            .push(path.to_vec());
        Ok(())
    }

    fn pick_screen_color(&self) -> Result<String, PlatformError> {
        self.picked_color
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| PlatformError::Failed("color picker cancelled".into()))
    }

    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        self.trashed_paths
            .lock()
            .unwrap()
            .extend(paths.iter().cloned());
        Ok(())
    }

    fn is_session_locked(&self) -> bool {
        *self.locked.lock().expect("mock locked")
    }
}
