//! macOS native platform backend (`v0.2.0`):
//! - `.app` bundle discovery across `/Applications`, `/System/Applications`, `/System/Applications/Utilities`, `~/Applications`
//! - Carbon `RegisterEventHotKey` global shortcut (zero Accessibility/Input Monitoring required!)
//! - `NSApplicationActivationPolicy::Accessory` (no Dock icon, preserves active app's menu bar)
//! - `NSPasteboard` clipboard write (with `org.nspasteboard.ConcealedType` support)
//! - `open` app / URL / path launching & `NSWorkspace::frontmostApplication()`

use cast_platform::{
    BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome, PlatformBackend,
    PlatformError,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, PlatformError> {
        cast_file_search::macos(query, limit, cancelled)
    }
}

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
        BackendCapabilities::GLOBAL_HOTKEYS
            | BackendCapabilities::CLIPBOARD_WATCH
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

        apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(apps)
    }

    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError> {
        self.open_url_or_path(app.path.to_str().ok_or_else(|| {
            PlatformError::Failed("invalid application path".into())
        })?)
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
            macos_native::frontmost_app()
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
            macos_native::write_clipboard(text, concealed, _echo_nonce)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, concealed);
            Err(PlatformError::Unsupported("not macOS".into()))
        }
    }

    fn paste_to_origin_app(
        &self,
        _expected: &FrontmostApp,
        text: &str,
        echo_nonce: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        self.write_clipboard(text, false, echo_nonce)?;
        Ok(PasteOutcome::FallbackCopiedOnly {
            reason: "Copied — press Cmd+V".into(),
        })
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

    Some(InstalledApp {
        app_id,
        name: display_name,
        path: bundle_path.to_path_buf(),
        keywords,
    })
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
/// Returns `Ok(())` on macOS or a no-op `Ok(())` on non-macOS targets.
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
        Ok(())
    }
}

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
    use std::sync::OnceLock;

    static HOTKEY_CALLBACK: OnceLock<Box<dyn Fn() + Send + Sync + 'static>> = OnceLock::new();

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
        }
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
            process_start_time: 0,
            app_id,
            name,
        })
    }

    pub fn watch_sleep(notify: &mut dyn FnMut(cast_platform::SleepEvent)) {
        use cast_platform::SleepEvent::*;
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
        notify(Awake);
        for (sleeping, done) in rx {
            notify(if sleeping { Preparing } else { Awake });
            let _ = done.try_send(());
        }
        notify(Unavailable);
    }

    pub fn watch(watch: &dyn cast_platform::clipboard::Watch) {
        use cast_platform::clipboard::{choose, decode};
        use zeroize::Zeroizing;
        let mut last = None;
        watch.status("NSPasteboard: owner unknown; foreground can only veto a capture");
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
            watch.status("NSPasteboard owner unknown; foreground veto only, background copies cannot be attributed");
            objc2::rc::autoreleasepool(|_| {
                let pb = NSPasteboard::generalPasteboard();
                let count = pb.changeCount();
                let source = frontmost_app().map(|a| (a.pid, a.app_id));
                let Some((e, r, n, before)) =
                    last.replace((policy.epoch, policy.revision, count, source.clone()))
                else {
                    return;
                };
                if e != policy.epoch
                    || r != policy.revision
                    || n == count
                    || before != source
                    || !policy.allows_foreground(
                        before.as_ref().map(|a| a.1.as_str()),
                        source.as_ref().map(|a| a.1.as_str()),
                    )
                {
                    return;
                }
                let Some(types) = pb.types() else { return };
                let types = types.iter().map(|t| t.to_string()).collect::<Vec<_>>();
                let Some(mime) = choose(&types) else { return };
                let Some(data) = pb.dataForType(&NSString::from_str(mime)) else {
                    return;
                };
                if data.length() > policy.cap
                    || pb.changeCount() != count
                    || frontmost_app().map(|a| (a.pid, a.app_id)) != source
                {
                    return;
                }
                let bytes = Zeroizing::new(data.to_vec());
                if let Some(text) = decode(mime, &bytes, policy.cap) {
                    watch.submit(&policy, None, Zeroizing::new(text));
                }
            });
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
    const CMD_KEY: u32 = 1 << 8;
    const SHIFT_KEY: u32 = 1 << 9;
    const OPTION_KEY: u32 = 1 << 11;
    const CONTROL_KEY: u32 = 1 << 12;

    type EventHandlerProcPtr =
        extern "C" fn(EventHandlerCallRef, EventRef, *mut c_void) -> OSStatus;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> EventTargetRef;
        fn InstallEventHandler(
            in_target: EventTargetRef,
            in_handler: EventHandlerProcPtr,
            in_num_types: u32,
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

    extern "C" fn hotkey_trampoline(
        _next_handler: EventHandlerCallRef,
        _event: EventRef,
        _user_data: *mut c_void,
    ) -> OSStatus {
        // SAFETY: catch_unwind + AssertUnwindSafe prevents Rust panics from unwinding across the Carbon C ABI.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(cb) = HOTKEY_CALLBACK.get() {
                cb();
            }
        }));
        0
    }

    fn parse_hotkey(spec: &str) -> (u32, u32) {
        let mut mods = 0u32;
        let mut keycode = 49u32; // Space default
        for part in spec.split(['-', '+']).map(|p| p.trim().to_ascii_lowercase()) {
            match part.as_str() {
                "alt" | "opt" | "option" => mods |= OPTION_KEY,
                "cmd" | "mod" | "super" | "command" => mods |= CMD_KEY,
                "ctrl" | "control" => mods |= CONTROL_KEY,
                "shift" => mods |= SHIFT_KEY,
                "space" => keycode = 49,
                "return" | "enter" => keycode = 36,
                "tab" => keycode = 48,
                "a" => keycode = 0,
                "b" => keycode = 11,
                "c" => keycode = 8,
                "d" => keycode = 2,
                "e" => keycode = 14,
                "f" => keycode = 3,
                "g" => keycode = 5,
                "h" => keycode = 4,
                "i" => keycode = 34,
                "j" => keycode = 38,
                "k" => keycode = 40,
                "l" => keycode = 37,
                "m" => keycode = 46,
                "n" => keycode = 45,
                "o" => keycode = 31,
                "p" => keycode = 35,
                "q" => keycode = 12,
                "r" => keycode = 15,
                "s" => keycode = 1,
                "t" => keycode = 17,
                "u" => keycode = 32,
                "v" => keycode = 9,
                "w" => keycode = 13,
                "x" => keycode = 7,
                "y" => keycode = 16,
                "z" => keycode = 6,
                _ => {}
            }
        }
        if mods == 0 {
            mods = OPTION_KEY;
        }
        (keycode, mods)
    }

    pub fn register_carbon_hotkey(
        hotkey_spec: &str,
        on_trigger: Box<dyn Fn() + Send + Sync + 'static>,
    ) -> Result<(), PlatformError> {
        if MainThreadMarker::new().is_none() {
            return Err(PlatformError::Failed(
                "register_carbon_hotkey must be called on the macOS main thread".into(),
            ));
        }
        let _ = HOTKEY_CALLBACK.set(on_trigger);
        let (keycode, mods) = parse_hotkey(hotkey_spec);

        let event_type = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let hotkey_id = EventHotKeyID {
            signature: u32::from_be_bytes(*b"ACST"),
            id: 1,
        };

        let mut handler_ref: EventHandlerRef = std::ptr::null_mut();
        let mut hotkey_ref: EventHotKeyRef = std::ptr::null_mut();

        // SAFETY: Carbon Event Manager functions called on main thread with valid pointers.
        unsafe {
            let target = GetApplicationEventTarget();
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
        Ok(())
    }
}
