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
        "End the current macOS session",
        Perform(SystemAction::LogOut),
    ),
    (
        "show-desktop",
        "Show Desktop",
        "Reveal the desktop (macOS or X11)",
        Perform(SystemAction::ShowDesktop),
    ),
    (
        "restore-windows",
        "Restore Windows",
        "Leave Show Desktop mode (X11)",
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
        "Mute or unmute the default audio input (Linux)",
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
        "Search PID or name; SIGTERM or SIGKILL",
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
            LogOut | HideAllApps | UnhideAllApps | QuitAllApps | ToggleDock | EjectAllDisks,
        ) if profile != Macos => Some("Unavailable: requires macOS"),
        Perform(ShowDesktop) if !matches!(profile, Macos | LinuxX11) => {
            Some("Unavailable: requires macOS or X11")
        }
        Perform(RestoreWindows) if profile != LinuxX11 => Some("Unavailable: requires X11"),
        Perform(ToggleNotifications) if !matches!(profile, LinuxX11 | LinuxWaylandGnome) => {
            Some("Unavailable: requires GNOME")
        }
        Perform(ToggleMicrophone) if matches!(profile, Macos | Windows) => {
            Some("Unavailable: requires Linux audio controls")
        }
        // Confetti is handled by the overlay, without a native system backend.
        Perform(Confetti) => None,
        Perform(_) | Devices(_) | Processes | Command::Volume if profile == Windows => {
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
    fn system_requirements_distinguish_native_actions_from_overlay_commands() {
        for (id, profile, unsupported) in [
            ("confetti", OsProfile::Windows, false),
            ("volume-50", OsProfile::Windows, true),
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
