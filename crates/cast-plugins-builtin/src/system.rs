//! Closed set of host-resolved commands. No executable or target comes from
//! a plugin payload, query, or the serialized plugin outcome protocol.
use cast_platform::PlatformBackend;
use cast_platform::system::{Direction, SystemAction};
use cast_plugin_api::{CatalogEntry, PluginActionOutcome, PluginId};
use cast_protocol::{ActionId, ActionNode, IconSpec, StableCommandKey};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Perform(SystemAction),
    Devices(Direction),
    Processes,
    Volume,
    Reload,
    Edit,
    Restart,
    Export,
}
impl Command {
    pub fn destructive(&self) -> bool {
        match self {
            Self::Restart => true,
            Self::Perform(action) => action.destructive(),
            _ => false,
        }
    }
}
use Command::*;
macro_rules! preset {
    ($level:literal) => {
        (
            concat!("volume-", stringify!($level)),
            concat!("Set Volume to ", stringify!($level), "%"),
            "Set the default output volume",
            Perform(SystemAction::Volume($level)),
        )
    };
}

pub(super) const COMMANDS: &[(&str, &str, &str, Command)] = &[
    (
        "lock",
        "Lock Screen",
        "Lock this session",
        Perform(SystemAction::Lock),
    ),
    (
        "sleep",
        "Sleep",
        "Suspend this computer",
        Perform(SystemAction::Sleep),
    ),
    (
        "sleep-display",
        "Sleep Display",
        "Put the display to sleep",
        Perform(SystemAction::SleepDisplay),
    ),
    (
        "restart-computer",
        "Restart Computer",
        "Restart the operating system",
        Perform(SystemAction::RestartComputer),
    ),
    (
        "shut-down",
        "Shut Down",
        "Power off this computer",
        Perform(SystemAction::ShutDown),
    ),
    (
        "log-out",
        "Log Out",
        "End the current session",
        Perform(SystemAction::LogOut),
    ),
    (
        "show-desktop",
        "Show Desktop",
        "Reveal the desktop",
        Perform(SystemAction::ShowDesktop),
    ),
    (
        "restore-windows",
        "Restore Windows",
        "Leave Show Desktop mode",
        Perform(SystemAction::RestoreWindows),
    ),
    (
        "hide-all-apps",
        "Hide All Apps",
        "Hide open apps except Finder and AeroCast (macOS)",
        Perform(SystemAction::HideAllApps),
    ),
    (
        "unhide-all-apps",
        "Unhide All Apps",
        "Show hidden apps except Finder and AeroCast (macOS)",
        Perform(SystemAction::UnhideAllApps),
    ),
    (
        "quit-all-apps",
        "Quit All Apps",
        "Ask open apps except Finder and AeroCast to quit (macOS)",
        Perform(SystemAction::QuitAllApps),
    ),
    (
        "toggle-dock",
        "Toggle Dock Auto-Hide",
        "Show or automatically hide the Dock (macOS)",
        Perform(SystemAction::ToggleDock),
    ),
    (
        "toggle-notifications",
        "Toggle Notification Banners",
        "Turn Do Not Disturb on or off (GNOME)",
        Perform(SystemAction::ToggleNotifications),
    ),
    (
        "empty-trash",
        "Empty Trash",
        "Permanently delete all trashed files",
        Perform(SystemAction::EmptyTrash),
    ),
    (
        "dark-mode",
        "Toggle Dark Mode",
        "Switch light and dark appearance",
        Perform(SystemAction::DarkMode),
    ),
    (
        "toggle-hidden-files",
        "Toggle Hidden Files",
        "Show or hide hidden files",
        Perform(SystemAction::ToggleHiddenFiles),
    ),
    (
        "toggle-desktop-icons",
        "Toggle Desktop Icons",
        "Show or hide desktop icons",
        Perform(SystemAction::ToggleDesktopIcons),
    ),
    (
        "eject-all-disks",
        "Eject All Disks",
        "Eject all removable disks",
        Perform(SystemAction::EjectAllDisks),
    ),
    (
        "toggle-bluetooth",
        "Toggle Bluetooth",
        "Turn Bluetooth on or off",
        Perform(SystemAction::ToggleBluetooth),
    ),
    (
        "toggle-wifi",
        "Toggle Wi-Fi",
        "Turn Wi-Fi on or off",
        Perform(SystemAction::ToggleWifi),
    ),
    (
        "confetti",
        "Confetti",
        "Celebrate with a burst of confetti",
        Perform(SystemAction::Confetti),
    ),
    (
        "audio-input",
        "Switch Audio Input",
        "Choose default microphone",
        Devices(Direction::Input),
    ),
    (
        "audio-output",
        "Switch Audio Output",
        "Choose default speakers or headphones",
        Devices(Direction::Output),
    ),
    (
        "volume",
        "Volume Control",
        "Set output volume from 0 to 100%",
        Volume,
    ),
    preset!(0),
    preset!(10),
    preset!(20),
    preset!(25),
    preset!(30),
    preset!(40),
    preset!(50),
    preset!(60),
    preset!(70),
    preset!(75),
    preset!(80),
    preset!(90),
    preset!(100),
    (
        "toggle-mute",
        "Toggle Mute",
        "Mute or unmute the default audio output",
        Perform(SystemAction::ToggleMute),
    ),
    (
        "toggle-microphone",
        "Toggle Microphone Mute",
        "Mute or unmute the default audio input",
        Perform(SystemAction::ToggleMicrophone),
    ),
    (
        "media-play",
        "Play Media",
        "Resume playback",
        Perform(SystemAction::MediaPlay),
    ),
    (
        "media-pause",
        "Pause Media",
        "Pause playback",
        Perform(SystemAction::MediaPause),
    ),
    (
        "media-play-pause",
        "Play/Pause Media",
        "Toggle playback",
        Perform(SystemAction::MediaPlayPause),
    ),
    (
        "media-next",
        "Next Track",
        "Skip media forward",
        Perform(SystemAction::MediaNext),
    ),
    (
        "media-previous",
        "Previous Track",
        "Skip media backward",
        Perform(SystemAction::MediaPrevious),
    ),
    (
        "processes",
        "Process Killer",
        "Search by name or PID to quit or force quit",
        Processes,
    ),
    (
        "reload-config",
        "Reload Config",
        "Apply AeroCast settings",
        Reload,
    ),
    (
        "open-config",
        "Open Config in $EDITOR",
        "Edit AeroCast settings",
        Edit,
    ),
    (
        "restart",
        "Restart AeroCast",
        "Replace the running daemon",
        Restart,
    ),
    (
        "export-diagnostics",
        "Export Diagnostics",
        "Save AeroCast doctor JSON",
        Export,
    ),
];
/// Keep stable keys discoverable even when the current desktop cannot run them.
pub(super) fn unavailable(
    command: &Command,
    profile: cast_platform::OsProfile,
) -> Option<&'static str> {
    use SystemAction::*;
    use cast_platform::OsProfile::*;
    match command {
        Perform(
            Lock | Sleep | SleepDisplay | RestartComputer | ShutDown | EmptyTrash | Volume(_)
            | ToggleMute | MediaPlay | MediaPause | MediaPlayPause | MediaPrevious | MediaNext,
        ) | Command::Volume if profile == Windows => None,
        Perform(LogOut) if !matches!(profile, Macos | Windows) => {
            Some("Unavailable: requires macOS or Windows")
        }
        Perform(
            HideAllApps | UnhideAllApps | QuitAllApps | ToggleDock | EjectAllDisks,
        ) if profile != Macos => Some("Unavailable: requires macOS"),
        Perform(ShowDesktop) if !matches!(profile, Macos | LinuxX11 | Windows) => {
            Some("Unavailable: requires macOS, Windows or X11")
        }
        Perform(RestoreWindows) if !matches!(profile, LinuxX11 | Windows) => {
            Some("Unavailable: requires Windows or X11")
        }
        Perform(ToggleNotifications) if !matches!(profile, LinuxX11 | LinuxWaylandGnome) => {
            Some("Unavailable: requires GNOME")
        }
        Perform(ToggleMicrophone) if profile == Macos => {
            Some("Unavailable: requires Windows or Linux audio controls")
        }
        Perform(LogOut | ShowDesktop | RestoreWindows | ToggleMicrophone) => None,
        // Confetti is handled by the overlay, without a native system backend.
        Perform(Confetti) => None,
        Devices(_) if profile == Windows => {
            Some("Choose the default device in Windows Sound settings")
        }
        Perform(_) | Command::Volume if profile == Windows => {
            Some("Unavailable: requires Linux or macOS")
        }
        _ => None,
    }
}

