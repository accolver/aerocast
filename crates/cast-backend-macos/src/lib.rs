//! macOS native platform backend (`v0.2.0`):
//! - `.app` bundle discovery across `/Applications`, `/System/Applications`, `/System/Applications/Utilities`, `~/Applications`
//! - Carbon `RegisterEventHotKey` global shortcut (zero Accessibility/Input Monitoring required!)
//! - `NSApplicationActivationPolicy::Accessory` (no Dock icon, preserves active app's menu bar)
//! - `NSPasteboard` clipboard write (with `org.nspasteboard.ConcealedType` support)
//! - `open` app / URL / path launching & `NSWorkspace::frontmostApplication()`

use cast_platform::{
    AppCommand, AppMenuItem, BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome,
    PlatformBackend, PlatformError,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod capabilities;
#[cfg(any(target_os = "macos", test))]
mod hotkey_policy;
#[cfg(target_os = "macos")]
pub use hotkey_policy::{CommandHotkey, HotkeyReport};
#[cfg(any(target_os = "macos", test))]
pub mod input_source;
#[cfg(target_os = "macos")]
pub mod menu_bar;
#[cfg(any(target_os = "macos", all(test, unix)))]
pub mod login;

#[cfg(target_os = "macos")]
mod system;
#[cfg(target_os = "macos")]
#[path = "../../system_runner.rs"]
mod system_runner;

pub struct MacOsBackend;

impl MacOsBackend {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacOsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl cast_platform::FileSearchBackend for MacOsBackend {
    fn search_files_with_options(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        options: &cast_platform::FileSearchOptions,
    ) -> Result<Vec<String>, PlatformError> {
        cast_file_search::macos_with_options(query, limit, cancelled, options)
    }

    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, PlatformError> {
        cast_file_search::macos(query, limit, cancelled)
    }
}

fn named_application_command(path: &Path, target: &str) -> Result<Command, PlatformError> {
    cast_platform::validate_open_with_target(target)?;
    open_in_bundle(path, target.as_ref())
}

fn is_bundle_path(path: &Path) -> bool {
    path.is_absolute() && path.extension().and_then(|s| s.to_str()) == Some("app")
}

fn open_in_bundle(path: &Path, target: &std::ffi::OsStr) -> Result<Command, PlatformError> {
    if !is_bundle_path(path) {
        return Err(PlatformError::Failed("expected an application bundle".into()));
    }
    let mut cmd = Command::new("/usr/bin/open");
    cmd.arg("-a").arg(path).arg("--").arg(target)
        .stderr(std::process::Stdio::null());
    Ok(cmd)
}

const FINDER_PATH: &str = "/System/Library/CoreServices/Finder.app";

mod app_commands;
use app_commands::app_command_target;

impl PlatformBackend for MacOsBackend {
    fn file_search(&self) -> Option<&dyn cast_platform::FileSearchBackend> {
        Some(self)
    }

    #[cfg(target_os = "macos")]
    fn system(&self) -> Option<&dyn cast_platform::system::SystemActionsBackend> {
        Some(self)
    }

    #[cfg(target_os = "macos")]
    fn watch_sleep(&self, notify: &mut dyn FnMut(cast_platform::SleepEvent)) {
        macos_native::watch_sleep(notify);
    }
    #[cfg(target_os = "macos")]
    fn watch_clipboard(&self, watch: &dyn cast_platform::clipboard::Watch) {
        macos_native::watch(watch);
    }
    fn profile(&self) -> OsProfile {
        OsProfile::Macos
    }

    fn capabilities(&self) -> BackendCapabilities {
        if !cfg!(target_os = "macos") {
            return BackendCapabilities::empty();
        }
        // A foreground sample is not a pasteboard owner. Do not advertise
        // strict source attribution or filtered text, even with history enabled.
        BackendCapabilities::GLOBAL_HOTKEYS
            | BackendCapabilities::CLIPBOARD_WATCH
            | BackendCapabilities::CONCEALED_CLIPBOARD_WRITE
            | BackendCapabilities::CLIPBOARD_ECHO_NONCE
            | BackendCapabilities::SYNTHETIC_PASTE
            | BackendCapabilities::DARK_MODE_TOGGLE
            | BackendCapabilities::FILE_SEARCH
    }

    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        let mut dirs_to_scan = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Applications/Utilities"),
            PathBuf::from("/System/Library/CoreServices/Applications"),
        ];
        if let Some(home) = dirs::home_dir() {
            dirs_to_scan.push(home.join("Applications"));
        }

        let mut seen_ids = HashSet::new();
        let mut apps = Vec::new();

        for dir in dirs_to_scan {
            scan_app_dir(&dir, 0, &mut seen_ids, &mut apps);
        }

        let finder_path = Path::new(FINDER_PATH);
        if finder_path.exists() {
            if let Some(app) = parse_app_bundle(finder_path) {
                if seen_ids.insert(app.app_id.clone()) {
                    apps.push(app);
                }
            }
        }

        apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(apps)
    }

    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError> {
        self.open_url_or_path(app.path.to_str().ok_or_else(|| {
            PlatformError::Failed("invalid application path".into())
        })?)
    }

    fn supports_app_command(&self, app: &InstalledApp, command: AppCommand) -> bool {
        if command == AppCommand::CreateNamedNote {
            return app.app_id == "md.obsidian" && is_bundle_path(&app.path);
        }
        app_command_target(app, command, dirs::home_dir).is_some()
    }

    fn run_app_command(
        &self,
        app: &InstalledApp,
        command: AppCommand,
    ) -> Result<(), PlatformError> {
        let target = app_command_target(app, command, dirs::home_dir)
            .ok_or_else(|| PlatformError::Unsupported("application command".into()))?;
        app_commands::launch(app, &target)
    }

    fn run_named_note(
        &self,
        app: &InstalledApp,
        note: &cast_platform::NamedNote,
    ) -> Result<(), PlatformError> {
        if !self.supports_app_command(app, AppCommand::CreateNamedNote) {
            return Err(PlatformError::Unsupported("named note".into()));
        }
        let uri = AppCommand::CreateNamedNote
            .obsidian_uri(Some(note))
            .ok_or_else(|| PlatformError::Unsupported("named note".into()))?;
        app_commands::launch(app, uri.as_ref())
    }

    fn open_url_or_path_with(&self, target: &str, app: &InstalledApp) -> Result<(), PlatformError> {
        cast_launch::launch(&mut named_application_command(&app.path, target)?)
    }

    fn open_url_or_path(&self, target: &str) -> Result<(), PlatformError> {
        let expanded = if let Some(rest) = target.strip_prefix("~/") {
            dirs::home_dir()
                .map(|h| h.join(rest).to_string_lossy().to_string())
                .unwrap_or_else(|| target.to_string())
        } else {
            target.to_string()
        };
        if expanded.starts_with('-') {
            return Err(PlatformError::Failed(
                "refusing to pass leading '-' target to /usr/bin/open".into(),
            ));
        }
        cast_launch::launch(Command::new("/usr/bin/open")
            .arg("--")
            .arg(&expanded)
            .stderr(std::process::Stdio::null()))
    }

    fn frontmost_app(&self) -> Option<FrontmostApp> {
        #[cfg(target_os = "macos")]
        {
            macos_native::on_main(macos_native::frontmost_app).flatten()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    fn write_clipboard(
        &self,
        text: &str,
        concealed: bool,
        _echo_nonce: [u8; 16],
    ) -> Result<(), PlatformError> {
        #[cfg(target_os = "macos")]
        {
            let text = zeroize::Zeroizing::new(text.to_owned());
            macos_native::on_main(move || {
                macos_native::write_clipboard(&text, concealed, _echo_nonce)
            })
            .ok_or_else(|| PlatformError::Failed("AppKit main queue unavailable".into()))?
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, concealed);
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn paste_to_origin_app(
        &self,
        expected: &FrontmostApp,
        text: &str,
        echo_nonce: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        self.write_clipboard(text, false, echo_nonce)?;
        #[cfg(target_os = "macos")]
        {
            // The launcher activates itself for keyboard input. Return focus only
            // from our own overlay, never from an app the user switched to.
            let origin = expected.clone();
            if macos_native::on_main(move || macos_native::restore_paste_target(&origin))
                == Some(true)
            {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
                while std::time::Instant::now() < deadline {
                    if self
                        .frontmost_app()
                        .is_some_and(|app| app.pid != std::process::id())
                    {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            Ok(capabilities::native::paste_to_origin_app(
                self.frontmost_app(),
                expected,
            ))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = expected;
            Ok(PasteOutcome::FallbackCopiedOnly {
                reason: "Copied — press Cmd+V".into(),
            })
        }
    }

    fn selected_text(&self) -> Result<String, PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::selected_text()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::selected_finder_items()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn app_menu_items(&self) -> Result<Vec<AppMenuItem>, PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::app_menu_items()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn invoke_app_menu_item(&self, path: &[String]) -> Result<(), PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::invoke_app_menu_item(path)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn pick_screen_color(&self) -> Result<String, PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::pick_screen_color()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        #[cfg(target_os = "macos")]
        {
            capabilities::native::trash_paths(paths)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = paths;
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn is_session_locked(&self) -> bool {
        #[cfg(target_os = "macos")]
        return macos_native::session_locked().unwrap_or(true);
        #[cfg(not(target_os = "macos"))]
        true
    }

    #[cfg(target_os = "macos")]
    fn watch_session_observations(&self, notify: &mut dyn FnMut(Option<bool>)) {
        loop {
            notify(macos_native::session_locked());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

fn scan_app_dir(
    dir: &Path,
    depth: usize,
    seen_ids: &mut HashSet<String>,
    out: &mut Vec<InstalledApp>,
) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("app") {
            if let Some(app) = parse_app_bundle(&path) {
                if seen_ids.insert(app.app_id.clone()) {
                    out.push(app);
                }
            }
        } else if depth < 1 && path.is_dir() {
            // Recurse 1 level into subdirectories like `/Applications/Utilities`
            scan_app_dir(&path, depth + 1, seen_ids, out);
        }
    }
}

fn parse_app_bundle(bundle_path: &Path) -> Option<InstalledApp> {
    let fallback_name = bundle_path.file_stem()?.to_string_lossy().to_string();
    let plist_path = bundle_path.join("Contents/Info.plist");

    let (app_id, display_name) = if let Ok(val) = plist::Value::from_file(&plist_path) {
        let dict = val.as_dictionary();
        let id = dict
            .and_then(|d| d.get("CFBundleIdentifier"))
            .and_then(|v| v.as_string())
            .map(String::from)
            .unwrap_or_else(|| bundle_path.to_string_lossy().to_string());
        let name = dict
            .and_then(|d| {
                d.get("CFBundleDisplayName")
                    .or_else(|| d.get("CFBundleName"))
            })
            .and_then(|v| v.as_string())
            .map(String::from)
            .unwrap_or_else(|| fallback_name.clone());
        (id, name)
    } else {
        (
            bundle_path.to_string_lossy().to_string(),
            fallback_name.clone(),
        )
    };

    let mut keywords = vec![fallback_name];
    if let Some(short) = app_id.split('.').next_back() {
        keywords.push(short.to_string());
    }
    for alias in app_aliases(&app_id) {
        if !keywords.iter().any(|k| k.eq_ignore_ascii_case(alias)) {
            keywords.push((*alias).to_string());
        }
    }

    Some(InstalledApp {
        app_id,
        name: display_name,
        path: bundle_path.to_path_buf(),
        keywords,
    })
}

fn app_aliases(bundle_id: &str) -> &'static [&'static str] {
    match bundle_id.to_ascii_lowercase().as_str() {
        "com.apple.systempreferences" => &[
            "system preferences",
            "preferences",
            "prefs",
            "settings",
            "control panel",
            "config",
            "update",
            "software update",
        ],
        "com.apple.finder" => &["files", "explorer", "folders", "file manager"],
        "com.apple.activitymonitor" => &[
            "task manager",
            "cpu",
            "memory",
            "ram",
            "processes",
            "top",
            "htop",
            "performance",
        ],
        "com.apple.terminal" => &[
            "shell",
            "console",
            "cli",
            "bash",
            "zsh",
            "command line",
            "prompt",
        ],
        "com.mitchellh.ghostty"
        | "com.googlecode.iterm2"
        | "net.kovidgoyal.kitty"
        | "org.alacritty"
        | "dev.warp.warp-stable" => &["terminal", "shell", "console", "cli", "bash", "zsh"],
        "com.apple.safari"
        | "com.google.chrome"
        | "com.brave.browser"
        | "org.mozilla.firefox"
        | "company.thebrowser.browser" => &["browser", "web", "internet"],
        "com.apple.calculator" => &["math", "calc"],
        "com.apple.screenshot.launcher" => &["screenshot", "capture", "snip", "screen recording"],
        "com.apple.diskutility" => &["storage", "drive", "disk", "format", "partition", "ssd"],
        "com.apple.keychainaccess" => &["passwords", "certificates", "secrets", "credentials"],
        "com.apple.passwords" => &["keychain", "login", "credentials", "2fa", "passkeys"],
        "com.apple.console" => &["logs", "syslog", "crash"],
        "com.apple.preview" => &["pdf", "image viewer", "photos"],
        "com.apple.notes" => &["memo", "notepad", "pad"],
        "com.apple.ical" => &["calendar", "schedule", "events", "date"],
        "com.apple.mail" => &["email", "inbox", "messages"],
        "com.apple.mobilesms" => &["imessage", "sms", "text", "chat"],
        "com.apple.facetime" => &["video call", "call", "meeting"],
        "com.apple.appstore" => &["install", "software", "updates", "apps"],
        "com.apple.textedit" => &["editor", "notepad", "txt", "rtf"],
        "com.apple.music" => &["itunes", "songs", "audio"],
        "com.apple.photos" => &["images", "pictures", "gallery"],
        "com.apple.dt.xcode" => &["ide", "swift", "ios", "developer"],
        "com.microsoft.vscode" => &["code", "editor", "ide", "vscode"],
        _ => &[],
    }
}

/// Configures `NSApplicationActivationPolicy::Accessory` on macOS so AeroCast
/// runs without a Dock icon and preserves the frontmost application's menu bar.
pub fn configure_accessory_app() {
    #[cfg(target_os = "macos")]
    {
        macos_native::configure_accessory_app();
    }
}

/// Registers a global hotkey via Carbon `RegisterEventHotKey` (zero Accessibility prompt!).
/// Registration requires the macOS main thread.
pub fn register_global_hotkey(
    hotkey_spec: &str,
    on_trigger: Box<dyn Fn() + Send + Sync + 'static>,
) -> Result<(), PlatformError> {
    #[cfg(target_os = "macos")]
    {
        macos_native::register_carbon_hotkey(hotkey_spec, on_trigger)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (hotkey_spec, on_trigger);
        Err(PlatformError::Unsupported("Carbon requires macOS".into()))
    }
}

#[cfg(target_os = "macos")]
pub use macos_native::replace_command_hotkeys;

#[cfg(target_os = "macos")]
mod macos_native {
    use super::*;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSPasteboard, NSPasteboardTypeString,
        NSWorkspace,
    };
    use objc2_foundation::NSString;
    use std::ffi::c_void;

    /// Only owned Rust data crosses the queue. A queued operation holds a weak
    /// reference so a stalled UI cannot retain or later publish pending secrets.
    pub(super) fn on_main<T: Send + 'static>(
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        use std::sync::{Arc, Mutex, mpsc};
        if MainThreadMarker::new().is_some() {
            return Some(job());
        }
        let pending = Arc::new(Mutex::new(Some(job)));
        let weak = Arc::downgrade(&pending);
        let (tx, rx) = mpsc::sync_channel(1);
        let block = block2::RcBlock::new(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(pending) = weak.upgrade()
                    && let Some(job) = pending.lock().ok().and_then(|mut job| job.take())
                {
                    let _ = tx.try_send(job());
                }
            }));
        });
        // SAFETY: the main queue copies the heap block; all captures are Send.
        unsafe { objc2_foundation::NSOperationQueue::mainQueue().addOperationWithBlock(&block) };
        rx.recv_timeout(std::time::Duration::from_millis(1500)).ok()
    }

    pub fn session_locked() -> Option<bool> {
        use core_foundation::{
            base::{CFType, TCFType},
            boolean::CFBoolean,
            dictionary::{CFDictionary, CFDictionaryRef},
            string::CFString,
        };
        #[link(name = "CoreGraphics", kind = "framework")]
        unsafe extern "C" {
            fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
        }
        // SAFETY: Copy returns a retained dictionary, or null outside a GUI session.
        let raw = unsafe { CGSessionCopyCurrentDictionary() };
        if raw.is_null() {
            return None;
        }
        let session: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_create_rule(raw) };
        let flag = |name: &str| {
            session
                .find(&CFString::new(name))
                .and_then(|v| v.downcast::<CFBoolean>())
                .map(bool::from)
        };
        if flag("CGSSessionScreenIsLocked") == Some(true) {
            Some(true)
        } else if flag("kCGSessionOnConsoleKey") == Some(false) {
            None
        } else {
            Some(false)
        }
    }

    pub fn configure_accessory_app() {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            if let Some(icon) = crate::menu_bar::app_icon_image() {
                // SAFETY: MainThreadMarker proves we are on the AppKit main thread and
                // `icon` is a valid non-null NSImage.
                unsafe { app.setApplicationIconImage(Some(&icon)) };
            }
        }
    }

    fn process_start_time_us(pid: u32) -> u64 {
        if pid == 0 {
            return 0;
        }
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let len = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: PROC_PIDTBSDINFO expects a writable proc_bsdinfo of exactly len bytes.
        let written = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                len,
            )
        };
        if written != len {
            return 0;
        }
        // SAFETY: the kernel populated the full proc_bsdinfo structure.
        let info = unsafe { info.assume_init() };
        if info.pbi_pid != pid || info.pbi_start_tvsec == 0 || info.pbi_start_tvusec >= 1_000_000 {
            return 0;
        }
        info.pbi_start_tvsec
            .saturating_mul(1_000_000)
            .saturating_add(info.pbi_start_tvusec)
    }

    pub(super) fn restore_paste_target(origin: &FrontmostApp) -> bool {
        use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
        let Some(current) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
            return false;
        };
        if current.processIdentifier() as u32 != std::process::id()
            || origin.pid == std::process::id()
            || origin.process_start_time == 0
            || process_start_time_us(origin.pid) != origin.process_start_time
        {
            return false;
        }
        let Some(app) =
            NSRunningApplication::runningApplicationWithProcessIdentifier(origin.pid as i32)
        else {
            return false;
        };
        app.bundleIdentifier()
            .is_some_and(|id| id.to_string() == origin.app_id)
            && app.activateWithOptions(NSApplicationActivationOptions::empty())
    }

    pub fn frontmost_app() -> Option<FrontmostApp> {
        let workspace = NSWorkspace::sharedWorkspace();
        let app = workspace.frontmostApplication()?;
        let pid = app.processIdentifier().max(0) as u32;
        let app_id = app.bundleIdentifier().map(|s| s.to_string())?;
        if app_id.is_empty() {
            return None;
        }
        let name = app
            .localizedName()
            .map(|s| s.to_string())
            .unwrap_or_default();
        Some(FrontmostApp {
            pid,
            process_start_time: process_start_time_us(pid),
            app_id,
            name,
        })
    }

    pub fn watch_sleep(notify: &mut dyn FnMut(cast_platform::SleepEvent)) {
        use cast_platform::SleepEvent::*;
        let Some(rx) = on_main(register_sleep_observers) else {
            notify(Unavailable);
            return;
        };
        notify(Awake);
        for (sleeping, done) in rx {
            notify(if sleeping { Preparing } else { Awake });
            let _ = done.try_send(());
        }
        notify(Unavailable);
    }

    fn register_sleep_observers()
    -> std::sync::mpsc::Receiver<(bool, std::sync::mpsc::SyncSender<()>)> {
        use objc2_app_kit::{NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification};
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        let (tx, rx) = std::sync::mpsc::channel();
        let observe = |name, sleeping| {
            let tx = tx.clone();
            let callback = block2::RcBlock::new(
                move |_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                    let (done, wait) = std::sync::mpsc::sync_channel(1);
                    if tx.send((sleeping, done)).is_ok() && sleeping {
                        // Hold the synchronous will-sleep notification until the purge
                        // completes or our deadline expires. Never wait indefinitely on AppKit.
                        let _ = wait.recv_timeout(std::time::Duration::from_millis(1800));
                    }
                },
            );
            // SAFETY: no object or queue constraint; the block captures only a
            // thread-safe sender and a boolean, and never dereferences the notification.
            unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &callback)
            }
        };
        // SAFETY: AppKit provides both immutable notification constants.
        let _sleep = observe(unsafe { NSWorkspaceWillSleepNotification }, true);
        let _wake = observe(unsafe { NSWorkspaceDidWakeNotification }, false);
        // The notification center retains block observers for the daemon lifetime.
        rx
    }

    /// Extracts searchable text from an already-validated PNG image using macOS Vision (`VNRecognizeTextRequest`).
    /// Operates strictly on in-memory `NSData` inside `autoreleasepool` + `objc2::exception::catch` with `Fast` level.
    pub(crate) fn recognize_text_from_png(png_bytes: &[u8]) -> Option<String> {
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject};
        use objc2::{msg_send, sel};
        use objc2_foundation::{NSArray, NSData, NSDictionary, NSError};
        use zeroize::Zeroizing;

        if png_bytes.is_empty() {
            return None;
        }

        #[link(name = "Vision", kind = "framework")]
        unsafe extern "C" {
            // Concrete symbol reference prevents ld64/ld-prime from dead-stripping Vision.framework.
            static VNImageOptionProperties: *const c_void;
        }
        if std::ptr::addr_of!(VNImageOptionProperties).is_null() {
            return None;
        }

        // SAFETY: Catches any Objective-C NSException from Vision before it can unwind across Rust FFI.
        let caught = unsafe {
            objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
                objc2::rc::autoreleasepool(|_| {
                    let handler_cls = AnyClass::get(c"VNImageRequestHandler")?;
                    let req_cls = AnyClass::get(c"VNRecognizeTextRequest")?;

                    let ns_data = NSData::with_bytes(png_bytes);
                    let options: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::new();

                    // SAFETY: Valid ObjC alloc/init with non-nil `NSData` and non-nil empty `NSDictionary`.
                    let handler: Option<Retained<AnyObject>> = {
                        let raw: *mut AnyObject = msg_send![handler_cls, alloc];
                        let init: *mut AnyObject =
                            msg_send![raw, initWithData: &*ns_data, options: &*options];
                        Retained::from_raw(init)
                    };
                    let handler = handler?;

                    // SAFETY: Valid ObjC alloc/init for `VNRecognizeTextRequest` returning a +1 retained object.
                    let request: Option<Retained<AnyObject>> = {
                        let raw: *mut AnyObject = msg_send![req_cls, alloc];
                        let init: *mut AnyObject = msg_send![raw, init];
                        Retained::from_raw(init)
                    };
                    let request = request?;

                    // 1 = VNRequestTextRecognitionLevelFast (low latency, bounded memory).
                    let _: () = msg_send![&*request, setRecognitionLevel: 1isize];
                    let _: () = msg_send![&*request, setUsesLanguageCorrection: true];

                    let requests = NSArray::from_slice(&[&*request]);
                    let mut err: *mut NSError = std::ptr::null_mut();
                    let ok: bool =
                        msg_send![&*handler, performRequests: &*requests, error: &mut err];
                    if !ok || !err.is_null() {
                        return None;
                    }

                    let results: Option<Retained<NSArray<AnyObject>>> =
                        msg_send![&*request, results];
                    let results = results?;

                    let mut out = Zeroizing::new(String::new());
                    for obs in results.iter() {
                        let can_top: bool =
                            msg_send![&*obs, respondsToSelector: sel!(topCandidates:)];
                        if !can_top {
                            continue;
                        }
                        let candidates: Option<Retained<NSArray<AnyObject>>> =
                            msg_send![&*obs, topCandidates: 1usize];
                        let Some(candidates) = candidates else {
                            continue;
                        };
                        if let Some(best) = candidates.firstObject() {
                            let s: Option<Retained<NSString>> = msg_send![&*best, string];
                            if let Some(s) = s {
                                let line = Zeroizing::new(s.to_string());
                                let trimmed = line.trim();
                                if !trimmed.is_empty() {
                                    if !out.is_empty() {
                                        out.push(' ');
                                    }
                                    out.push_str(trimmed);
                                    if out.len() >= 1536 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    (!out.is_empty()).then(|| std::mem::take(&mut *out))
                })
            }))
        };
        caught.ok().flatten()
    }

    pub fn watch(watch: &dyn cast_platform::clipboard::Watch) {
        use cast_platform::clipboard::{choose, decode_with_ocr};
        use zeroize::Zeroizing;
        let mut last = None;
        watch.status(
            "NSPasteboard: best-effort frontmost app attribution; background writers cannot be verified",
        );
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let Some(policy) = watch.policy() else {
                last = None;
                continue;
            };
            if !policy.unknown {
                watch
                    .status("NSPasteboard owner unverified; strict source policy disables capture");
                last = None;
                continue;
            }
            watch.status(
                "NSPasteboard: best-effort frontmost app attribution; background writers cannot be verified",
            );
            let sample = policy.clone();
            let Some((next, payload)) = on_main(move || {
                let policy = sample;
                let payload = (|| {
                    let pb = NSPasteboard::generalPasteboard();
                    let count = pb.changeCount();
                    let front = frontmost_app().map(|a| (a.pid, a.app_id, a.name));
                    let source_id = front
                        .as_ref()
                        .map(|(pid, app_id, _)| (*pid, app_id.clone()));
                    let (e, r, n, before) =
                        last.replace((policy.epoch, policy.revision, count, source_id.clone()))?;
                    if e != policy.epoch
                        || r != policy.revision
                        || n == count
                        || before != source_id
                        || !policy.allows_foreground(
                            before.as_ref().map(|a| a.1.as_str()),
                            source_id.as_ref().map(|a| a.1.as_str()),
                        )
                    {
                        return None;
                    }
                    let types = pb.types()?;
                    let types = types.iter().map(|t| t.to_string()).collect::<Vec<_>>();
                    let mime = choose(&types)?;
                    let data = pb.dataForType(&NSString::from_str(mime))?;
                    if data.length() > policy.cap
                        || pb.changeCount() != count
                        || frontmost_app().map(|a| (a.pid, a.app_id)) != source_id
                    {
                        return None;
                    }
                    let source_label = front.as_ref().and_then(|(_, app_id, name)| {
                        let raw = if !name.trim().is_empty() {
                            name.trim()
                        } else {
                            app_id.trim()
                        };
                        if raw.is_empty() {
                            None
                        } else {
                            // Bound source label length on a UTF-8 char boundary to prevent bloat from hostile names.
                            Some(raw.chars().take(128).collect::<String>())
                        }
                    });
                    Some((source_label, mime.to_owned(), Zeroizing::new(data.to_vec())))
                })();
                (last, payload)
            }) else {
                last = None;
                watch.status("AppKit main queue unavailable");
                continue;
            };
            last = next;
            if let Some((source_label, mime, bytes)) = payload
                && let Some(text) = decode_with_ocr(&mime, &bytes, policy.cap, |png| {
                    if policy.auto_ocr { recognize_text_from_png(png) } else { None }
                })
            {
                // Re-check policy after OCR so a lock or config change drops the capture.
                let still_valid = watch.policy().is_some_and(|now| {
                    now.epoch == policy.epoch && now.revision == policy.revision
                });
                if still_valid {
                    watch.submit(&policy, source_label, Zeroizing::new(text));
                }
            }
        }
    }

    pub fn write_clipboard(
        text: &str,
        concealed: bool,
        nonce: [u8; 16],
    ) -> Result<(), PlatformError> {
        use objc2_foundation::NSData;
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        if !pb.setData_forType(
            Some(&NSData::with_bytes(&nonce)),
            &NSString::from_str("io.aerocast.self-echo"),
        ) {
            return Err(PlatformError::Failed("clipboard marker failed".into()));
        }
        if concealed
            && !pb.setString_forType(
                &NSString::from_str(""),
                &NSString::from_str("org.nspasteboard.ConcealedType"),
            )
        {
            return Err(PlatformError::Failed("clipboard concealment failed".into()));
        }
        let ok = if let Some(png) = cast_platform::clipboard::png_bytes(text) {
            pb.setData_forType(
                Some(&NSData::with_bytes(&png)),
                &NSString::from_str("public.png"),
            )
        } else {
            unsafe { pb.setString_forType(&NSString::from_str(text), NSPasteboardTypeString) }
        };
        if !ok {
            return Err(PlatformError::Failed("NSPasteboard write failed".into()));
        }
        Ok(())
    }

    // Carbon Event Manager FFI (linked strictly via Carbon.framework, never HIToolbox directly)
    type OSStatus = i32;
    type EventTargetRef = *mut c_void;
    type EventHandlerRef = *mut c_void;
    type EventHandlerCallRef = *mut c_void;
    type EventRef = *mut c_void;
    type EventHotKeyRef = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventTypeSpec {
        event_class: u32,
        event_kind: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventHotKeyID {
        signature: u32,
        id: u32,
    }

    const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
    const K_EVENT_HOT_KEY_PRESSED: u32 = 5;

    type EventHandlerProcPtr =
        extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> EventTargetRef;
        fn GetEventParameter(
            event: EventRef, name: u32, kind: u32, actual_kind: *mut u32,
            size: usize, actual_size: *mut usize, result: *mut EventHotKeyID,
        ) -> OSStatus;
        fn UnregisterEventHotKey(reference: EventHotKeyRef) -> OSStatus;
        fn InstallEventHandler(
            in_target: EventTargetRef,
            in_handler: EventHandlerProcPtr,
            in_num_types: usize,
            in_list: *const EventTypeSpec,
            in_user_data: *mut c_void,
            out_ref: *mut EventHandlerRef,
        ) -> OSStatus;
        fn RegisterEventHotKey(
            in_hot_key_code: u32,
            in_hot_key_modifiers: u32,
            in_hot_key_id: EventHotKeyID,
            in_target: EventTargetRef,
            in_options: u32,
            out_ref: *mut EventHotKeyRef,
        ) -> OSStatus;
    }

    include!("hotkeys.rs");

    pub fn register_carbon_hotkey(
        hotkey_spec: &str,
        on_trigger: Box<dyn Fn() + Send + Sync + 'static>,
    ) -> Result<(), PlatformError> {
        if MainThreadMarker::new().is_none() {
            return Err(PlatformError::Failed(
                "register_carbon_hotkey must be called on the macOS main thread".into(),
            ));
        }
        install(hotkey_spec, None, on_trigger.into())
    }

    fn install(
        hotkey_spec: &str,
        command: Option<CommandHotkey>,
        callback: Callback,
    ) -> Result<(), PlatformError> {
        let Some((keycode, mods)) = capabilities::parse_carbon_hotkey_spec(hotkey_spec)? else {
            return Err(PlatformError::Unsupported(format!(
                "Unsupported Carbon hotkey: {hotkey_spec}"
            )));
        };

        let event_type = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let hotkey_id = EventHotKeyID {
            signature: u32::from_be_bytes(*b"ACST"),
            id: NEXT_ID.with(|id| {
                let next = id.get().checked_add(1)?;
                id.set(next);
                Some(next)
            }).ok_or_else(|| PlatformError::Failed("Hotkey ids exhausted".into()))?,
        };

        let mut handler_ref: EventHandlerRef = std::ptr::null_mut();
        let mut hotkey_ref: EventHotKeyRef = std::ptr::null_mut();

        // SAFETY: Carbon Event Manager functions called on main thread with valid pointers.
        unsafe {
            let target = GetApplicationEventTarget();
            if !INSTALLED.with(|flag| flag.get()) {
                let status1 = InstallEventHandler(
                    target,
                    hotkey_trampoline,
                    1,
                    &event_type,
                    std::ptr::null_mut(),
                    &mut handler_ref,
                );
                if status1 != 0 {
                    return Err(PlatformError::Failed(format!(
                        "InstallEventHandler failed with OSStatus {status1}"
                    )));
                }
                INSTALLED.with(|flag| flag.set(true));
            }
            let status2 = RegisterEventHotKey(
                keycode,
                mods,
                hotkey_id,
                target,
                0,
                &mut hotkey_ref,
            );
            if status2 != 0 {
                return Err(PlatformError::Failed(format!(
                    "RegisterEventHotKey('{hotkey_spec}') failed with OSStatus {status2} (hotkey may already be bound)"
                )));
            }
        }
        BINDINGS.with(|map| {
            map.borrow_mut().insert(hotkey_id.id, Binding { reference: hotkey_ref, command, callback });
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::app_aliases;

    #[cfg(unix)]
    mod app_commands {
        use crate::{app_command_target, open_in_bundle, MacOsBackend, FINDER_PATH};
        use cast_platform::{AppCommand::*, InstalledApp, PlatformBackend, PlatformError};

        fn app(id: &str, path: &str) -> InstalledApp {
            InstalledApp {
                app_id: id.into(),
                name: "Obsidian".into(),
                path: path.into(),
                keywords: vec![],
            }
        }

        #[test]
        fn commands_always_target_the_selected_bundle() {
            let obsidian = app("md.obsidian", "/Applications/My Obsidian.app");
            let mail = app("com.apple.mail", "/System/Applications/Mail.app");
            let finder = app("com.apple.finder", FINDER_PATH);
            for (app, command, expected) in [
                (&obsidian, NewNote, "obsidian://new"),
                (&obsidian, DailyNote, "obsidian://daily"),
                (&obsidian, SearchVault, "obsidian://search"),
                (
                    &app("com.spotify.client", "/Applications/Spotify.app"),
                    LikedSongs,
                    "spotify:collection:tracks",
                ),
                (
                    &app("org.mozilla.firefox", "/Applications/Firefox.app"),
                    BrowseExtensions,
                    "https://addons.mozilla.org/firefox/",
                ),
                (
                    &app(
                        "com.microsoft.Outlook",
                        "/Applications/Microsoft Outlook.app",
                    ),
                    ComposeEmail,
                    "mailto:",
                ),
                (&mail, ComposeEmail, "mailto:"),
                (&finder, OpenHome, "/Users/A B"),
                (&finder, OpenDownloads, "/Users/A B/Downloads"),
                (&finder, OpenVideos, "/Users/A B/Movies"),
                (&finder, OpenUtilities, "/System/Applications/Utilities"),
            ] {
                let target =
                    app_command_target(app, command, || Some("/Users/A B".into())).unwrap();
                let cmd = open_in_bundle(&app.path, &target).unwrap();
                assert_eq!(cmd.get_program(), "/usr/bin/open");
                assert_eq!(
                    cmd.get_args().collect::<Vec<_>>(),
                    ["-a", app.path.to_str().unwrap(), "--", expected]
                );
            }
            assert!(crate::named_application_command(&mail.path, "mailto:").is_err());
            assert!(crate::named_application_command(&obsidian.path, "obsidian://new").is_err());
            assert!(app_command_target(&finder, OpenHome, || None).is_none());
        }

        #[test]
        fn rejects_lookalikes_wrong_commands_and_stale_bundles() {
            for (app, command) in [
                (app("other", "/Applications/Obsidian.app"), NewNote),
                (app("other", "/Applications/Spotify.app"), LikedSongs),
                (
                    app("org.mozilla.firefox", "/Applications/Firefox.app"),
                    CreateNamedNote,
                ),
                (app("md.obsidian", "Obsidian.app"), NewNote),
                (app("com.apple.mail", "/tmp/Mail.app"), ComposeEmail),
                (app("com.apple.finder", FINDER_PATH), ComposeEmail),
            ] {
                assert!(!MacOsBackend.supports_app_command(&app, command));
                assert!(matches!(
                    MacOsBackend.run_app_command(&app, command),
                    Err(PlatformError::Unsupported(_))
                ));
            }
            let missing = app("md.obsidian", "/dev/null/Obsidian.app");
            assert!(matches!(
                MacOsBackend.run_app_command(&missing, NewNote),
                Err(PlatformError::Failed(_))
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn named_application_uses_bundle_path_and_terminates_options() {
        use std::path::Path;
        let path = Path::new("/Applications/Example Viewer.app");
        let target = "/tmp/a --args -e";
        let cmd = super::named_application_command(path, target).unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/open");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["-a", path.to_str().unwrap(), "--", target]);
        assert!(super::named_application_command(Path::new("/bin/sh"), target).is_err());
        assert!(super::named_application_command(Path::new("-bad.app"), target).is_err());
        assert!(super::named_application_command(path, "--args").is_err());
    }

    #[test]
    fn app_aliases_matches_case_insensitively_and_returns_empty_for_unknown() {
        assert!(app_aliases("com.apple.ActivityMonitor").contains(&"task manager"));
        assert!(app_aliases("com.apple.systempreferences").contains(&"preferences"));
        assert!(app_aliases("COM.APPLE.FINDER").contains(&"file manager"));
        assert!(app_aliases("com.example.unknown").is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn vision_ocr_handles_empty_malformed_and_valid_png_safely() {
        use super::macos_native::recognize_text_from_png;

        assert_eq!(recognize_text_from_png(&[]), None);
        assert_eq!(recognize_text_from_png(b"not a png at all"), None);
        // Valid 1x1 white PNG: exercises full Vision.framework FFI + exception catch without crashing.
        const ONE_BY_ONE_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xFF, 0xFF, 0x3F, 0x00, 0x05, 0xFE, 0x02, 0xFE, 0xDC, 0xCC, 0x59,
            0xE7, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        assert_eq!(recognize_text_from_png(ONE_BY_ONE_PNG), None);
    }
}
