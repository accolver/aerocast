#![forbid(unsafe_code)]

//! Linux native platform backend (`v0.3.0` prototype, tuned for Fedora Atomic / Bazzite):
//! - Wayland (`layer-shell` on KDE Plasma 6 / wlroots, `xdg_toplevel` on GNOME) and X11 profile detection
//! - Full XDG + Flatpak + Distrobox `.desktop` app discovery with spec-compliant override precedence
//! - Zero-shell Freedesktop `Exec=` parser and `Terminal=true` launcher (`ptyxis` / `konsole` / `$TERMINAL`)
//! - Safe `xdg-open` / `gio open` URL & path launching
//! - Clipboard writing via `wl-copy` / `xclip` / `xsel` (with GPUI UI-assisted fallback in `cast-daemon`)
//! - Bazzite / Fedora Atomic (`ostree`) environment diagnostics for `aerocast doctor`

use cast_platform::{
    AppMenuItem, BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome,
    PlatformBackend, PlatformError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
#[cfg(target_os = "linux")]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub mod capabilities;

#[cfg(target_os = "linux")]
mod app_commands;

#[cfg(target_os = "linux")]
pub mod desktop;
#[cfg(target_os = "linux")]
pub mod hotkeys;

#[cfg(target_os = "linux")]
mod clipboard;
#[cfg(target_os = "linux")]
mod frontmost;

use cast_launch::launch;

#[cfg(target_os = "linux")]
mod system;
#[cfg(target_os = "linux")]
#[path = "../../system_runner.rs"]
mod system_runner;
#[cfg(all(test, target_os = "linux"))]
mod system_tests;

#[cfg(target_os = "linux")]
mod snippet_clipboard;

/// Runtime diagnostics reported by `aerocast doctor` on Linux / Bazzite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxDiagnostics {
    pub profile: OsProfile,
    pub desktop: String,
    pub session_type: String,
    pub wayland_display: Option<String>,
    pub x11_display: Option<String>,
    pub os_pretty_name: String,
    pub is_ostree: bool,
    pub is_bazzite: bool,
    pub has_wl_copy: bool,
    pub has_xdg_open: bool,
    pub hotkey_hint: String,
}

/// Detects the active Linux display/compositor profile from standard XDG/Wayland/X11 env vars.
pub fn detect_linux_profile() -> OsProfile {
    detect_linux_profile_from_env(
        std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        std::env::var("DISPLAY").ok().as_deref(),
        std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
        std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .or_else(|| std::env::var("DESKTOP_SESSION").ok())
            .as_deref(),
    )
}

/// Pure, deterministic profile detection helper for unit testing.
pub fn detect_linux_profile_from_env(
    wayland_display: Option<&str>,
    x11_display: Option<&str>,
    session_type: Option<&str>,
    current_desktop: Option<&str>,
) -> OsProfile {
    let is_wayland = wayland_display.is_some_and(|v| !v.trim().is_empty())
        || session_type
            .map(|s| s.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false);

    if is_wayland {
        let desktop_lower = current_desktop.unwrap_or("").to_ascii_lowercase();
        if desktop_lower.contains("gnome") {
            return OsProfile::LinuxWaylandGnome;
        }
        return OsProfile::LinuxWaylandLayerShell;
    }

    if x11_display.is_some_and(|v| !v.trim().is_empty())
        || session_type
            .map(|s| s.eq_ignore_ascii_case("x11"))
            .unwrap_or(false)
    {
        return OsProfile::LinuxX11;
    }

    // Default headless / unconfigured fallback matches `OsProfile::current_default()` on Linux.
    OsProfile::LinuxWaylandLayerShell
}

pub struct LinuxBackend {
    profile: OsProfile,
    #[cfg(target_os = "linux")]
    watched_session: std::sync::Mutex<Option<String>>,
}

impl LinuxBackend {
    pub fn new() -> Self {
        Self::with_profile(detect_linux_profile())
    }

    pub fn with_profile(profile: OsProfile) -> Self {
        Self {
            profile,
            #[cfg(target_os = "linux")]
            watched_session: Default::default(),
        }
    }

    /// Collects actionable Linux & Bazzite diagnostics for `aerocast doctor`.
    pub fn diagnostics(&self) -> LinuxDiagnostics {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .or_else(|_| std::env::var("DESKTOP_SESSION"))
            .unwrap_or_else(|_| "unknown".into());
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| {
            if std::env::var("WAYLAND_DISPLAY")
                .map(|v| !v.is_empty())
                .unwrap_or(false)
            {
                "wayland".into()
            } else if std::env::var("DISPLAY")
                .map(|v| !v.is_empty())
                .unwrap_or(false)
            {
                "x11".into()
            } else {
                "headless".into()
            }
        });
        let wayland_display = std::env::var("WAYLAND_DISPLAY").ok().filter(|v| !v.is_empty());
        let x11_display = std::env::var("DISPLAY").ok().filter(|v| !v.is_empty());
        let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let os_pretty_name = parse_os_release_field(&os_release, "PRETTY_NAME")
            .unwrap_or_else(|| "Linux".into());
        let is_ostree = Path::new("/run/ostree-booted").exists();
        let is_bazzite = os_pretty_name.to_ascii_lowercase().contains("bazzite")
            || os_release.to_ascii_lowercase().contains("bazzite");

