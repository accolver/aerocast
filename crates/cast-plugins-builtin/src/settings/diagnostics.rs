//! On-demand, read-only guidance. No accounts, keys or clipboard data are read.
use super::*;
use cast_platform::OsProfile;

const TITLE: &str = "Setup & Diagnostics";

pub(super) struct Setup {
    hotkey: String,
    launcher_chord: String,
    history: bool,
    allow_unknown: bool,
    connections: bool,
}

impl Setup {
    pub(super) fn new(config: &AeroCastConfig, profile: OsProfile) -> Self {
        let hotkey = cast_config::shortcut_label(&config.general.hotkey, config.general.show_hyper);
        Self {
            hotkey: cast_platform::hotkey::display(&hotkey, profile),
            launcher_chord: cast_platform::hotkey::canonical(&hotkey).unwrap_or(hotkey),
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
        let active = status.get("active-launcher");
        let fallback = active.is_some_and(|chord| chord != &self.launcher_chord);
        let mut lines = vec![format!("## Launcher on {platform}")];
        match active {
            Some(chord) if fallback => lines.push(format!(
                "Use **{}** for now. The saved shortcut **{}** is unavailable.",
                cast_platform::hotkey::display(chord, profile),
                self.hotkey
            )),
            Some(_) => lines.push(format!("Launcher shortcut: **{}**.", self.hotkey)),
            None => lines.push(format!("Saved launcher shortcut: **{}**.", self.hotkey)),
        }
        if status.contains_key("config-changed") {
            lines.push("**Config invalid or changed.** Check **Open Config File**, then run **Reload Config**. Login settings were not applied.".into());
        }
        if status.contains_key("launcher-failed") {
            lines.push("**Launcher shortcut unavailable.** Try `aerocast toggle` until you choose a free shortcut.".into());
        }
        match status.get("hotkeys").map(String::as_str) {
            Some("pending") => lines.push("Registering shortcuts. Check again in a moment.".into()),
            Some("approval") => {
                lines.push("Waiting for your desktop to approve the shortcuts.".into())
            }
            Some("registered") => {
                if let (Some(active), Some(total)) = (
                    status
                        .get("hotkeys-active")
                        .and_then(|n| n.parse::<usize>().ok()),
                    status
                        .get("hotkeys-total")
                        .and_then(|n| n.parse::<usize>().ok()),
                ) && active < total
                {
                    lines.push(format!("**{active} of {total} shortcuts active.**"));
                }
            }
            _ => {}
        }
        let labels = |chords: &str| {
            chords
                .split(", ")
                .filter(|chord| *chord != self.launcher_chord)
                .map(|chord| cast_platform::hotkey::display(chord, profile))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if let Some(chords) = status.get("failed-hotkeys").map(|s| labels(s))
            && !chords.is_empty()
        {
            lines.push(format!(
                "**Registration failed:** {chords}. Release the keys in other apps or reassign them under **Shortcuts → Manage Aliases & Hotkeys**."
            ));
        }
        if let Some(chords) = status.get("inactive-hotkeys") {
            let chords = labels(chords);
            lines.push(format!(
                "**Unavailable commands:** {chords}. Enable the command or plugin, or search for `repair` in **Manage Aliases & Hotkeys** to remove the binding."
            ));
        }
        if status.contains_key("launcher-failed") || fallback {
            lines.push(match profile {
                OsProfile::Macos | OsProfile::Windows => "Change **Launcher Hotkey** in General or free the shortcut and reload.",
                _ => "Change **Launcher Hotkey** in General or bind `aerocast toggle` in desktop shortcuts.",
            }.into());
        }
        if status.contains_key("tray-unavailable") {
            lines.push(match profile {
                OsProfile::Windows => "The tray icon is unavailable. Restart AeroCast after Windows Explorer starts.",
                OsProfile::Macos => "The menu bar icon is unavailable. Turn **Show in Menu Bar** off and back on.",
                _ => "Enable tray support on your desktop or turn off **Show Tray Icon**.",
            }.into());
        }
        lines.push("## Clipboard History".into());
        let value = |key: &str| status.get(key).map_or("", String::as_str);
        if !self.history {
            lines.push(
                "**Off.** Review **Excluded Apps** and **Retention Days** before enabling history."
                    .into(),
            );
        } else if profile == OsProfile::LinuxWaylandGnome {
            lines.push("**Capture unavailable.** GNOME Wayland needs a compatible Shell bridge. Use an X11 session or turn history off.".into());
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
            match profile {
                OsProfile::Macos => lines.push("For automatic paste, allow AeroCast in **System Settings → Privacy & Security → Accessibility**. Otherwise paste with ⌘V.".into()),
                OsProfile::Windows => lines.push("If automatic paste falls back to copy, focus the destination and press Ctrl+V.".into()),
                OsProfile::LinuxWaylandGnome => {}
                OsProfile::LinuxWaylandLayerShell => lines.push("Capture needs Wayland data control. If your compositor lacks it, use an X11 session. Paste with Ctrl+V.".into()),
                OsProfile::LinuxX11 => lines.push("Capture needs XFixes on your X11 display. Paste with Ctrl+V.".into()),
            }
        }
        match value("missing-copy") {
            "xclip" => lines.push("**Missing xclip.** Install `xclip` for X11 clipboard writes. `xsel` handles text only.".into()),
            "wl-copy" => lines.push("**Missing wl-copy.** Install `wl-clipboard` for Wayland clipboard writes.".into()),
            _ => {}
        }
        lines.push("## Integrations".into());
        let can_connect = self.connections && !status.contains_key("monitor-unavailable");
        lines.push(if can_connect {
            "Manage accounts and permissions in **Actions → Manage Connections**."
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
        assert!(markdown.contains(&cast_platform::hotkey::display("ctrl-alt-space", profile)));
        markdown
    }

    #[test]
    fn setup_does_not_imply_opt_in_or_expose_provider_errors() {
        let text = check(
            OsProfile::LinuxWaylandLayerShell,
            false,
            &[
                ("hotkeys", "registered"),
                ("hotkeys-active", "1"),
                ("hotkeys-total", "2"),
                ("failed-hotkeys", "ctrl-alt-space"),
                ("launcher-failed", "true"),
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
        assert!(!text.contains("Paste with"));
    }

    #[test]
    fn launcher_guidance_only_shows_a_fix_when_needed() {
        let normal = check(
            OsProfile::Windows,
            false,
            &[("active-launcher", "ctrl-alt-space")],
        );
        assert_eq!(normal.matches("Ctrl+Alt+Space").count(), 1);
        assert!(!normal.contains("free the shortcut"));
        let conflict = check(
            OsProfile::Windows,
            false,
            &[
                ("active-launcher", "mod-k"),
                ("failed-hotkeys", "ctrl-alt-space, ctrl-p"),
            ],
        );
        assert!(conflict.contains("Use **Win+K**"));
        assert_eq!(conflict.matches("Ctrl+Alt+Space").count(), 1);
        assert!(conflict.contains("Ctrl+P"));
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
        assert!(windows.contains("Ctrl+Alt+K"));
        assert!(windows.contains("repair"));
        assert!(!windows.contains("Allow Unknown Sources"));
    }
}