pub fn command(id: &str) -> Option<Command> {
    COMMANDS
        .iter()
        .find(|row| row.0 == id)
        .map(|row| row.3.clone())
}

fn related(id: &str) -> &'static [&'static str] {
    match id {
        "lock" => &["settings-lock-screen", "settings-privacy"],
        "sleep" => &["settings-battery", "settings-lock-screen"],
        "battery-status" => &["copy-battery", "settings-battery"],
        "sleep-display" => &["settings-displays", "settings-lock-screen"],
        "log-out" => &["settings-users"],
        "restart-computer" | "shut-down" => &["settings-software-update"],
        "toggle-dock" | "toggle-desktop-icons" => &["settings-desktop-dock"],
        "empty-trash" | "eject-disks" | "eject-all-disks" => &["settings-storage"],
        "dark-mode" => &["settings-appearance", "settings-displays"],
        "toggle-wifi" | "settings-bluetooth" => &["settings-wifi", "settings-network"],
        "toggle-bluetooth" | "settings-wifi" => &["settings-bluetooth", "settings-network"],
        "settings-network" => &["settings-wifi", "settings-bluetooth"],
        "audio-input" | "toggle-microphone" => {
            &["toggle-microphone", "settings-sound", "settings-privacy"]
        }
        id if matches!(
            id,
            "volume" | "toggle-mute" | "audio-output" | "settings-sound"
        ) || matches!(command(id), Some(Perform(SystemAction::Volume(_)))) =>
        {
            &[
                "toggle-mute",
                "volume-25",
                "volume-50",
                "volume-75",
                "settings-sound",
            ]
        }
        "media-play" | "media-pause" | "media-play-pause" | "media-next" | "media-previous" => &[
            "media-play-pause",
            "media-next",
            "media-previous",
            "toggle-mute",
            "settings-sound",
        ],
        "open-config" | "reload-config" => &["copy-config-path"],
        "doctor" | "export-diagnostics" => &["copy-system-info", "copy-config-path"],
        _ => &[],
    }
}