        let has_wl_copy = capabilities::find_fixed_tool("wl-copy").is_some();
        let has_xdg_open = find_in_path("xdg-open").is_some() || find_in_path("gio").is_some();

        let desktop_lower = desktop.to_ascii_lowercase();
        let hotkey_hint = if desktop_lower.contains("kde") || desktop_lower.contains("plasma") {
            "KDE Plasma 6: System Settings -> Keyboard -> Shortcuts -> Add New -> Command -> `aerocast toggle` (tip: Alt+Space is KRunner's default; unbind KRunner or bind Meta+Space)".into()
        } else if desktop_lower.contains("gnome") {
            "GNOME: Settings -> Keyboard -> View and Customize Shortcuts -> Custom Shortcuts -> Command: `aerocast toggle`".into()
        } else {
            "Wayland/X11: Bind a compositor/WM shortcut to `aerocast toggle` (< 5 ms IPC)".into()
        };

        LinuxDiagnostics {
            profile: self.profile,
            desktop,
            session_type,
            wayland_display,
            x11_display,
            os_pretty_name,
            is_ostree,
            is_bazzite,
            has_wl_copy,
            has_xdg_open,
            hotkey_hint,
        }
    }
}

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl cast_platform::FileSearchBackend for LinuxBackend {
    fn search_files_with_options(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
        options: &cast_platform::FileSearchOptions,
    ) -> Result<Vec<String>, PlatformError> {
        let home = dirs::home_dir()
            .ok_or_else(|| PlatformError::Failed("No home directory".into()))?;
        cast_file_search::linux_with_options(query, &home, limit, cancelled, options)
    }

    fn search_files(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, PlatformError> {
        let home = dirs::home_dir()
            .ok_or_else(|| PlatformError::Failed("No home directory".into()))?;
        cast_file_search::linux(query, &home, limit, cancelled)
    }
}

fn named_application_command(path: &Path, target: &str) -> Result<Command, PlatformError> {
    cast_platform::validate_open_with_target(target)?;
    if !path.is_absolute() || path.extension().and_then(|s| s.to_str()) != Some("desktop") {
        return Err(PlatformError::Failed("expected a desktop entry".into()));
    }
    // GIO handles desktop field codes and Flatpak forwarding. Never interpolate
    // the target into Exec= or use the supplied app name as a program.
    let mut cmd = Command::new("/usr/bin/gio");
    cmd.arg("launch").arg(path).arg(target)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Ok(cmd)
}

impl PlatformBackend for LinuxBackend {
    fn file_search(&self) -> Option<&dyn cast_platform::FileSearchBackend> {
        Some(self)
    }

    #[cfg(target_os = "linux")]
    fn system(&self) -> Option<&dyn cast_platform::system::SystemActionsBackend> {
        Some(self)
    }

    #[cfg(target_os = "linux")]
    fn watch_clipboard(&self, watch: &dyn cast_platform::clipboard::Watch) {
        clipboard::watch(self.profile, watch)
    }
    fn profile(&self) -> OsProfile {
        self.profile
    }

    fn capabilities(&self) -> BackendCapabilities {
        if !cfg!(target_os = "linux") {
            return BackendCapabilities::empty();
        }
        match self.profile {
            OsProfile::LinuxWaylandLayerShell => {
                BackendCapabilities::LAYER_SHELL
                    | BackendCapabilities::FILE_SEARCH
                    | BackendCapabilities::CLIPBOARD_WATCH
            }
            OsProfile::LinuxWaylandGnome => BackendCapabilities::FILE_SEARCH,
            OsProfile::LinuxX11 => {
                BackendCapabilities::FILE_SEARCH
                    | BackendCapabilities::CLIPBOARD_WATCH
                    | BackendCapabilities::CLIPBOARD_SOURCE_APP
                    | BackendCapabilities::FILTERED_CLIPBOARD_TEXT
            }
            _ => BackendCapabilities::empty(),
        }
    }

    fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        let dirs = default_application_dirs();
        let current_desktops = current_desktop_list();
        Ok(discover_apps_in_dirs(&dirs, &current_desktops))
    }

    #[cfg(target_os = "linux")]
    fn supports_app_command(&self, app: &InstalledApp, command: cast_platform::AppCommand) -> bool {
        use cast_platform::AppCommand::*;
        let probe = if command == CreateNamedNote {
            NewNote
        } else {
            command
        };
        app_commands::prepare(app, probe, None).is_some()
    }

    #[cfg(target_os = "linux")]
    fn run_app_command(
        &self,
        app: &InstalledApp,
        command: cast_platform::AppCommand,
    ) -> Result<(), PlatformError> {
        let mut cmd = app_commands::prepare(app, command, None)
            .ok_or_else(|| PlatformError::Unsupported("unverified desktop command".into()))?;
        launch(&mut cmd)
    }

    #[cfg(target_os = "linux")]
    fn run_named_note(
        &self,
        app: &InstalledApp,
        note: &cast_platform::NamedNote,
    ) -> Result<(), PlatformError> {
        let mut cmd =
            app_commands::prepare(app, cast_platform::AppCommand::CreateNamedNote, Some(note))
                .ok_or_else(|| PlatformError::Unsupported("unverified desktop command".into()))?;
        launch(&mut cmd)
    }

    fn launch_app(&self, app: &InstalledApp) -> Result<(), PlatformError> {
        let src = std::fs::read_to_string(&app.path).map_err(|e| {
            PlatformError::Failed(format!(
                "failed to read desktop entry {}: {e}",
                app.path.display()
            ))
        })?;
        let parsed = parse_desktop_file(&src, &app.app_id, &app.path).ok_or_else(|| {
            PlatformError::Failed(format!(
                "invalid or missing [Desktop Entry] in {}",
                app.path.display()
            ))
        })?;
        let argv = split_desktop_exec(&parsed.exec, &parsed.name, &app.path);
        if argv.is_empty() {
            return Err(PlatformError::Failed(format!(
                "empty Exec command in {}",
                app.path.display()
            )));
        }

        let launch_argv = if parsed.terminal {
            wrap_in_terminal(&argv)?
        } else {
            argv
        };

        let mut cmd = Command::new(&launch_argv[0]);
        if launch_argv.len() > 1 {
            cmd.args(&launch_argv[1..]);
        }
        if let Some(wd) = &parsed.working_dir {
            let wd_path = Path::new(wd);
            if wd_path.is_dir() {
                cmd.current_dir(wd_path);
            }
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        launch(&mut cmd)
    }

    fn open_url_or_path_with(&self, target: &str, app: &InstalledApp) -> Result<(), PlatformError> {
        launch(&mut named_application_command(&app.path, target)?)
    }

    fn open_url_or_path(&self, target: &str) -> Result<(), PlatformError> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err(PlatformError::Failed("empty target".into()));
        }
        let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
            dirs::home_dir()
                .map(|h| h.join(rest).to_string_lossy().to_string())
                .unwrap_or_else(|| trimmed.to_string())
        } else {
            trimmed.to_string()
        };
        if expanded.starts_with('-') {
            return Err(PlatformError::Failed(
                "refusing to pass leading '-' target to xdg-open".into(),
            ));
        }

        if let Some(xdg_open) = find_in_path("xdg-open") {
            return launch(Command::new(xdg_open)
                .arg(&expanded)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()));
        }
        if let Some(gio) = find_in_path("gio") {
            return launch(Command::new(gio)
                .args(["open", &expanded])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()));
        }
        Err(PlatformError::Unsupported(
            "neither xdg-open nor gio was found in PATH".into(),
        ))
    }

    fn frontmost_app(&self) -> Option<FrontmostApp> {
        #[cfg(target_os = "linux")]
        if self.profile == OsProfile::LinuxX11 {
            return frontmost::query();
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn read_filtered_text(
        &self,
        policy: &cast_platform::ClipboardTextPolicy,
    ) -> Option<cast_platform::ClipboardCapture> {
        if self.profile != OsProfile::LinuxX11 {
            return None;
        }
        snippet_clipboard::read(policy)
    }

    fn write_clipboard(
        &self,
        text: &str,
        concealed: bool,
        _echo_nonce: [u8; 16],
    ) -> Result<(), PlatformError> {
        // Single-target helpers cannot attach concealment or self-echo metadata.
        if concealed {
            return Err(PlatformError::Unsupported(
                "concealed clipboard unavailable".into(),
            ));
        }
        let png = cast_platform::clipboard::png_bytes(text);
        let mime = if png.is_some() {
            "image/png"
        } else {
            "text/plain;charset=utf-8"
        };
        let bytes = png.as_ref().map_or(text.as_bytes(), |p| p.as_slice());
        let is_wayland = matches!(
            self.profile,
            OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome
        );

        if is_wayland {
            if let Some(wl_copy) = capabilities::find_fixed_tool("wl-copy") {
                return pipe_to_clipboard_helper(&wl_copy, &["--type", mime], bytes);
            }
            return Err(PlatformError::Unsupported(
                "Wayland requires wl-copy".into(),
            ));
        }

        if let Some(xclip) = capabilities::find_fixed_tool("xclip") {
            let target = if png.is_some() {
                "image/png"
            } else {
                "UTF8_STRING"
            };
            return pipe_to_clipboard_helper(
                &xclip,
                &["-selection", "clipboard", "-in", "-target", target],
                bytes,
            );
        }
        if png.is_none()
            && let Some(xsel) = capabilities::find_fixed_tool("xsel")
        {
            return pipe_to_clipboard_helper(&xsel, &["--clipboard", "--input"], bytes);
        }

        Err(PlatformError::Unsupported(
            "no clipboard helper (wl-copy/xclip/xsel) found; use UI-assisted clipboard".into(),
        ))
    }

    fn paste_to_origin_app(
        &self,
        _expected: &FrontmostApp,
        text: &str,
        echo_nonce: [u8; 16],
    ) -> Result<PasteOutcome, PlatformError> {
        self.write_clipboard(text, false, echo_nonce)?;
        Ok(PasteOutcome::FallbackCopiedOnly {
            reason: "Cannot verify the foreground app — copied, press Ctrl+V".into(),
        })
    }

    fn selected_text(&self) -> Result<String, PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::selected_text(self.profile)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(PlatformError::Unsupported("not Linux".into()))
        }
    }

    fn selected_finder_items(&self) -> Result<Vec<PathBuf>, PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::selected_finder_items(self.profile)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(PlatformError::Unsupported("not Linux".into()))
        }
    }

    fn app_menu_items(&self) -> Result<Vec<AppMenuItem>, PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::app_menu_items()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(PlatformError::Unsupported(
                "App menu search requires macOS or a desktop exporting D-Bus AppMenu".into(),
            ))
        }
    }

    fn invoke_app_menu_item(&self, path: &[String]) -> Result<(), PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::invoke_app_menu_item(path)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            Err(PlatformError::Unsupported(
                "App menu search requires macOS or a desktop exporting D-Bus AppMenu".into(),
            ))
        }
    }

    fn pick_screen_color(&self) -> Result<String, PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::pick_screen_color(self.profile)
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(PlatformError::Unsupported("not Linux".into()))
        }
    }

    fn trash_paths(&self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        #[cfg(target_os = "linux")]
        {
            capabilities::native::trash_paths(paths)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = paths;
            Err(PlatformError::Unsupported("not Linux".into()))
        }
    }

    fn is_session_locked(&self) -> bool {
        #[cfg(target_os = "linux")]
        return login_session(&self.watched_session)
            .and_then(|s| s.get_property("LockedHint"))
            .unwrap_or(true);
        #[cfg(not(target_os = "linux"))]
        true
    }

    #[cfg(target_os = "linux")]
    fn watch_sleep(&self, notify: &mut dyn FnMut(cast_platform::SleepEvent)) {
        use cast_platform::SleepEvent::*;
        use zbus::blocking::{Connection, Proxy};
        use zbus::zvariant::OwnedFd;
        const LOGIN: &str = "org.freedesktop.login1";
        loop {
            if let Ok(bus) = Connection::system()
                && let Ok(manager) = Proxy::new(
                    &bus,
                    LOGIN,
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                )
                && let Ok(changes) = manager.receive_signal("PrepareForSleep")
                && let Ok(initial) = manager.get_property::<bool>("PreparingForSleep")
            {
                let inhibit = || -> zbus::Result<OwnedFd> {
                    manager.call(
                        "Inhibit",
                        &(
                            "sleep",
                            "AeroCast",
                            "Purge private clipboard session",
                            "delay",
                        ),
                    )
                };
                if let Ok(fd) = inhibit() {
                    let mut guard = Some(fd);
                    if initial {
                        notify(Preparing);
                        drop(guard.take());
                    } else {
                        notify(Awake);
                    }
                    for signal in changes {
                        let Ok(sleeping) = signal.body().deserialize::<bool>() else {
                            break;
                        };
                        if sleeping {
                            // The callback waits for Brain and storage, bounded by the daemon.
                            notify(Preparing);
                            drop(guard.take());
                        } else {
                            let Ok(fd) = inhibit() else { break };
                            guard = Some(fd);
                            notify(Awake);
                        }
                    }
                }
            }
            notify(Unavailable);
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }

    #[cfg(target_os = "linux")]
    fn watch_session(&self, notify: &mut dyn FnMut(bool)) {
        self.watch_session_observations(&mut |state| notify(state.unwrap_or(true)));
    }

    #[cfg(target_os = "linux")]
    fn watch_session_observations(&self, notify: &mut dyn FnMut(Option<bool>)) {
        loop {
            if let Ok(session) = login_session(&self.watched_session) {
                let changes = session.receive_property_changed::<bool>("LockedHint");
                if let Ok(initial) = session.get_property("LockedHint") {
                    notify(Some(initial));
                    for event in changes {
                        let Ok(locked) = event.get() else { break };
                        notify(Some(locked));
                    }
                }
            }
            // Losing the session bus is not evidence that the desktop unlocked.
            notify(None);
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
}

#[cfg(target_os = "linux")]
fn login_session(pinned: &std::sync::Mutex<Option<String>>) -> zbus::Result<zbus::blocking::Proxy<'static>> {
    use zbus::blocking::{Connection, Proxy};
    const LOGIN: &str = "org.freedesktop.login1";
    let bus = Connection::system()?;
    let manager = Proxy::new(
        &bus,
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    // Startup, watcher reconnects and resume must all refer to the same
    // desktop, even if logind changes the target of its "auto" alias.
    let id = pinned.lock().unwrap().clone()
        .or_else(|| std::env::var("XDG_SESSION_ID").ok())
        .unwrap_or_else(|| "auto".into());
    let path: zbus::zvariant::OwnedObjectPath = manager.call("GetSession", &(id,))?;
    let session = Proxy::new_owned(bus, LOGIN, path, "org.freedesktop.login1.Session")?;
    let actual: String = session.get_property("Id")?;
    pin_session(pinned, actual)?;
    Ok(session)
}

#[cfg(target_os = "linux")]
fn pin_session(pinned: &std::sync::Mutex<Option<String>>, actual: String) -> zbus::Result<()> {
    let mut pin = pinned.lock().unwrap();
    if actual.is_empty() || actual == "auto" || pin.as_ref().is_some_and(|old| old != &actual) {
        return Err(zbus::Error::Failure("Desktop session identity changed".into()));
    }
    *pin = Some(actual);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn resume_cannot_rebind_to_another_desktop() {
    let pin = std::sync::Mutex::new(None);
    assert!(pin_session(&pin, "auto".into()).is_err());
    pin_session(&pin, "c1".into()).unwrap();
    assert!(pin_session(&pin, "c2".into()).is_err());
    pin_session(&pin, "c1".into()).unwrap();
}

#[cfg(not(target_os = "linux"))]
fn pipe_to_clipboard_helper(_: &Path, _: &[&str], _: &[u8]) -> Result<(), PlatformError> {
    Err(PlatformError::Unsupported(
        "Linux clipboard unavailable".into(),
    ))
}

#[cfg(target_os = "linux")]
fn pipe_to_clipboard_helper(bin: &Path, args: &[&str], text: &[u8]) -> Result<(), PlatformError> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::{Error, ErrorKind};
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| PlatformError::Failed(format!("failed to spawn {}: {e}", bin.display())))?;

    let result = (|| -> std::io::Result<_> {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::other("no clipboard pipe"))?;
        fcntl_setfl(&stdin, fcntl_getfl(&stdin)? | OFlags::NONBLOCK)?;
        let mut remaining = text;
        while !remaining.is_empty() {
            if Instant::now() >= deadline {
                return Err(ErrorKind::TimedOut.into());
            }
            match stdin.write(remaining) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => remaining = &remaining[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => return Err(e),
            }
        }
        drop(stdin);
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    })();
    let status = result.map_err(|e| {
        let _ = child.kill();
        let _ = child.wait();
        PlatformError::Failed(format!("clipboard helper failed: {e}"))
    })?;
    if !status.success() {
        return Err(PlatformError::Failed(format!(
            "{} exited with status {}",
            bin.display(),
            status.code().unwrap_or(-1)
        )));
    }
    Ok(())
}

