//! Typed system operations and pure command plans. Native backends supply I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Term,
    Kill,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessId {
    pub pid: u32,
    pub start: String,
}
#[derive(Debug)]
pub struct Process {
    pub id: ProcessId,
    pub name: String,
    pub cpu: f64,
    pub rss_kib: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SystemAction {
    Lock,
    Sleep,
    SleepDisplay,
    RestartComputer,
    ShutDown,
    LogOut,
    ShowDesktop,
    RestoreWindows,
    HideAllApps,
    UnhideAllApps,
    QuitAllApps,
    ToggleDock,
    ToggleNotifications,
    EmptyTrash,
    DarkMode,
    ToggleHiddenFiles,
    ToggleDesktopIcons,
    EjectDisk(String),
    EjectAllDisks,
    ToggleBluetooth,
    ToggleWifi,
    Confetti,
    Device(Direction, String),
    Volume(u8),
    ToggleMute,
    ToggleMicrophone,
    MediaPlay,
    MediaPause,
    MediaPlayPause,
    MediaNext,
    MediaPrevious,
    Signal(ProcessId, Signal),
}
impl SystemAction {
    pub fn destructive(&self) -> bool {
        matches!(
            self,
            Self::Sleep
                | Self::RestartComputer
                | Self::ShutDown
                | Self::LogOut
                | Self::QuitAllApps
                | Self::EmptyTrash
                | Self::EjectAllDisks
                | Self::Signal(..)
        )
    }
}
pub trait SystemActionsBackend: Send + Sync {
    fn devices(
        &self,
        direction: Direction,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, String>;
    fn processes(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<Process>, String>;
    fn perform(&self, action: &SystemAction, cancelled: &dyn Fn() -> bool) -> Result<(), String>;
    fn disks(&self, _cancelled: &dyn Fn() -> bool) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }
    fn battery_status(&self, _cancelled: &dyn Fn() -> bool) -> Result<String, String> {
        Err("Battery status unavailable".into())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    Mac,
    Gnome,
    Kde,
    Other,
}
pub trait Runner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String>;
}

pub fn check_cancelled(cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if cancelled() {
        Err("Cancelled".into())
    } else {
        Ok(())
    }
}

/// Re-check before every step, including the second half of read/modify/write.
pub struct Guarded<'a>(&'a dyn Runner, &'a dyn Fn() -> bool);
impl<'a> Guarded<'a> {
    pub fn new(r: &'a dyn Runner, cancelled: &'a dyn Fn() -> bool) -> Self {
        Self(r, cancelled)
    }
}
impl Runner for Guarded<'_> {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        check_cancelled(self.1)?;
        self.0.run(program, args)
    }
}