fn related_actions(
    id: &str,
    profile: cast_platform::OsProfile,
) -> impl Iterator<Item = ActionNode> + '_ {
    related(id).iter().copied().filter_map(move |target| {
        if target == id
            || (id.starts_with("settings-") && !super::settings_panes(profile).iter().any(|p| p.id == id))
        {
            return None;
        }
        let title = if target.starts_with("copy-") {
            match target {
                "copy-config-path" => "Copy Config Path",
                "copy-battery" => "Copy Battery Status",
                "copy-system-info" => "Copy AeroCast Version and Platform",
                _ => return None,
            }
            .into()
        } else if let Some(pane) = super::settings_panes(profile).iter().find(|p| p.id == target) {
            format!("Open {} Settings", pane.title)
        } else {
            let (_, title, _, cmd @ Perform(_)) = COMMANDS.iter().find(|row| row.0 == target)?
            else {
                return None;
            };
            // Destructive commands must always go through the host confirmation flow.
            if cmd.destructive() || unavailable(cmd, profile).is_some() {
                return None;
            }
            (*title).into()
        };
        Some(ActionNode {
            id: ActionId(target.into()),
            title,
            shortcut: None,
            destructive: false,
            section: Some("Related".into()),
        })
    })
}

pub(super) fn actions(id: &str, title: &str, profile: cast_platform::OsProfile) -> Vec<ActionNode> {
    let pane = id.starts_with("settings-");
    // Windows exposes a Sound settings page, not a public default-endpoint
    // setter. Route Enter through the same closed settings action as the panel.
    let sound_settings = profile == cast_platform::OsProfile::Windows
        && matches!(id, "audio-input" | "audio-output");
    let primary_id = if sound_settings {
        "settings-sound"
    } else if pane {
        "open"
    } else {
        "run"
    };
    let label = match id {
        "doctor" => "Show Diagnostics",
        "plugins" => "View Installed Plugins",
        "battery-status" => "Show Battery Status",
        "eject-disks" => "Choose Disk to Eject",
        "processes" if profile == cast_platform::OsProfile::Windows => "Choose App to Quit",
        "processes" => "Choose Process to Terminate",
        "volume" => "Choose Output Volume",
        _ if sound_settings => "Open Sound Settings",
        "audio-input" => "Choose Input Device",
        "audio-output" => "Choose Output Device",
        "confetti" => "Launch Confetti",
        _ => title,
    };
    let primary = ActionNode {
        id: ActionId(primary_id.into()),
        title: if pane {
            format!("Open {title} Settings")
        } else {
            label.into()
        },
        shortcut: Some("Enter".into()),
        destructive: command(id).is_some_and(|cmd| cmd.destructive()),
        section: None,
    };
    std::iter::once(primary)
        .chain(related_actions(id, profile).filter(|node| node.id.0 != primary_id))
        .collect()
}