/// Returns standard XDG + Flatpak + Distrobox application directories in XDG override order.
pub fn default_application_dirs() -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |p: PathBuf| {
        if seen.insert(p.clone()) {
            dirs_out.push(p);
        }
    };

    // 1. User applications ($XDG_DATA_HOME/applications or ~/.local/share/applications)
    //    Includes Distrobox exported apps, Steam shortcuts, Gear Lever AppImages, and user overrides.
    if let Ok(xdg_data_home) = std::env::var("XDG_DATA_HOME") {
        if !xdg_data_home.trim().is_empty() {
            push_unique(PathBuf::from(xdg_data_home).join("applications"));
        }
    } else if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".local/share/applications"));
    }

    // 2. User & System Flatpak exports (primary GUI app source on Bazzite / Fedora Atomic)
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".local/share/flatpak/exports/share/applications"));
    }
    push_unique(PathBuf::from("/var/lib/flatpak/exports/share/applications"));

    // 3. $XDG_DATA_DIRS (colon-separated)
    if let Ok(xdg_data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for raw in xdg_data_dirs.split(':').filter(|s| !s.trim().is_empty()) {
            push_unique(PathBuf::from(raw).join("applications"));
        }
    }

    // 4. Standard system fallbacks (Fedora Atomic base & layered RPMs)
    push_unique(PathBuf::from("/usr/local/share/applications"));
    push_unique(PathBuf::from("/usr/share/applications"));

    dirs_out
}