pub fn linux_lock(r: &impl Runner, id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err("Invalid login session".into());
    }
    r.run("loginctl", &["lock-session", id]).map(|_| ())
}
impl Direction {
    fn mac(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
        }
    }
}
pub fn devices(r: &impl Runner, os: Desktop, d: Direction) -> Result<Vec<String>, String> {
    let raw = if os == Desktop::Mac {
        r.run("SwitchAudioSource", &["-a", "-t", d.mac()])?
    } else {
        r.run(
            "pactl",
            &[
                "list",
                "short",
                if d == Direction::Input {
                    "sources"
                } else {
                    "sinks"
                },
            ],
        )?
    };
    let mut names: Vec<_> = raw
        .lines()
        .filter_map(|line| {
            let name = if os == Desktop::Mac {
                line
            } else {
                line.split('\t').nth(1)?
            };
            (!name.trim().is_empty()
                && !name.starts_with('-')
                && !name.chars().any(char::is_control)
                && !(os != Desktop::Mac && d == Direction::Input && name.ends_with(".monitor")))
            .then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}
// Use native application objects rather than interpolating process names into scripts.
// Only regular GUI apps are eligible; exclude Finder and the launcher itself.
const MAC_APPS: &str = r#"
ObjC.import('AppKit')
function run(argv) {
    const apps = $.NSWorkspace.sharedWorkspace.runningApplications
    let failed = false
    for (let i = 0; i < apps.count; i++) {
        const app = apps.objectAtIndex(i)
        if (app.activationPolicy !== 0 || app.processIdentifier === Number(argv[1]) ||
            ObjC.unwrap(app.bundleIdentifier) === 'com.apple.finder' ||
            ObjC.unwrap(app.localizedName) === 'AeroCast') continue
        if (argv[0] === 'hide' && !app.isHidden && !app.hide) failed = true
        if (argv[0] === 'unhide' && app.isHidden && !app.unhide) failed = true
        if (argv[0] === 'quit' && !app.terminate) failed = true
    }
    if (failed) throw Error('Some applications declined the request')
}
"#;

pub fn apply(r: &impl Runner, os: Desktop, action: &SystemAction) -> Result<(), String> {
    use SystemAction::*;
    let script = |s: &str| r.run("/usr/bin/osascript", &["-e", s]);
    const LOCK: &str =
        r#"tell application "System Events" to keystroke "q" using {control down, command down}"#;
    const TOGGLE: &str = r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#;
    let output = match (os, action) {
        (Desktop::Mac, RestartComputer) => script(r#"tell application "System Events" to restart"#),
        (Desktop::Mac, ShutDown) => script(r#"tell application "System Events" to shut down"#),
        (Desktop::Mac, LogOut) => script(r#"tell application "System Events" to log out"#),
        (_, RestartComputer) => r.run("systemctl", &["reboot"]),
        (_, ShutDown) => r.run("systemctl", &["poweroff"]),
        (_, LogOut) => Err("Log Out requires macOS".into()),
        (Desktop::Mac, HideAllApps | UnhideAllApps | QuitAllApps) => {
            let operation = match action {
                HideAllApps => "hide",
                UnhideAllApps => "unhide",
                QuitAllApps => "quit",
                _ => unreachable!(),
            };
            r.run(
                "/usr/bin/osascript",
                &[
                    "-l",
                    "JavaScript",
                    "-e",
                    MAC_APPS,
                    operation,
                    &std::process::id().to_string(),
                ],
            )
        }
        (_, HideAllApps | UnhideAllApps | QuitAllApps) => {
            Err("Application management requires macOS".into())
        }
        (Desktop::Mac, ShowDesktop) => {
            script(r#"tell application "System Events" to key code 103 using command down"#)
        }
        (Desktop::Mac, RestoreWindows) => {
            Err("Use Show Desktop again to restore windows on macOS".into())
        }
        (_, ShowDesktop) => r.run("wmctrl", &["-k", "on"]),
        (_, RestoreWindows) => r.run("wmctrl", &["-k", "off"]),
        (Desktop::Mac, ToggleDock) => script(
            r#"tell application "System Events" to tell dock preferences to set autohide to not autohide"#,
        ),
        (_, ToggleDock) => Err("Dock auto-hide requires macOS".into()),
        (Desktop::Gnome, ToggleNotifications) => {
            let schema = "org.gnome.desktop.notifications";
            let current = r.run("gsettings", &["get", schema, "show-banners"])?;
            let next = match current.trim() {
                "true" => "false",
                "false" => "true",
                _ => return Err("Unknown notification banner state".into()),
            };
            r.run("gsettings", &["set", schema, "show-banners", next])
        }
        (_, ToggleNotifications) => Err("Notification banner control requires GNOME".into()),
        (Desktop::Mac, ToggleMute) => {
            script("set volume output muted (not (output muted of (get volume settings)))")
        }
        (_, ToggleMute) => r.run("pactl", &["set-sink-mute", "@DEFAULT_SINK@", "toggle"]),
        (Desktop::Mac, ToggleMicrophone) => {
            Err("Microphone mute requires PulseAudio or PipeWire".into())
        }
        (_, ToggleMicrophone) => r.run("pactl", &["set-source-mute", "@DEFAULT_SOURCE@", "toggle"]),
        (_, MediaPlay | MediaPause | MediaPlayPause | MediaNext | MediaPrevious) => {
            let mac = os == Desktop::Mac;
            let verb = match action {
                MediaPlay => "play",
                MediaPause => "pause",
                MediaPlayPause if mac => "togglePlayPause",
                MediaPlayPause => "play-pause",
                MediaNext => "next",
                MediaPrevious => "previous",
                _ => unreachable!(),
            };
            r.run(if mac { "nowplaying-cli" } else { "playerctl" }, &[verb])
        }
        (Desktop::Mac, Lock) => script(LOCK),
        (Desktop::Mac, Sleep) => r.run("/usr/bin/pmset", &["sleepnow"]),
        (Desktop::Mac, SleepDisplay) => r.run("/usr/bin/pmset", &["displaysleepnow"]),
        (Desktop::Mac, EmptyTrash) => script(r#"tell application "Finder" to empty trash"#),
        (Desktop::Mac, DarkMode) => script(TOGGLE),
        (Desktop::Mac, ToggleHiddenFiles) => {
            let cur = r
                .run(
                    "/usr/bin/defaults",
                    &["read", "com.apple.finder", "AppleShowAllFiles"],
                )
                .unwrap_or_default();
            let next = if matches!(cur.trim(), "1" | "TRUE" | "true" | "YES") {
                "FALSE"
            } else {
                "TRUE"
            };
            r.run(
                "/usr/bin/defaults",
                &[
                    "write",
                    "com.apple.finder",
                    "AppleShowAllFiles",
                    "-bool",
                    next,
                ],
            )?;
            r.run("/usr/bin/killall", &["Finder"])
        }
        (Desktop::Mac, ToggleDesktopIcons) => {
            let cur = r
                .run(
                    "/usr/bin/defaults",
                    &["read", "com.apple.finder", "CreateDesktop"],
                )
                .unwrap_or_else(|_| "1".into());
            let next = if matches!(cur.trim(), "0" | "FALSE" | "false" | "NO") {
                "TRUE"
            } else {
                "FALSE"
            };
            r.run(
                "/usr/bin/defaults",
                &["write", "com.apple.finder", "CreateDesktop", "-bool", next],
            )?;
            r.run("/usr/bin/killall", &["Finder"])
        }
        (Desktop::Mac, EjectDisk(disk)) => {
            if disk.trim().is_empty() || disk.starts_with('-') || disk.chars().any(char::is_control)
            {
                return Err("Invalid disk name".into());
            }
            r.run("/usr/sbin/diskutil", &["eject", disk])
        }
        (Desktop::Mac, EjectAllDisks) => {
            script(r#"tell application "Finder" to eject (every disk whose ejectable is true)"#)
        }
        (Desktop::Mac, ToggleBluetooth) => {
            let cur = r.run("blueutil", &["--power"]).unwrap_or_default();
            let next = if cur.trim() == "1" { "0" } else { "1" };
            r.run("blueutil", &["--power", next])
        }
        (Desktop::Mac, ToggleWifi) => {
            const TOOL: &str = "/usr/sbin/networksetup";
            let ports = r.run(TOOL, &["-listallhardwareports"])?;
            let mut wifi = ports.split("Hardware Port: ").skip(1).filter_map(|port| {
                let mut lines = port.lines();
                if !matches!(lines.next()?.trim(), "Wi-Fi" | "AirPort") {
                    return None;
                }
                let device = lines.next()?.trim().strip_prefix("Device: ")?.trim();
                let number = device.strip_prefix("en")?;
                (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(device)
            });
            let device = wifi.next().ok_or("No Wi-Fi interface found")?;
            if wifi.next().is_some() {
                return Err("Ambiguous Wi-Fi interface".into());
            }
            let cur = r.run(TOOL, &["-getairportpower", device])?;
            let next = match cur.trim().rsplit_once(": ") {
                Some((_, "On")) => "off",
                Some((_, "Off")) => "on",
                _ => return Err("Unknown Wi-Fi power state".into()),
            };
            r.run(TOOL, &["-setairportpower", device, next])
        }
        (_, Confetti) => Ok(String::new()),
        (_, Lock) => return Err("Lock requires resolved login session".into()),
        (_, Sleep) => r.run("systemctl", &["suspend"]),
        (_, SleepDisplay) => r.run("xset", &["dpms", "force", "off"]).or_else(|_| {
            r.run(
                "busctl",
                &[
                    "--user",
                    "call",
                    "org.gnome.Mutter.DisplayConfig",
                    "/org/gnome/Mutter/DisplayConfig",
                    "org.freedesktop.DBus.Properties",
                    "Set",
                    "ssv",
                    "org.gnome.Mutter.DisplayConfig",
                    "PowerSaveMode",
                    "i",
                    "1",
                ],
            )
        }),
        (_, EmptyTrash) => r.run("gio", &["trash", "--empty"]),
        (Desktop::Gnome, ToggleHiddenFiles) => {
            let schema = "org.gtk.Settings.FileChooser";
            let cur = r
                .run("gsettings", &["get", schema, "show-hidden"])
                .unwrap_or_default();
            let next = if cur.trim() == "true" {
                "false"
            } else {
                "true"
            };
            r.run("gsettings", &["set", schema, "show-hidden", next])
        }
        (_, ToggleHiddenFiles) => Err("Toggle hidden files unavailable on this desktop".into()),
        (Desktop::Gnome, ToggleDesktopIcons) => {
            let schema = "org.gnome.desktop.background";
            let cur = r
                .run("gsettings", &["get", schema, "show-desktop-icons"])
                .unwrap_or_default();
            let next = if cur.trim() == "true" {
                "false"
            } else {
                "true"
            };
            r.run("gsettings", &["set", schema, "show-desktop-icons", next])
        }
        (_, ToggleDesktopIcons) => Err("Toggle desktop icons unavailable on this desktop".into()),
        (_, EjectDisk(disk)) => {
            let name = disk
                .strip_prefix("/dev/")
                .ok_or("Expected a block device")?;
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err("Invalid device name".into());
            }
            r.run("udisksctl", &["unmount", "-b", disk])
        }
        (_, EjectAllDisks) => Err("Specify a removable volume to eject on Linux".into()),
        (_, ToggleBluetooth) => {
            let status = r.run("bluetoothctl", &["show"]).unwrap_or_default();
            let next = if status.contains("Powered: yes") {
                "off"
            } else {
                "on"
            };
            r.run("bluetoothctl", &["power", next])
        }
        (_, ToggleWifi) => {
            let status = r.run("nmcli", &["radio", "wifi"]).unwrap_or_default();
            let next = if status.trim().eq_ignore_ascii_case("enabled") {
                "off"
            } else {
                "on"
            };
            r.run("nmcli", &["radio", "wifi", next])
        }
        (Desktop::Gnome, DarkMode) => {
            let schema = "org.gnome.desktop.interface";
            let old = r.run("gsettings", &["get", schema, "color-scheme"])?;
            let next = match old.trim() {
                "'prefer-dark'" => "prefer-light",
                "'default'" | "'prefer-light'" => "prefer-dark",
                _ => return Err("Unknown GNOME color scheme".into()),
            };
            r.run("gsettings", &["set", schema, "color-scheme", next])
        }
        (Desktop::Kde, DarkMode) => {
            let old = r.run(
                "kreadconfig6",
                &["--group", "General", "--key", "ColorScheme"],
            )?;
            let next = match old.trim() {
                "BreezeDark" => "BreezeLight",
                "" | "Breeze" | "BreezeLight" => "BreezeDark",
                _ => return Err("Custom Plasma color scheme; choose Breeze first".into()),
            };
            r.run("plasma-apply-colorscheme", &[next])
        }
        (Desktop::Other, DarkMode) => return Err("Dark mode unavailable on this desktop".into()),
        (_, Volume(n)) if *n > 100 => return Err("Volume must be 0–100%".into()),
        (Desktop::Mac, Volume(n)) => script(&format!("set volume output volume {n}")),
        (_, Volume(n)) => r.run(
            "pactl",
            &["set-sink-volume", "@DEFAULT_SINK@", &format!("{n}%")],
        ),
        (_, Device(d, name)) => {
            if !devices(r, os, *d)?.contains(name) {
                return Err("Audio device unavailable".into());
            }
            if os == Desktop::Mac {
                r.run("SwitchAudioSource", &["-t", d.mac(), "-s", name])
            } else {
                r.run(
                    "pactl",
                    &[
                        if *d == Direction::Input {
                            "set-default-source"
                        } else {
                            "set-default-sink"
                        },
                        name,
                    ],
                )
            }
        }
        (_, Signal(..)) => return Err("Signal requires a verified native target".into()),
    };
    output.map(|_| ())
}

pub fn safe_pid(pid: u32, own: u32) -> bool {
    (2..=i32::MAX as u32).contains(&pid) && pid != own
}

/// BSD ps in LC_ALL=C, with comm (never argv) last.
pub const PS_FORMAT: &str = "pid=,pcpu=,rss=,lstart=,comm=";
pub fn parse_ps(output: &str) -> Vec<Process> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let cpu: f64 = words.next()?.parse().ok()?;
            let rss_kib = words.next()?.parse().ok()?;
            let fields: Vec<_> = words.by_ref().take(5).collect();
            let name = words.collect::<Vec<_>>().join(" ");
            if !safe_pid(pid, 0)
                || !cpu.is_finite()
                || cpu < 0.
                || fields.len() != 5
                || fields[3].len() != 8
                || fields[4].parse::<u16>().is_err()
                || name.is_empty()
            {
                return None;
            }
            Some(Process {
                id: ProcessId {
                    pid,
                    start: fields.join(" "),
                },
                name,
                cpu,
                rss_kib,
            })
        })
        .collect()
}
pub fn verified_signal(
    id: &ProcessId,
    own: u32,
    signal: Signal,
    read: impl FnOnce(u32) -> Option<ProcessId>,
    send: impl FnOnce(u32, Signal) -> Result<(), String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    check_cancelled(cancelled)?;
    if !safe_pid(id.pid, own) {
        return Err("Protected PID".into());
    }
    if id.start.is_empty() || read(id.pid).as_ref() != Some(id) {
        return Err("Process exited or identity changed".into());
    }
    check_cancelled(cancelled)?;
    send(id.pid, signal)
}

#[cfg(test)]
mod regression {
    use super::*;
    struct Fixture(&'static str);
    impl Runner for Fixture {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
            match (program, args) {
                ("/usr/sbin/networksetup", ["-listallhardwareports"]) => Ok(self.0.into()),
                ("/usr/sbin/networksetup", ["-getairportpower", "en7"]) => {
                    Ok("Wi-Fi Power (en7): On".into())
                }
                ("/usr/sbin/networksetup", ["-setairportpower", "en7", "off"]) => Ok(String::new()),
                ("udisksctl", ["unmount", "-b", "/dev/sdb1"]) => Ok(String::new()),
                _ => panic!("unexpected {program} {args:?}"),
            }
        }
    }
    #[test]
    fn wifi_uses_discovered_interface_only() {
        let ports = "Hardware Port: Ethernet\nDevice: en0\n\nHardware Port: Wi-Fi\nDevice: en7\n";
        apply(&Fixture(ports), Desktop::Mac, &SystemAction::ToggleWifi).unwrap();
        assert!(
            apply(
                &Fixture("Hardware Port: Ethernet\nDevice: en0"),
                Desktop::Mac,
                &SystemAction::ToggleWifi
            )
            .is_err()
        );
    }
    #[test]
    fn unmount_requires_device_not_mountpoint() {
        let eject = |s: &str| {
            apply(
                &Fixture(""),
                Desktop::Other,
                &SystemAction::EjectDisk(s.into()),
            )
        };
        eject("/dev/sdb1").unwrap();
        assert!(eject("/media/USB").is_err());
        assert!(eject("/dev/../etc/passwd").is_err());
    }
}
