//! On-demand, read-only guidance. No accounts, keys or clipboard data are read.
use super::*;
use cast_platform::OsProfile;

const TITLE: &str = "Setup & Diagnostics";

pub(super) struct Setup {
    hotkey: String,
    history: bool,
    allow_unknown: bool,
    connections: bool,
}

impl Setup {
    pub(super) fn new(config: &AeroCastConfig) -> Self {
        Self {
            hotkey: cast_config::shortcut_label(&config.general.hotkey, config.general.show_hyper),
            history: config.clipboard.enabled,
            allow_unknown: config.clipboard.allow_unknown_source,
            connections: config.is_plugin_enabled(connections::ID),
        }
    }

    pub(super) fn row(&self, query: &str) -> Option<CatalogEntry> {
        let terms = "general setup & diagnostics doctor get started first run troubleshoot dependencies permissions";
        if !query.split_whitespace().all(|w| terms.contains(w)) {
            return None;
        }
        let history = if self.history { "on" } else { "off" };
        let mut row = entry(
            TITLE,
            &format!("Launcher: {} · Clipboard history {history}", self.hotkey),
            vec![action("diagnostics", "Check Setup")],
        );
        row.payload.insert("group".into(), "General".into());
        Some(row)
    }

    pub(super) fn report(
        &self,
        profile: OsProfile,
        providers: &BTreeMap<String, Provider>,
        status: &BTreeMap<String, String>,
    ) -> PluginActionOutcome {
        let platform = match profile {
            OsProfile::Macos => "macOS",
            OsProfile::Windows => "Windows",
            OsProfile::LinuxX11 => "Linux (X11)",
            OsProfile::LinuxWaylandLayerShell => "Linux (Wayland)",
            OsProfile::LinuxWaylandGnome => "GNOME (Wayland)",
        };
        let mut lines = vec![
            format!("## Launcher on {platform}"),
            format!("Saved launcher shortcut: **{}**.", self.hotkey),
        ];
        if status.contains_key("config-changed") {
            lines.push("**Config invalid or changed.** Check **Open Config File**, then run **Reload Config**. Login settings were not applied.".into());
        }
        if let Some(registration) = status.get("hotkeys") {
            lines.push(registration_summary(registration));
        }
        if let Some(active) = status.get("active-launcher") {
            lines.push(format!("Use **{active}** to show or hide AeroCast now."));
        } else if status.contains_key("launcher-failed") {
            lines.push("**Launcher shortcut unavailable.** Try `aerocast toggle` until you choose a free shortcut.".into());
        }
        if let Some(chords) = status.get("failed-hotkeys") {
            lines.push(format!(
                "**Registration failed:** {chords}. Release the keys in other apps or reassign them under **Shortcuts → Manage Aliases & Hotkeys**."
            ));
        }
        if let Some(chords) = status.get("inactive-hotkeys") {
            lines.push(format!(
                "**Unavailable commands:** {chords}. Enable the command or plugin, or search for `repair` in **Manage Aliases & Hotkeys** to remove the binding."
            ));
        }
        lines.push(match profile {
            OsProfile::Macos => "Change **Launcher Hotkey** in General. If another app owns the shortcut, free it and reload or choose another chord. `mod` means Command, `alt` means Option.",
            OsProfile::Windows => "If the shortcut is taken, change **Launcher Hotkey** in General. `mod` means the Windows key.",
            OsProfile::LinuxX11 => "Change **Launcher Hotkey** in General or bind `aerocast toggle` in desktop shortcuts. `mod` means Super.",
            _ => "Approve the desktop portal request. If it fails, bind `aerocast toggle` in desktop shortcuts. `mod` means Super.",
        }.into());
        if status.contains_key("tray-unavailable") {
            lines.push(match profile {
                OsProfile::Windows => "The tray icon is unavailable. Restart AeroCast after Windows Explorer starts.",
                OsProfile::Macos => "The menu bar icon is unavailable. Turn **Show in Menu Bar** off and back on.",
                _ => "The tray icon needs a StatusNotifier host. Enable tray support in your desktop or turn off **Show Tray Icon**.",
            }.into());
        }
        lines.push("## Clipboard History".into());
        let value = |key: &str| status.get(key).map_or("", String::as_str);
        if profile == OsProfile::LinuxWaylandGnome {
            let state = if self.history {
                "Capture unavailable"
            } else {
                "Off"
            };
            lines.push(format!("**{state}.** GNOME Wayland needs a compatible Shell bridge for capture. Use an X11 session or keep history off."));
        } else if !self.history {
            lines.push("**Off.** To save copies locally, review **Excluded Apps** and **Retention Days** in Clipboard, then turn on history.".into());
        } else if providers.get(clipboard::ID).is_some_and(|p| !p.enabled) {
            lines.push("**Paused.** Enable the Clipboard History plugin in **Plugins**.".into());
        } else {
            lines.push(match value("capture") {
                "disabled: sleep monitoring unavailable or suspended" => "**Paused.** Resume your desktop session and restart AeroCast to reconnect sleep monitoring.",
                "disabled or locked" | "not connected" => "**Waiting for capture.** Unlock your session and reload the config.",
                _ if !self.allow_unknown && matches!(profile, OsProfile::Macos | OsProfile::LinuxWaylandLayerShell) =>
                    "**Blocked by source policy.** This desktop cannot verify the source app. Only enable **Allow Unknown Sources** if you accept unattributed copies.",
                s if s.contains("unavailable") => "**Capture unavailable.** Check your desktop session and restart AeroCast.",
                _ => "**On.** Copy a sample line, then open **Clipboard History** to check capture.",
            }.into());
            match value("storage") {
                "encrypted" => lines.push("History is encrypted on disk.".into()),
                s if s.starts_with("memory only") => lines.push("**Memory only.** Unlock your system keychain and check that local storage is writable, then reload the config.".into()),
                _ => {}
            }
        }
        match profile {
            OsProfile::Macos => lines.push("For automatic paste, allow AeroCast in **System Settings → Privacy & Security → Accessibility**. Otherwise paste with ⌘V.".into()),
            OsProfile::Windows => lines.push("If automatic paste falls back to copy, focus the destination and press Ctrl+V.".into()),
            OsProfile::LinuxWaylandGnome => {}
            OsProfile::LinuxWaylandLayerShell => lines.push("Capture needs Wayland data control. If your compositor lacks it, use an X11 session. Paste with Ctrl+V.".into()),
            OsProfile::LinuxX11 => lines.push("Capture needs XFixes on your X11 display. Paste with Ctrl+V.".into()),
        }
        match value("missing-copy") {
            "xclip" => lines.push("**Missing xclip.** Install `xclip` for X11 clipboard writes. `xsel` handles text only.".into()),
            "wl-copy" => lines.push("**Missing wl-copy.** Install `wl-clipboard` for Wayland clipboard writes.".into()),
            _ => {}
        }
        lines.push("## Integrations".into());
        let can_connect = self.connections && !status.contains_key("monitor-unavailable");
        lines.push(if can_connect {
            "Choose **Actions → Manage Connections** for accounts and permissions. Enable optional tools in **Plugins**."
        } else if self.connections {
            "**Connections paused.** Resume your desktop session and restart AeroCast to reconnect session monitoring."
        } else {
            "Connections is disabled. Enable `builtin.connections` in the config file and run **Reload Config** to manage accounts."
        }.into());
        if providers.values().any(|p| p.enabled && !p.active) {
            lines.push("**Inactive extensions.** In Plugins, look for “Inactive”. Check `aerocast plugin inspect <id>` and review requested permissions before granting access.".into());
        }
        if status.contains_key("missing-js") {
            lines.push("**JavaScript runtime missing.** Install Node.js or Bun, or correct `extensions.node-path` and reload the config.".into());
        }
        if !std::path::Path::new(curl_command().get_program()).is_file() {
            lines.push("**System curl missing.** Install or restore `curl` for calendar feeds, Todoist and market data.".into());
        }
        let mut back = action("close-diagnostics", "Back to Settings");
        back.shortcut = Some("Enter".into());
        let mut actions = vec![back];
        if can_connect {
            actions.push(action("connections", "Manage Connections"));
        }
        PluginActionOutcome::PushDetailWithActions {
            title: TITLE.into(),
            markdown: lines.join("\n\n"),
            metadata: vec![],
            actions,
            payload: BTreeMap::new(),
        }
    }
}