pub(super) fn execute_related(
    backend: &dyn PlatformBackend,
    id: &str,
    action: &str,
    cancelled: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    if cancelled()
        || backend.is_session_locked()
        || !related_actions(id, backend.profile()).any(|node| node.id.0 == action)
    {
        return PluginActionOutcome::Error("Unavailable system action".into());
    }
    if action.starts_with("copy-") {
        let result = match action {
            "copy-config-path" => {
                super::config_edit::config_path().map(|p| p.display().to_string())
            }
            "copy-system-info" => Ok(format!(
                "AeroCast {} · {:?}",
                env!("CARGO_PKG_VERSION"),
                backend.profile()
            )),
            "copy-battery" => backend
                .system()
                .ok_or_else(|| "System controls unavailable".to_owned())
                .and_then(|system| system.battery_status(cancelled)),
            _ => Err("Unknown system action".into()),
        };
        return match result {
            Ok(text) => PluginActionOutcome::CopyToClipboard {
                text,
                concealed: false,
                hud: Some("Copied".into()),
                hide_overlay: true,
            },
            Err(message) => PluginActionOutcome::Error(message),
        };
    }
    if let Some(pane) = super::settings_panes(backend.profile()).iter().find(|p| p.id == action) {
        return PluginActionOutcome::OpenTarget {
            target: pane.url.into(),
            hide_overlay: true,
        };
    }
    let (Some(Perform(operation)), Some(system)) = (command(action), backend.system()) else {
        return PluginActionOutcome::Error("System controls unavailable".into());
    };
    match system.perform(&operation, cancelled) {
        Ok(()) => PluginActionOutcome::Done {
            hide_overlay: false,
            hud: None,
            toast: None,
        },
        Err(message) => PluginActionOutcome::Error(message),
    }
}

/// Query battery status from the platform system backend and format it as an in-place HUD outcome.
pub fn battery_status_outcome(
    backend: &dyn PlatformBackend,
    cancelled: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    if cancelled() {
        return PluginActionOutcome::Error("Cancelled".into());
    }
    let Some(system) = backend.system() else {
        return PluginActionOutcome::Error("System controls unavailable".into());
    };
    match system.battery_status(cancelled) {
        Ok(status) => PluginActionOutcome::Done {
            hide_overlay: false,
            hud: Some(status),
            toast: None,
        },
        Err(err) => PluginActionOutcome::Error(err),
    }
}

/// Returns the Lucide vector icon name for a built-in system command.
pub(super) fn icon_name(id: &str) -> &'static str {
    match id {
        "doctor" => "wrench",
        "plugins" => "puzzle",
        "battery-status" => "battery",
        "eject-disks" | "eject-all-disks" => "hard-drive",
        "lock" => "lock",
        "sleep" => "moon",
        "sleep-display" | "show-desktop" | "restore-windows" | "toggle-desktop-icons" => "monitor",
        "restart-computer" | "restart" | "reload-config" => "refresh-cw",
        "shut-down" => "power",
        "log-out" => "log-out",
        "hide-all-apps" | "toggle-hidden-files" => "eye-off",
        "unhide-all-apps" => "eye",
        "quit-all-apps" => "x-circle",
        "toggle-dock" => "panel-bottom",
        "toggle-notifications" => "bell-off",
        "empty-trash" => "trash-2",
        "dark-mode" => "sun-moon",
        "toggle-bluetooth" => "bluetooth",
        "toggle-wifi" => "wifi",
        "confetti" => "sparkles",
        "audio-input" | "toggle-microphone" => "mic",
        "audio-output" | "volume" => "volume-2",
        "toggle-mute" => "volume-x",
        "media-play" | "media-play-pause" => "play",
        "media-pause" => "pause",
        "media-next" => "skip-forward",
        "media-previous" => "skip-back",
        "processes" => "activity",
        "open-config" => "settings",
        "export-diagnostics" => "download",
        id if id.starts_with("volume-") => "volume-2",
        _ => "command",
    }
}