fn current_desktop_list() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Scans `.desktop` files across ordered `app_dirs`, respecting XDG desktop-ID override precedence.
pub fn discover_apps_in_dirs(app_dirs: &[PathBuf], current_desktops: &[String]) -> Vec<InstalledApp> {
    let mut seen_ids = HashSet::new();
    let mut apps = Vec::new();

    for root in app_dirs {
        if !root.is_dir() {
            continue;
        }
        scan_desktop_dir(root, root, 0, current_desktops, &mut seen_ids, &mut apps);
    }

    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.app_id.cmp(&b.app_id))
    });
    apps
}

fn scan_desktop_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    current_desktops: &[String],
    seen_ids: &mut HashSet<String>,
    out: &mut Vec<InstalledApp>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            scan_desktop_dir(root, &path, depth + 1, current_desktops, seen_ids, out);
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
            continue;
        }
        let Some(desktop_id) = compute_desktop_id(root, &path) else {
            continue;
        };
        if seen_ids.contains(&desktop_id) {
            continue;
        }
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(parsed) = parse_desktop_file(&src, &desktop_id, &path) else {
            continue;
        };
        // Per XDG spec: once a valid desktop ID is seen in a higher-precedence directory,
        // it shadows lower-precedence files even if Hidden=true or NoDisplay=true.
        seen_ids.insert(desktop_id.clone());

        if !parsed.is_visible_in(current_desktops) {
            continue;
        }
        if let Some(try_exec) = &parsed.try_exec {
            if !executable_exists(try_exec) {
                continue;
            }
        }

        out.push(parsed.into_installed_app(desktop_id, path));
    }
}

