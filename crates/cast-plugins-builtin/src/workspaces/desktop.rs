use super::*;

const UNAVAILABLE: &str =
    "Desktop control requires Windows, AeroGrid (aerospace CLI) or X11 with wmctrl";

#[cfg(not(unix))]
pub(super) struct Unsupported;
#[cfg(not(unix))]
impl Runner for Unsupported {
    fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
        Err(UNAVAILABLE.into())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Desktop {
    AeroGrid(String),
    X11(u32),
    Windows,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Window {
    id: u64,
    app: String,
    layout: Layout,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Layout {
    Grid(String),
    Rect([i32; 4]),
    Windows {
        rect: [i32; 4],
        minimized: bool,
        maximized: bool,
        // Only a fresh enumeration can authorize manipulating the HWND.
        #[cfg(windows)]
        #[serde(skip)]
        pid: u32,
    },
}

impl Window {
    pub(super) fn application(&self) -> &str {
        match self.layout {
            Layout::Grid(_) | Layout::Windows { .. } => &self.app,
            Layout::Rect(_) => {
                let app = self.app.as_str();
                if app.len() % 2 == 1 {
                    let mid = app.len() / 2;
                    if app.as_bytes()[mid] == b'.'
                        && app[..mid].eq_ignore_ascii_case(&app[mid + 1..])
                    {
                        return &app[mid + 1..];
                    }
                }
                app.split_once('.').map_or(app, |(_, class)| class)
            }
        }
    }
}

impl Desktop {
    pub(super) fn validate(&self, windows: &[Window]) -> Result<(), String> {
        if let Self::AeroGrid(name) = self
            && (!valid_name(name) || matches!(name.as_str(), "prev" | "next"))
        {
            return Err("Unsupported AeroGrid workspace name".into());
        }
        for w in windows {
            if w.app.is_empty()
                || w.app.len() > 256
                || w.app.chars().any(char::is_control)
                || w.app.to_lowercase().contains("aerocast")
            {
                return Err(INVALID.into());
            }
            match (self, &w.layout) {
                (Self::AeroGrid(_), Layout::Grid(mode)) if grid_mode(mode) => (),
                (Self::X11(_), Layout::Rect(rect))
                    if (1..=u32::MAX as u64).contains(&w.id) && valid_rect(*rect) => {}
                (Self::Windows, Layout::Windows { rect, .. })
                    if w.id != 0
                        && w.app.len() == 64
                        && w.app.bytes().all(|c| c.is_ascii_hexdigit())
                        && valid_rect(*rect) => {}
                _ => return Err(INVALID.into()),
            }
        }
        Ok(())
    }
}

fn grid_mode(value: &str) -> bool {
    matches!(
        value,
        "floating" | "h_tiles" | "v_tiles" | "h_accordion" | "v_accordion"
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct GridSpace {
    workspace: String,
    workspace_is_focused: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct GridWindow {
    workspace: String,
    window_id: u64,
    app_bundle_id: String,
    window_layout: String,
}

fn strip_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(i) => Some((&s[..i], &s[i..])),
        None => Some((s, "")),
    }
}

fn split_x11_geometry(line: &str) -> Option<(u32, u32, [i32; 4], &str)> {
    let (id_str, rest) = strip_token(line)?;
    let id = u32::from_str_radix(id_str.strip_prefix("0x")?, 16).ok()?;
    let (desk_str, mut rest) = strip_token(rest)?;
    let desktop = desk_str.parse::<u32>().ok()?;
    let mut rect = [0; 4];
    for field in &mut rect {
        let (tok, next) = strip_token(rest)?;
        *field = tok.parse().ok()?;
        rest = next;
    }
    Some((id, desktop, rect, rest.trim_start()))
}

fn split_at_known_host<'a>(
    rest: &'a str,
    hosts: &[&str],
    min_class_len: usize,
) -> Option<&'a str> {
    let bytes = rest.as_bytes();
    let mut idx = 0;
    let mut seen_first = false;
    while idx < bytes.len() {
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        let start = idx;
        while idx < bytes.len() && !bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if start == idx {
            break;
        }
        let tok = &rest[start..idx];
        if seen_first && (tok == "N/A" || hosts.contains(&tok)) {
            let class = rest[..start].trim_end();
            if class.len() >= min_class_len && !class.is_empty() {
                return Some(class);
            }
        }
        seen_first = true;
    }
    None
}

fn valid_rect([x, y, width, height]: [i32; 4]) -> bool {
    (-65536..=65536).contains(&x)
        && (-65536..=65536).contains(&y)
        && (1..=65536).contains(&width)
        && (1..=65536).contains(&height)
}

fn x11_window(
    line: &str,
    desktop: u32,
    known_hosts: &[&str],
    local_host: Option<&str>,
) -> Option<Window> {
    let (id, line_desktop, rect, rest) = split_x11_geometry(line)?;
    if id == 0 || line_desktop != desktop || !valid_rect(rect) || rest.is_empty() {
        return None;
    }
    let app = if rest == "N/A"
        || rest
            .strip_prefix("N/A")
            .is_some_and(|s| s.starts_with(char::is_whitespace))
    {
        return None;
    } else if rest.as_bytes().get(19..=20) == Some(b"  ") {
        rest[..20].trim_end()
    } else if let Some(class) = split_at_known_host(rest, known_hosts, 1) {
        class
    } else if let Some(host) = local_host
        && let Some(class) = split_at_known_host(rest, &[host], 20)
    {
        class
    } else {
        strip_token(rest)?.0
    };
    if !app.contains('.')
        || app.is_empty()
        || app.len() > 256
        || app.chars().any(char::is_control)
    {
        return None;
    }
    Some(Window {
        id: id.into(),
        app: app.into(),
        layout: Layout::Rect(rect),
    })
}

fn x11_windows(output: &str, desktop: u32, local_host: Option<&str>) -> Vec<Window> {
    let mut hosts = Vec::new();
    for line in output.lines() {
        let Some((_, _, _, rest)) = split_x11_geometry(line) else {
            continue;
        };
        let after_class = if rest == "N/A"
            || rest
                .strip_prefix("N/A")
                .is_some_and(|s| s.starts_with(char::is_whitespace))
        {
            Some(rest[3..].trim_start())
        } else if rest.as_bytes().get(19..=20) == Some(b"  ") {
            Some(rest[21..].trim_start())
        } else {
            None
        };
        if let Some(after) = after_class
            && let Some((host, _)) = strip_token(after)
            && host != "N/A"
            && !hosts.contains(&host)
        {
            hosts.push(host);
        }
    }
    output
        .lines()
        .filter_map(|line| x11_window(line, desktop, &hosts, local_host))
        .collect()
}

fn local_hostname() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

impl Workspaces {
    // The sibling's Unix CLI handles peer validation, socket discovery and session.token.
    fn grid_cmd(&self, runner: &dyn Runner, args: &[&str]) -> Result<String, String> {
        if self.grid.enabled == "off" || self.backend.profile() == OsProfile::Windows {
            return Err(UNAVAILABLE.into());
        }
        let client = self
            .client
            .as_deref()
            .and_then(|path| path.to_str())
            .ok_or("Install the AeroGrid aerospace client")?;
        if let Some(socket) = &self.grid.socket_path {
            let socket = expand_tilde(socket);
            if !socket.is_absolute() {
                return Err("Expected an absolute AeroGrid socket path".into());
            }
            let env = format!("AEROSPACE_SOCKET={}", socket.display());
            let mut argv = vec![env.as_str(), client];
            argv.extend_from_slice(args);
            runner.run("/usr/bin/env", &argv)
        } else {
            runner.run(client, args)
        }
    }

    fn focused(&self, runner: &dyn Runner) -> Result<Desktop, String> {
        #[cfg(windows)]
        if self.backend.profile() == OsProfile::Windows {
            return Ok(Desktop::Windows);
        }
        let json = self.grid_cmd(
            runner,
            &[
                "list-workspaces",
                "--all",
                "--format",
                "%{workspace} %{workspace-is-focused}",
                "--json",
            ],
        )?;
        let spaces: Vec<GridSpace> =
            serde_json::from_str(&json).map_err(|_| "Invalid AeroGrid workspace list")?;
        spaces
            .into_iter()
            .find(|s| s.workspace_is_focused)
            .map(|s| Desktop::AeroGrid(s.workspace))
            .ok_or_else(|| "No focused AeroGrid workspace".into())
    }

    fn x11_desktops(&self, runner: &dyn Runner) -> Result<Vec<(u32, bool)>, String> {
        if self.backend.profile() != OsProfile::LinuxX11 {
            return Err(UNAVAILABLE.into());
        }
        Ok(runner
            .run("wmctrl", &["-u", "-d"])?
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                Some((fields.next()?.parse().ok()?, fields.next()? == "*"))
            })
            .collect())
    }