/// Search ejectable disks exposed by the platform system backend.
pub fn search_disks(
    backend: &dyn PlatformBackend,
    query: &str,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<CatalogEntry>, String> {
    if cancelled() || limit == 0 {
        return Ok(Vec::new());
    }
    let system = backend
        .system()
        .ok_or_else(|| "System controls unavailable".to_string())?;
    let needle = query.trim().to_ascii_lowercase();
    let disks = system.disks(cancelled)?;
    if cancelled() {
        return Ok(Vec::new());
    }
    Ok(disks
        .into_iter()
        .filter(|d| !d.trim().is_empty() && !d.starts_with('-') && !d.chars().any(char::is_control))
        .filter(|d| needle.is_empty() || d.to_ascii_lowercase().contains(&needle))
        .take(limit)
        .enumerate()
        .map(|(idx, disk)| {
            let mut payload = BTreeMap::new();
            payload.insert("disk".into(), disk.clone());
            CatalogEntry {
                stable_key: StableCommandKey::new("builtin.system", &format!("eject-disk-{idx}")),
                plugin_id: PluginId::new("builtin.system"),
                title: disk.clone(),
                subtitle: Some("Eject removable disk".into()),
                keywords: vec!["eject".into(), "disk".into(), "volume".into(), disk],
                icon: IconSpec::Symbol("hard-drive".into()),
                category: "Disks".into(),
                priority: 8,
                actions: vec![ActionNode {
                    id: ActionId("eject-disk".into()),
                    title: "Eject Disk".into(),
                    shortcut: Some("Enter".into()),
                    destructive: false,
                    section: None,
                }],
                payload,
            }
        })
        .collect())
}

/// Eject a specific removable disk via the platform system backend.
pub fn eject_disk_outcome(
    backend: &dyn PlatformBackend,
    disk: &str,
    cancelled: &dyn Fn() -> bool,
) -> PluginActionOutcome {
    if cancelled() {
        return PluginActionOutcome::Error("Cancelled".into());
    }
    if disk.trim().is_empty() || disk.starts_with('-') || disk.chars().any(char::is_control) {
        return PluginActionOutcome::Error("Invalid disk name".into());
    }
    let Some(system) = backend.system() else {
        return PluginActionOutcome::Error("System controls unavailable".into());
    };
    match system.perform(&SystemAction::EjectDisk(disk.into()), cancelled) {
        Ok(()) => PluginActionOutcome::Done {
            hide_overlay: true,
            hud: Some(format!("Ejected {disk}")),
            toast: None,
        },
        Err(err) => PluginActionOutcome::Error(err),
    }
}

/// Celebrate with a confetti burst outcome.
pub fn confetti_outcome() -> PluginActionOutcome {
    PluginActionOutcome::Confetti {
        hud: Some("Confetti!".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_config::AeroCastConfig;
    use cast_platform::{
        BackendCapabilities, FrontmostApp, InstalledApp, OsProfile, PasteOutcome, PlatformError,
        system::{Process, SystemActionsBackend},
    };
    use std::sync::{Arc, Mutex};

    struct FakeSystemBackend {
        disks: Vec<String>,
        battery: Result<String, String>,
        performed: Mutex<Vec<SystemAction>>,
    }

    impl SystemActionsBackend for FakeSystemBackend {
        fn devices(
            &self,
            _direction: Direction,
            _cancelled: &dyn Fn() -> bool,
        ) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }

        fn processes(&self, _cancelled: &dyn Fn() -> bool) -> Result<Vec<Process>, String> {
            Ok(Vec::new())
        }

        fn perform(
            &self,
            action: &SystemAction,
            _cancelled: &dyn Fn() -> bool,
        ) -> Result<(), String> {
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }

        fn disks(&self, _cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
            Ok(self.disks.clone())
        }

        fn battery_status(&self, _cancelled: &dyn Fn() -> bool) -> Result<String, String> {
            self.battery.clone()
        }
    }

    impl PlatformBackend for FakeSystemBackend {
        fn system(&self) -> Option<&dyn SystemActionsBackend> {
            Some(self)
        }
        fn profile(&self) -> OsProfile {
            OsProfile::Macos
        }
        fn capabilities(&self) -> BackendCapabilities {
            BackendCapabilities::empty()
        }
        fn discover_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
            Ok(Vec::new())
        }
        fn launch_app(&self, _app: &InstalledApp) -> Result<(), PlatformError> {
            Ok(())
        }
        fn open_url_or_path(&self, _target: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn frontmost_app(&self) -> Option<FrontmostApp> {
            None
        }
        fn write_clipboard(
            &self,
            _text: &str,
            _concealed: bool,
            _echo_nonce: [u8; 16],
        ) -> Result<(), PlatformError> {
            Ok(())
        }
        fn paste_to_origin_app(
            &self,
            _expected: &FrontmostApp,
            _text: &str,
            _echo_nonce: [u8; 16],
        ) -> Result<PasteOutcome, PlatformError> {
            Ok(PasteOutcome::Pasted)
        }
        fn is_session_locked(&self) -> bool {
            false
        }
    }

    #[test]
    fn related_actions_respect_the_source_platform_and_confirmation_boundary() {
        let backend = FakeSystemBackend {
            disks: vec![],
            battery: Ok(String::new()),
            performed: Mutex::default(),
        };
        for (id, title, _, command) in COMMANDS {
            let nodes = actions(id, title, backend.profile());
            assert_ne!(nodes[0].title, "Run");
            assert_eq!(nodes[0].destructive, command.destructive());
            assert!(
                nodes
                    .iter()
                    .skip(1)
                    .all(|node| !node.destructive && node.id.0 != *id)
            );
        }
        assert!(
            matches!(execute_related(&backend, "toggle-wifi", "settings-wifi", &|| false),
            PluginActionOutcome::OpenTarget { target, .. } if target.contains("wifi"))
        );
        assert_eq!(
            actions("toggle-wifi", "Toggle Wi-Fi", OsProfile::LinuxX11).len(),
            1
        );
        for target in ["shut-down", "restart", "empty-trash", "media-next"] {
            assert!(matches!(
                execute_related(&backend, "volume", target, &|| false),
                PluginActionOutcome::Error(_)
            ));
        }
        assert!(matches!(
            execute_related(&backend, "volume", "volume-50", &|| false),
            PluginActionOutcome::Done { .. }
        ));
        assert_eq!(
            *backend.performed.lock().unwrap(),
            [SystemAction::Volume(50)]
        );
    }

    #[test]
    fn system_requirements_distinguish_native_actions_from_overlay_commands() {
        for (id, profile, unsupported) in [
            ("confetti", OsProfile::Windows, false),
            ("volume-50", OsProfile::Windows, false),
            ("volume", OsProfile::Windows, false),
            ("toggle-microphone", OsProfile::Windows, false),
            ("show-desktop", OsProfile::Windows, false),
            ("restore-windows", OsProfile::Windows, false),
            ("media-pause", OsProfile::Windows, false),
            ("log-out", OsProfile::Windows, false),
            ("lock", OsProfile::Windows, false),
            ("audio-output", OsProfile::Windows, true),
            ("processes", OsProfile::Windows, false),
            ("quit-all-apps", OsProfile::Windows, true),
            ("show-desktop", OsProfile::LinuxWaylandGnome, true),
            ("show-desktop", OsProfile::LinuxX11, false),
            ("quit-all-apps", OsProfile::LinuxX11, true),
            ("quit-all-apps", OsProfile::Macos, false),
        ] {
            assert_eq!(
                unavailable(&command(id).unwrap(), profile).is_some(),
                unsupported,
                "{id} on {profile:?}"
            );
        }
    }

    #[test]
    fn new_system_commands_are_registered_with_expected_actions_and_safety() {
        let mut ids = std::collections::HashSet::new();
        for (id, _, _, cmd) in COMMANDS {
            assert!(ids.insert(id), "duplicate binding {id}");
            assert_eq!(command(id).as_ref(), Some(cmd));
        }
        assert_eq!(command("volume-101"), None);
        let cases = [
            ("sleep-display", SystemAction::SleepDisplay, false),
            (
                "toggle-hidden-files",
                SystemAction::ToggleHiddenFiles,
                false,
            ),
            (
                "toggle-desktop-icons",
                SystemAction::ToggleDesktopIcons,
                false,
            ),
            ("eject-all-disks", SystemAction::EjectAllDisks, true),
            ("toggle-bluetooth", SystemAction::ToggleBluetooth, false),
            ("toggle-wifi", SystemAction::ToggleWifi, false),
            ("volume-25", SystemAction::Volume(25), false),
            ("volume-100", SystemAction::Volume(100), false),
            ("media-play-pause", SystemAction::MediaPlayPause, false),
            ("toggle-mute", SystemAction::ToggleMute, false),
            ("hide-all-apps", SystemAction::HideAllApps, false),
            ("unhide-all-apps", SystemAction::UnhideAllApps, false),
            ("quit-all-apps", SystemAction::QuitAllApps, true),
            ("log-out", SystemAction::LogOut, true),
            ("shut-down", SystemAction::ShutDown, true),
            ("restart-computer", SystemAction::RestartComputer, true),
            ("confetti", SystemAction::Confetti, false),
        ];
        for (id, action, destructive) in &cases {
            let cmd = command(id).unwrap_or_else(|| panic!("missing command {id}"));
            assert_eq!(cmd, Command::Perform(action.clone()));
            assert_eq!(cmd.destructive(), *destructive, "{id}");
        }

        let backend: Arc<dyn PlatformBackend> = Arc::new(FakeSystemBackend {
            disks: Vec::new(),
            battery: Ok("85% · Discharging".into()),
            performed: Mutex::new(Vec::new()),
        });
        let plugin = super::super::default_builtin_plugins(
            backend,
            AeroCastConfig::default_for_profile(OsProfile::Macos),
        )
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.system")
        .unwrap();
        let items = plugin.root_items();
        for (id, _, destructive) in &cases {
            let item = items
                .iter()
                .find(|entry| entry.stable_key.command_id() == Some(*id))
                .unwrap_or_else(|| panic!("missing root item {id}"));
            assert_eq!(item.actions[0].destructive, *destructive, "{id}");
        }
    }

    #[test]
    fn confetti_and_battery_status_outcomes_work_and_respect_cancellation() {
        assert_eq!(
            confetti_outcome(),
            PluginActionOutcome::Confetti {
                hud: Some("Confetti!".into()),
            }
        );

        let backend = FakeSystemBackend {
            disks: Vec::new(),
            battery: Ok("92% · Charging".into()),
            performed: Mutex::new(Vec::new()),
        };
        assert_eq!(
            battery_status_outcome(&backend, &|| false),
            PluginActionOutcome::Done {
                hide_overlay: false,
                hud: Some("92% · Charging".into()),
                toast: None,
            }
        );
        assert!(matches!(
            battery_status_outcome(&backend, &|| true),
            PluginActionOutcome::Error(_)
        ));
    }

    #[test]
    fn eject_disks_search_filters_and_ejects_safely() {
        let backend = FakeSystemBackend {
            disks: vec![
                "/Volumes/Backup".into(),
                "/Volumes/USBDrive".into(),
                "-bad-flag".into(),
            ],
            battery: Err("unavailable".into()),
            performed: Mutex::new(Vec::new()),
        };
        let all = search_disks(&backend, "", 10, &|| false).unwrap();
        assert_eq!(all.len(), 2);
        let filtered = search_disks(&backend, "usb", 10, &|| false).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title, "/Volumes/USBDrive");
        assert_eq!(filtered[0].payload["disk"], "/Volumes/USBDrive");
        assert_eq!(filtered[0].actions[0].id.0, "eject-disk");

        let outcome = eject_disk_outcome(&backend, "/Volumes/USBDrive", &|| false);
        assert_eq!(
            outcome,
            PluginActionOutcome::Done {
                hide_overlay: true,
                hud: Some("Ejected /Volumes/USBDrive".into()),
                toast: None,
            }
        );
        assert_eq!(
            *backend.performed.lock().unwrap(),
            vec![SystemAction::EjectDisk("/Volumes/USBDrive".into())]
        );
        assert!(matches!(
            eject_disk_outcome(&backend, "-rf", &|| false),
            PluginActionOutcome::Error(_)
        ));
    }
}