// Keep portal descriptions and raw OS errors out of the rendered document.
fn registration_summary(status: &str) -> String {
    if status.starts_with("Waiting for desktop shortcut approval") {
        return "Waiting for your desktop to approve the shortcuts.".into();
    }
    if status == "Not started" || status.contains(": registering ") {
        return "Shortcut registration is pending. Check again in a moment.".into();
    }
    if let Some((_, message)) = status.split_once(": ")
        && let Some((active, total)) = message
            .split_whitespace()
            .next()
            .and_then(|s| s.split_once('/'))
        && let (Ok(active), Ok(total)) = (active.parse::<usize>(), total.parse::<usize>())
    {
        if active == total {
            return format!("Shortcuts active: {active} of {total}.");
        }
        return format!(
            "**{active} of {total} shortcuts active.** Check for conflicts in **Shortcuts → Manage Aliases & Hotkeys**."
        );
    }
    "**Shortcuts unavailable.** Check for conflicts in desktop keyboard settings.".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    fn check(profile: OsProfile, enabled: bool, status: &[(&str, &str)]) -> String {
        let mut config = AeroCastConfig::default_for_profile(profile);
        config.clipboard.enabled = enabled;
        config.clipboard.allow_unknown_source = false;
        config.general.hotkey = "ctrl-alt-space".into();
        let backend = MockPlatformBackend {
            profile: Some(profile),
            ..Default::default()
        };
        let settings = plugin(&config, Arc::new(backend), &[]);
        let mut row = settings.search("doctor", 1, &|| false).unwrap().remove(0);
        assert_eq!(row.payload["group"], "General");
        assert_eq!(
            settings.search("", 1, &|| false).unwrap()[0].title,
            row.title
        );
        for &(key, value) in status {
            row.payload.insert(key.into(), value.into());
        }
        let PluginActionOutcome::PushDetailWithActions {
            markdown,
            actions,
            payload,
            ..
        } = settings.execute(&row.stable_key, &row.actions[0].id.0, &row.payload, None)
        else {
            panic!("diagnostics must be a read-only detail")
        };
        assert!(payload.is_empty());
        assert!(matches!(
            settings.execute(&row.stable_key, &actions[0].id.0, &payload, None),
            PluginActionOutcome::Done {
                hide_overlay: false,
                ..
            }
        ));
        assert!(actions.iter().any(|a| a.id.0 == "connections"));
        assert!(markdown.contains("ctrl-alt-space"));
        markdown
    }

    #[test]
    fn setup_does_not_imply_opt_in_or_expose_provider_errors() {
        let text = check(
            OsProfile::LinuxWaylandLayerShell,
            false,
            &[
                (
                    "hotkeys",
                    "Desktop portal: 1/2 active (private portal description)",
                ),
                ("storage", "memory only (private error)"),
                ("missing-copy", "wl-copy"),
                ("missing-js", "true"),
            ],
        );
        for expected in [
            "Off",
            "1 of 2",
            "aerocast toggle",
            "wl-clipboard",
            "Node.js",
            "Connections",
        ] {
            assert!(text.contains(expected), "{text}");
        }
        assert!(!text.contains("private"));
        assert!(!text.contains("Memory only"));
    }

    #[test]
    fn remedies_follow_the_platform_and_live_policy() {
        let mac = check(
            OsProfile::Macos,
            true,
            &[("storage", "memory only (Locked)")],
        );
        assert!(mac.contains("Allow Unknown Sources"));
        assert!(mac.contains("Accessibility"));
        assert!(mac.contains("Memory only"));
        let gnome = check(OsProfile::LinuxWaylandGnome, true, &[]);
        assert!(gnome.contains("Shell bridge"));
        assert!(gnome.contains("Capture unavailable"));
        let windows = check(
            OsProfile::Windows,
            true,
            &[("storage", "encrypted"), ("inactive-hotkeys", "ctrl-alt-k")],
        );
        assert!(windows.contains("encrypted"));
        assert!(windows.contains("ctrl-alt-k"));
        assert!(windows.contains("repair"));
        assert!(!windows.contains("Allow Unknown Sources"));
    }
}