    pub(super) fn capture(
        &self,
        runner: &dyn Runner,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Desktop, Vec<Window>), String> {
        let desktop = match self.focused(runner) {
            Ok(d) => d,
            Err(_)
                if self.backend.profile() == OsProfile::LinuxX11
                    && self.grid.enabled != "always" =>
            {
                let (index, _) = self
                    .x11_desktops(runner)?
                    .into_iter()
                    .find(|(_, active)| *active)
                    .ok_or("No active X11 desktop")?;
                Desktop::X11(index)
            }
            Err(e) if self.grid.enabled == "always" => return Err(e),
            Err(_) => return Err(UNAVAILABLE.into()),
        };
        let mut windows = self.windows(runner, &desktop, cancelled)?;
        windows.truncate(32);
        Ok((desktop, windows))
    }

    pub(super) fn windows(
        &self,
        runner: &dyn Runner,
        desktop: &Desktop,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<Window>, String> {
        let mut windows: Vec<Window> = match desktop {
            Desktop::AeroGrid(name) => {
                let json = self.grid_cmd(
                    runner,
                    &[
                        "list-windows",
                        "--all",
                        "--format",
                        "%{workspace} %{window-id} %{app-bundle-id} %{window-layout}",
                        "--json",
                    ],
                )?;
                let rows: Vec<GridWindow> =
                    serde_json::from_str(&json).map_err(|_| "Invalid AeroGrid window list")?;
                rows.into_iter()
                    .filter(|w| &w.workspace == name && grid_mode(&w.window_layout))
                    .map(|w| Window {
                        id: w.window_id,
                        app: w.app_bundle_id,
                        layout: Layout::Grid(w.window_layout),
                    })
                    .collect()
            }
            Desktop::X11(index) if self.backend.profile() == OsProfile::LinuxX11 => {
                let output = runner.run("wmctrl", &["-u", "-l", "-x", "-G"])?;
                x11_windows(&output, *index, local_hostname().as_deref())
            }
            Desktop::X11(_) => return Err(UNAVAILABLE.into()),
            #[cfg(windows)]
            Desktop::Windows if self.backend.profile() == OsProfile::Windows => {
                cast_backend_windows::desktop::list(false, _cancelled)?
                    .into_iter()
                    .filter_map(|w| {
                        let placement = w.placement?;
                        valid_rect(placement.rect).then(|| Window {
                            id: w.id,
                            app: image_id(
                                w.package.as_deref().unwrap_or(&w.image.to_string_lossy()),
                            ),
                            layout: Layout::Windows {
                                rect: placement.rect,
                                minimized: placement.minimized,
                                maximized: placement.maximized,
                                pid: w.pid,
                            },
                        })
                    })
                    .collect()
            }
            Desktop::Windows => return Err("This layout requires Windows".into()),
        };
        windows.retain(|w| {
            !w.app.is_empty()
                && w.app.len() <= 256
                && !w.app.chars().any(char::is_control)
                && !w.app.to_lowercase().contains("aerocast")
        });
        Ok(windows)
    }

    pub(super) fn switch(&self, runner: &dyn Runner, desktop: &Desktop) -> Result<(), String> {
        desktop.validate(&[])?;
        match desktop {
            Desktop::AeroGrid(name) => {
                self.grid_cmd(runner, &["workspace", "--", name])?;
            }
            Desktop::X11(index) => {
                if !self.x11_desktops(runner)?.iter().any(|(n, _)| n == index) {
                    return Err("X11 desktop no longer exists".into());
                }
                runner.run("wmctrl", &["-s", &index.to_string()])?;
            }
            Desktop::Windows => return Err("Switch virtual desktops in Windows Task View".into()),
        }
        Ok(())
    }

    pub(super) fn place(
        &self,
        runner: &dyn Runner,
        saved: &Window,
        current: &Window,
    ) -> Result<(), String> {
        match (&saved.layout, &current.layout) {
            (Layout::Grid(mode), Layout::Grid(now)) => {
                let id = current.id.to_string();
                if now == "floating" && mode != "floating" {
                    self.grid_cmd(runner, &["layout", "--window-id", &id, "tiling"])?;
                }
                self.grid_cmd(runner, &["layout", "--window-id", &id, mode])?;
            }
            (Layout::Rect([x, y, width, height]), Layout::Rect(_)) => {
                runner.run(
                    "wmctrl",
                    &[
                        "-i",
                        "-r",
                        &format!("0x{:x}", current.id),
                        "-e",
                        &format!("0,{x},{y},{width},{height}"),
                    ],
                )?;
            }
            #[cfg(windows)]
            (
                Layout::Windows {
                    rect,
                    minimized,
                    maximized,
                    ..
                },
                Layout::Windows { pid, .. },
            ) => cast_backend_windows::desktop::place(
                current.id,
                *pid,
                cast_backend_windows::desktop::Placement {
                    rect: *rect,
                    minimized: *minimized,
                    maximized: *maximized,
                },
            )?,
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }
}

#[cfg(windows)]
fn image_id(identity: &str) -> String {
    // Never save process paths or use data from a snapshot as a command.
    blake3::hash(identity.to_lowercase().as_bytes()).to_string()
}

#[cfg(windows)]
pub(super) fn shortcut_id(app: &InstalledApp) -> Option<String> {
    if app.path.as_os_str().is_empty() && app.app_id.starts_with("uwp/") {
        return Some(image_id(&app.app_id));
    }
    cast_backend_windows::desktop::shortcut_image(&app.path)
        .map(|path| image_id(&path.to_string_lossy()))
}

// EnumWindows is in z-order, but `matches` reserves surviving HWNDs before
// replacements. Recover capture order when choosing which window to activate.
pub(super) fn focus_target<'a>(
    saved: &[Window],
    pairs: &[(&Window, &'a Window)],
) -> Option<&'a Window> {
    saved.iter().find_map(|window| {
        if !matches!(
            window.layout,
            Layout::Windows {
                minimized: false,
                ..
            }
        ) {
            return None;
        }
        pairs
            .iter()
            .find(|(w, _)| std::ptr::eq(*w, window))
            .map(|(_, live)| *live)
    })
}

pub(super) fn focus(window: &Window) -> Result<(), String> {
    #[cfg(windows)]
    if let Layout::Windows { pid, .. } = window.layout {
        return cast_backend_windows::desktop::focus(window.id, pid);
    }
    #[cfg(not(windows))]
    let _ = window;
    Err("This layout requires Windows".into())
}

// Reserve surviving IDs before assigning replacement windows from the same app.
pub(super) fn matches<'a>(
    saved: &'a [Window],
    live: &'a [Window],
) -> Vec<(&'a Window, &'a Window)> {
    let mut remaining: Vec<_> = live.iter().collect();
    let mut pairs = vec![];
    let mut unmatched = vec![];
    for w in saved {
        if let Some(i) = remaining
            .iter()
            .position(|v| v.app == w.app && v.id == w.id)
        {
            pairs.push((w, remaining.remove(i)));
        } else {
            unmatched.push(w);
        }
    }
    for w in unmatched {
        if let Some(i) = remaining.iter().position(|v| v.app == w.app) {
            pairs.push((w, remaining.remove(i)));
        }
    }
    pairs
}
