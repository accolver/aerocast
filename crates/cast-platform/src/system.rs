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
    EmptyTrash,
    DarkMode,
    Device(Direction, String),
    Volume(u8),
    Signal(ProcessId, Signal),
}
impl SystemAction {
    pub fn destructive(&self) -> bool {
        matches!(self, Self::Sleep | Self::EmptyTrash | Self::Signal(..))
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
pub fn apply(r: &impl Runner, os: Desktop, action: &SystemAction) -> Result<(), String> {
    use SystemAction::*;
    let script = |s: &str| r.run("/usr/bin/osascript", &["-e", s]);
    const LOCK: &str =
        r#"tell application "System Events" to keystroke "q" using {control down, command down}"#;
    const TOGGLE: &str = r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#;
    let output = match (os, action) {
        (Desktop::Mac, Lock) => script(LOCK),
        (Desktop::Mac, Sleep) => r.run("/usr/bin/pmset", &["sleepnow"]),
        (Desktop::Mac, EmptyTrash) => script(r#"tell application "Finder" to empty trash"#),
        (Desktop::Mac, DarkMode) => script(TOGGLE),
        (_, Lock) => return Err("Lock requires resolved login session".into()),
        (_, Sleep) => r.run("systemctl", &["suspend"]),
        (_, EmptyTrash) => r.run("gio", &["trash", "--empty"]),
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