fn compute_desktop_id(root: &Path, file_path: &Path) -> Option<String> {
    let rel = file_path.strip_prefix(root).ok()?;
    let without_ext = rel.with_extension("");
    let parts: Vec<String> = without_ext
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(String::from))
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("-"))
}

#[derive(Debug, Clone)]
struct ParsedDesktopEntry {
    entry_type: String,
    name: String,
    generic_name: Option<String>,
    comment: Option<String>,
    exec: String,
    try_exec: Option<String>,
    working_dir: Option<String>,
    terminal: bool,
    hidden: bool,
    no_display: bool,
    only_show_in: Vec<String>,
    not_show_in: Vec<String>,
    keywords: Vec<String>,
    categories: Vec<String>,
    startup_wm_class: Option<String>,
}

impl ParsedDesktopEntry {
    fn is_visible_in(&self, current_desktops: &[String]) -> bool {
        if self.entry_type != "Application" || self.hidden || self.no_display {
            return false;
        }
        if self.name.is_empty() || self.exec.is_empty() {
            return false;
        }
        if !current_desktops.is_empty() {
            if !self.only_show_in.is_empty()
                && !self
                    .only_show_in
                    .iter()
                    .any(|d| current_desktops.iter().any(|cur| cur == d))
            {
                return false;
            }
            if self
                .not_show_in
                .iter()
                .any(|d| current_desktops.iter().any(|cur| cur == d))
            {
                return false;
            }
        }
        true
    }

    fn into_installed_app(self, desktop_id: String, path: PathBuf) -> InstalledApp {
        let mut kw_seen = HashSet::new();
        let mut keywords = Vec::new();
        let mut push_kw = |val: &str| {
            let trimmed = val.trim();
            if !trimmed.is_empty() && kw_seen.insert(trimmed.to_ascii_lowercase()) {
                keywords.push(trimmed.to_string());
            }
        };

        push_kw(&desktop_id);
        if let Some(short) = desktop_id.split('.').next_back() {
            push_kw(short);
        }
        if let Some(g) = &self.generic_name {
            push_kw(g);
        }
        if let Some(wm) = &self.startup_wm_class {
            push_kw(wm);
        }
        for k in &self.keywords {
            push_kw(k);
        }
        for c in &self.categories {
            push_kw(c);
        }
        if path.to_string_lossy().contains("/flatpak/")
            || self.exec.trim_start().starts_with("flatpak ")
            || self.exec.trim_start().starts_with("/usr/bin/flatpak ")
        {
            push_kw("flatpak");
        }
        if let Some(comment) = &self.comment {
            if comment.len() <= 64 {
                push_kw(comment);
            }
        }

        InstalledApp {
            app_id: desktop_id,
            name: self.name,
            path,
            keywords,
        }
    }
}

fn parse_desktop_file(src: &str, _desktop_id: &str, _path: &Path) -> Option<ParsedDesktopEntry> {
    let mut in_desktop_entry = false;
    let mut saw_desktop_entry = false;

    let mut entry_type = String::new();
    let mut name = String::new();
    let mut localized_name: Option<String> = None;
    let mut generic_name = None;
    let mut comment = None;
    let mut exec = String::new();
    let mut try_exec = None;
    let mut working_dir = None;
    let mut terminal = false;
    let mut hidden = false;
    let mut no_display = false;
    let mut only_show_in = Vec::new();
    let mut not_show_in = Vec::new();
    let mut keywords = Vec::new();
    let mut categories = Vec::new();
    let mut startup_wm_class = None;

    for raw_line in src.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if line == "[Desktop Entry]" {
                in_desktop_entry = true;
                saw_desktop_entry = true;
            } else if in_desktop_entry {
                break;
            }
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = unescape_desktop_value(v.trim());
        match key {
            "Type" => entry_type = val,
            "Name" => name = val,
            "GenericName" => generic_name = Some(val),
            "Comment" => comment = Some(val),
            "Exec" => exec = val,
            "TryExec" => try_exec = Some(val),
            "Path" => working_dir = Some(val),
            "Terminal" => terminal = val.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            "StartupWMClass" => startup_wm_class = Some(val),
            "OnlyShowIn" => {
                only_show_in = split_semicolon_lower(&val);
            }
            "NotShowIn" => {
                not_show_in = split_semicolon_lower(&val);
            }
            "Keywords" => {
                keywords = split_semicolon(&val);
            }
            "Categories" => {
                categories = split_semicolon(&val);
            }
            _ => {
                if key.starts_with("Name[") && localized_name.is_none() {
                    localized_name = Some(val);
                }
            }
        }
    }

    if !saw_desktop_entry {
        return None;
    }
    if name.is_empty() {
        if let Some(loc) = localized_name {
            name = loc;
        }
    }

    Some(ParsedDesktopEntry {
        entry_type,
        name,
        generic_name,
        comment,
        exec,
        try_exec,
        working_dir,
        terminal,
        hidden,
        no_display,
        only_show_in,
        not_show_in,
        keywords,
        categories,
        startup_wm_class,
    })
}

fn unescape_desktop_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_semicolon(val: &str) -> Vec<String> {
    val.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn split_semicolon_lower(val: &str) -> Vec<String> {
    val.split(';')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Parses a Freedesktop `Exec=` string into argv tokens with zero shell interpolation,
/// expanding `%c` / `%k` / `%%` and stripping file/URL field codes (`%u`, `%U`, `%f`, `%F`, `%i`, etc.).
pub fn split_desktop_exec(exec_raw: &str, app_name: &str, desktop_path: &Path) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = exec_raw.chars().peekable();

    while let Some(ch) = chars.next() {
        if in_quotes {
            match ch {
                '"' => in_quotes = false,
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                }
                other => current.push(other),
            }
        } else {
            match ch {
                '"' => {
                    in_quotes = true;
                    has_token = true;
                }
                '\\' => {
                    has_token = true;
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                }
                c if c.is_ascii_whitespace() => {
                    if has_token {
                        raw_tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                other => {
                    has_token = true;
                    current.push(other);
                }
            }
        }
    }
    if has_token {
        raw_tokens.push(current);
    }

    let desktop_path_str = desktop_path.to_string_lossy();
    let mut argv = Vec::with_capacity(raw_tokens.len());

    for tok in raw_tokens {
        // Standalone file/URL/icon field codes are omitted when launching without arguments.
        if matches!(
            tok.as_str(),
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%i"
        ) {
            continue;
        }
        if tok == "%c" {
            if !app_name.is_empty() {
                argv.push(app_name.to_string());
            }
            continue;
        }
        if tok == "%k" {
            argv.push(desktop_path_str.to_string());
            continue;
        }

        // Expand inline field codes inside composite tokens (e.g. `@@u %U @@` or `--title=%c`).
        let mut expanded = String::with_capacity(tok.len());
        let mut it = tok.chars().peekable();
        while let Some(c) = it.next() {
            if c == '%' {
                match it.next() {
                    Some('%') => expanded.push('%'),
                    Some('c') => expanded.push_str(app_name),
                    Some('k') => expanded.push_str(&desktop_path_str),
                    Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i') => {}
                    Some(other) => {
                        expanded.push('%');
                        expanded.push(other);
                    }
                    None => expanded.push('%'),
                }
            } else {
                expanded.push(c);
            }
        }
        if !expanded.is_empty() {
            argv.push(expanded);
        }
    }

    // Strip empty Flatpak file-forwarding marker pairs (`@@u @@` or `@@ @@`) left after removing `%u`/`%f`.
    let mut cleaned = Vec::with_capacity(argv.len());
    let mut idx = 0;
    while idx < argv.len() {
        if (argv[idx] == "@@u" || argv[idx] == "@@")
            && idx + 1 < argv.len()
            && argv[idx + 1] == "@@"
        {
            idx += 2;
            continue;
        }
        cleaned.push(argv[idx].clone());
        idx += 1;
    }

    cleaned
}

fn wrap_in_terminal(argv: &[String]) -> Result<Vec<String>, PlatformError> {
    if let Ok(term_env) = std::env::var("TERMINAL") {
        let trimmed = term_env.trim();
        if !trimmed.is_empty() && executable_exists(trimmed) {
            let mut out = vec![trimmed.to_string(), "-e".into()];
            out.extend(argv.iter().cloned());
            return Ok(out);
        }
    }

    // Order prioritizes Bazzite defaults (`ptyxis` on GNOME, `konsole` on KDE Plasma 6)
    // followed by common Linux terminals.
    let candidates: &[(&str, &str)] = &[
        ("ptyxis", "--"),
        ("konsole", "-e"),
        ("kgx", "--"),
        ("gnome-terminal", "--"),
        ("kitty", "--"),
        ("alacritty", "-e"),
        ("foot", "--"),
        ("wezterm", "start"),
        ("xfce4-terminal", "-x"),
        ("xterm", "-e"),
    ];

    for (bin, flag) in candidates {
        if let Some(found) = find_in_path(bin) {
            let mut out = vec![found.to_string_lossy().to_string()];
            if *bin == "wezterm" {
                out.push("start".into());
                out.push("--".into());
            } else {
                out.push((*flag).into());
            }
            out.extend(argv.iter().cloned());
            return Ok(out);
        }
    }

    Err(PlatformError::Failed(
        "Terminal=true app requested, but no terminal emulator was found in PATH".into(),
    ))
}

fn executable_exists(program: &str) -> bool {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file();
    }
    find_in_path(program).is_some()
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse_os_release_field(content: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    for line in content.lines() {
        if let Some(val) = line.strip_prefix(&prefix) {
            return Some(val.trim().trim_matches('"').to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn named_application_passes_desktop_and_target_as_separate_arguments() {
        let path = Path::new("/usr/share/applications/Example Viewer.desktop");
        let target = "https://example.org/?x=1&next=--help";
        let cmd = named_application_command(path, target).unwrap();
        assert_eq!(cmd.get_program(), "/usr/bin/gio");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["launch", path.to_str().unwrap(), target]);
        assert!(named_application_command(Path::new("/bin/sh"), target).is_err());
        assert!(named_application_command(Path::new("-bad.desktop"), target).is_err());
        assert!(named_application_command(path, "--help").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn clipboard_helper_bounds_stalled_input_and_exit() {
        for bytes in [vec![], vec![0; 1024 * 1024]] {
            let start = std::time::Instant::now();
            let result = pipe_to_clipboard_helper(Path::new("/bin/sleep"), &["3"], &bytes);
            assert!(result.is_err());
            assert!(start.elapsed().as_secs() < 3);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_reports_watch_without_unverified_paste() {
        let caps = LinuxBackend::with_profile(OsProfile::LinuxX11).capabilities();
        assert!(caps.contains(BackendCapabilities::CLIPBOARD_WATCH));
        for profile in [
            OsProfile::LinuxX11,
            OsProfile::LinuxWaylandGnome,
            OsProfile::LinuxWaylandLayerShell,
        ] {
            let backend = LinuxBackend::with_profile(profile);
            let caps = backend.capabilities();
            assert!(!caps.intersects(
                BackendCapabilities::SYNTHETIC_PASTE
                    | BackendCapabilities::CONCEALED_CLIPBOARD_WRITE
                    | BackendCapabilities::CLIPBOARD_ECHO_NONCE
            ));
            assert_eq!(
                caps.contains(BackendCapabilities::FILTERED_CLIPBOARD_TEXT),
                profile == OsProfile::LinuxX11
            );
            assert!(matches!(
                backend.write_clipboard("private", true, [7; 16]),
                Err(PlatformError::Unsupported(_))
            ));
        }
    }

    #[test]
    fn detects_bazzite_kde_gnome_and_x11_profiles() {
        assert_eq!(
            detect_linux_profile_from_env(Some("wayland-0"), Some(":0"), Some("wayland"), Some("KDE")),
            OsProfile::LinuxWaylandLayerShell
        );
        assert_eq!(
            detect_linux_profile_from_env(
                Some("wayland-0"),
                Some(":0"),
                Some("wayland"),
                Some("GNOME")
            ),
            OsProfile::LinuxWaylandGnome
        );
        assert_eq!(
            detect_linux_profile_from_env(None, Some(":0"), Some("x11"), Some("KDE")),
            OsProfile::LinuxX11
        );
    }

    #[test]
    fn parses_flatpak_and_xdg_desktop_overrides_and_filters() {
        let user_dir = tempfile::tempdir().unwrap();
        let flatpak_dir = tempfile::tempdir().unwrap();
        let sys_dir = tempfile::tempdir().unwrap();

        // System app
        std::fs::write(
            sys_dir.path().join("org.kde.konsole.desktop"),
            r#"
[Desktop Entry]
Type=Application
Name=Konsole
GenericName=Terminal
Keywords=shell;prompt;command;
Exec=konsole %u
OnlyShowIn=KDE;

[Desktop Action new-window]
Name=Open a New Window
Exec=konsole --new-window
"#,
        )
        .unwrap();

        // System app hidden by user override
        std::fs::write(
            sys_dir.path().join("hidden-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Should Hide\nExec=/bin/true\n",
        )
        .unwrap();
        std::fs::write(
            user_dir.path().join("hidden-app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Should Hide\nExec=/bin/true\nHidden=true\n",
        )
        .unwrap();

        // Flatpak app
        std::fs::write(
            flatpak_dir.path().join("org.mozilla.firefox.desktop"),
            r#"
[Desktop Entry]
Type=Application
Name=Firefox
GenericName=Web Browser
Exec=/usr/bin/flatpak run --branch=stable --arch=x86_64 --command=firefox --file-forwarding org.mozilla.firefox @@u %u @@
Categories=Network;WebBrowser;
"#,
        )
        .unwrap();

        let dirs = vec![
            user_dir.path().to_path_buf(),
            flatpak_dir.path().to_path_buf(),
            sys_dir.path().to_path_buf(),
        ];

        // On KDE (Bazzite KDE): both Konsole and Firefox visible; hidden-app suppressed
        let kde_apps = discover_apps_in_dirs(&dirs, &["kde".into()]);
        let kde_ids: Vec<&str> = kde_apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(kde_ids, vec!["org.mozilla.firefox", "org.kde.konsole"]);
        let konsole = kde_apps.iter().find(|a| a.app_id == "org.kde.konsole").unwrap();
        assert_eq!(konsole.name, "Konsole"); // Action section Name= did NOT overwrite!
        assert!(konsole.keywords.iter().any(|k| k == "Terminal"));

        let firefox = kde_apps
            .iter()
            .find(|a| a.app_id == "org.mozilla.firefox")
            .unwrap();
        assert!(firefox.keywords.iter().any(|k| k == "flatpak"));

        // On GNOME (Bazzite GNOME): OnlyShowIn=KDE hides Konsole, Firefox remains
        let gnome_apps = discover_apps_in_dirs(&dirs, &["gnome".into()]);
        let gnome_ids: Vec<&str> = gnome_apps.iter().map(|a| a.app_id.as_str()).collect();
        assert_eq!(gnome_ids, vec!["org.mozilla.firefox"]);
    }

    #[test]
    fn splits_desktop_exec_safely_with_quotes_and_field_codes() {
        let argv = split_desktop_exec(
            r#"/usr/bin/flatpak run --command="my app" org.example.App %U --name=%c --file=%k %%"#,
            "My App",
            Path::new("/var/lib/flatpak/exports/share/applications/org.example.App.desktop"),
        );
        assert_eq!(
            argv,
            vec![
                "/usr/bin/flatpak",
                "run",
                "--command=my app",
                "org.example.App",
                "--name=My App",
                "--file=/var/lib/flatpak/exports/share/applications/org.example.App.desktop",
                "%",
            ]
        );

        let flatpak_argv = split_desktop_exec(
            "/usr/bin/flatpak run --branch=stable --file-forwarding org.mozilla.firefox @@u %u @@",
            "Firefox",
            Path::new("/var/lib/flatpak/exports/share/applications/org.mozilla.firefox.desktop"),
        );
        assert_eq!(
            flatpak_argv,
            vec![
                "/usr/bin/flatpak",
                "run",
                "--branch=stable",
                "--file-forwarding",
                "org.mozilla.firefox",
            ]
        );
    }
}
