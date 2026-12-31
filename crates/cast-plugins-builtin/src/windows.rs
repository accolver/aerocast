//! Window titles live only in the pushed search view, never in the root catalog.
use super::*;
use cast_platform::{OsProfile, system::Runner};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(unix)]
use super::system_runner as native;
#[cfg(not(unix))]
mod native {
    pub struct Native<'a>(pub &'a dyn Fn() -> bool);
    impl super::Runner for Native<'_> {
        fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
            cast_platform::system::check_cancelled(self.0)?;
            Err(super::UNSUPPORTED.into())
        }
    }
}

const ID: &str = "builtin.windows";
const TITLE: &str = "Search Windows";
const UNSUPPORTED: &str = "Window search requires Windows, macOS, X11, Sway or Hyprland";
const STALE: &str = "Window unavailable. Refresh the window list and try again.";
const CACHE_TTL: Duration = Duration::from_millis(1500);

pub(super) fn plugin(
    _config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    Box::new(Windows::new(match backend.profile() {
        OsProfile::Macos => Desktop::Mac,
        OsProfile::LinuxX11 => Desktop::X11,
        #[cfg(windows)]
        OsProfile::Windows => Desktop::Windows,
        OsProfile::LinuxWaylandLayerShell if std::env::var_os("SWAYSOCK").is_some() => {
            Desktop::Sway
        }
        OsProfile::LinuxWaylandLayerShell
            if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() =>
        {
            Desktop::Hypr
        }
        _ => Desktop::Unsupported,
    }))
}

struct Windows {
    desktop: Desktop,
    cache: Mutex<Option<(Instant, Vec<Window>)>>,
}

impl Windows {
    fn new(desktop: Desktop) -> Self {
        Self {
            desktop,
            cache: Mutex::new(None),
        }
    }

    fn invalidate(&self) {
        if let Ok(mut guard) = self.cache.lock() {
            *guard = None;
        }
    }

    fn search_with(
        &self,
        runner: &dyn Runner,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if query.trim().is_empty() {
            self.invalidate();
        } else if let Ok(guard) = self.cache.lock()
            && let Some((at, windows)) = guard.as_ref()
            && at.elapsed() < CACHE_TTL
        {
            return Ok(filter_windows(windows, query, limit));
        }
        let windows = self.desktop.list(runner, cancelled)?;
        let rows = filter_windows(&windows, query, limit);
        if let Ok(mut guard) = self.cache.lock() {
            *guard = Some((Instant::now(), windows));
        }
        Ok(rows)
    }
}

#[derive(Clone, Copy)]
enum Desktop {
    #[cfg(windows)]
    Windows,
    Mac,
    X11,
    Sway,
    Hypr,
    Unsupported,
}

fn action(id: &str, title: &str) -> ActionNode {
    ActionNode {
        id: ActionId(id.into()),
        title: title.into(),
        shortcut: Some("Enter".into()),
        destructive: false,
        section: None,
    }
}

fn command() -> CatalogEntry {
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, "search"),
        title: TITLE.into(),
        subtitle: Some("Focus an open window by title or app".into()),
        keywords: vec!["switch".into(), "focus".into(), "open windows".into()],
        category: "Command".into(),
        priority: 10,
        icon: IconSpec::Symbol("window".into()),
        actions: vec![action("search", TITLE)],
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for Windows {
    fn manifest(&self) -> PluginManifest {
        builtin_manifest(
            ID,
            TITLE,
            "Find and focus open windows",
            vec![CommandContribution {
                id: "search".into(),
                title: TITLE.into(),
                subtitle: None,
                mode: CommandMode::View,
                keywords: command().keywords,
                prefix: None,
                interval_secs: None,
                arguments: vec![],
                preferences: vec![],
            }],
        )
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        vec![command()]
    }

    fn search_on_empty(&self) -> bool {
        true
    }

    fn clear_session(&self) {
        self.invalidate();
    }

    fn search_placeholder(&self, key: &StableCommandKey, action: &str) -> Option<&'static str> {
        (key.as_str() == "builtin.windows:search" && action == "search")
            .then_some("Search windows by title or app…")
    }

    fn search(
        &self,
        query: &str,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<CatalogEntry>, String> {
        if limit == 0 || cancelled() {
            return Ok(vec![]);
        }
        if query.len() > cast_platform::MAX_SEARCH_QUERY_BYTES
            || query.chars().any(char::is_control)
        {
            return Err("Enter a shorter title or app name without control characters".into());
        }
        self.search_with(&native::Native(cancelled), query, limit, cancelled)
    }

    fn execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        text: Option<&str>,
    ) -> PluginActionOutcome {
        self.execute_cancellable(key, action, payload, text, &|| false)
    }

    fn execute_cancellable(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
        _: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        if cancelled() {
            return PluginActionOutcome::Error("Cancelled".into());
        }
        if payload.is_empty()
            && let Some(placeholder) = self.search_placeholder(key, action)
        {
            return PluginActionOutcome::PushSearch {
                placeholder: placeholder.into(),
            };
        }
        if key.as_str() != "builtin.windows:search" || action != "focus" {
            return PluginActionOutcome::Error("Unknown window action".into());
        }
        let Some(id) = payload.get("window") else {
            return PluginActionOutcome::Error(STALE.into());
        };
        self.invalidate();
        match self.desktop.focus(&native::Native(cancelled), id) {
            Ok(()) => PluginActionOutcome::Done {
                hide_overlay: true,
                hud: None,
                toast: None,
            },
            Err(error) => PluginActionOutcome::Error(error),
        }
    }
}

#[derive(Clone)]
struct Window {
    id: String,
    app: String,
    title: String,
}

#[cfg(any(windows, test))]
fn windows_target(id: &str) -> Result<(u64, u32), String> {
    let (handle, pid) = id.split_once(':').ok_or(STALE)?;
    let handle = handle
        .parse::<u64>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or(STALE)?;
    let pid = pid.parse::<u32>().ok().filter(|n| *n != 0).ok_or(STALE)?;
    Ok((handle, pid))
}

fn json(output: &str) -> Result<Value, String> {
    serde_json::from_str(output).map_err(|_| "Invalid response from window manager".into())
}

fn hex_id(id: &str) -> Option<u64> {
    let digits = id.strip_prefix("0x")?;
    if digits.len() > 16 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok().filter(|n| *n != 0)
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

fn x11_class(wm_class: &str) -> &str {
    let wm_class = wm_class.trim();
    if wm_class.is_empty() || wm_class.eq_ignore_ascii_case("N/A") {
        return "";
    }
    // Reverse-DNS WM_CLASS often repeats `<id>.<id>` (e.g. `org.gnome.Terminal.org.gnome.Terminal`).
    if wm_class.len() % 2 == 1 {
        let mid = wm_class.len() / 2;
        if wm_class.as_bytes()[mid] == b'.'
            && wm_class[..mid].eq_ignore_ascii_case(&wm_class[mid + 1..])
        {
            return &wm_class[mid + 1..];
        }
    }
    match wm_class.split_once('.') {
        Some((_, class)) if !class.trim().is_empty() => class.trim(),
        Some((res, _)) => res.trim(),
        None => wm_class,
    }
}

fn split_x11_prefix(line: &str) -> Option<(&str, &str)> {
    let (id, after_id) = strip_token(line)?;
    u32::try_from(hex_id(id)?).ok()?;
    let (desktop, after_desktop) = strip_token(after_id)?;
    desktop.parse::<i32>().ok()?;
    Some((id, after_desktop.trim_start()))
}

fn split_at_known_host<'a>(
    rest: &'a str,
    hosts: &[&str],
    min_class_len: usize,
) -> Option<(&'a str, &'a str)> {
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
                return Some((class, &rest[start..]));
            }
        }
        seen_first = true;
    }
    None
}

fn parse_x11_line(
    line: &str,
    known_hosts: &[&str],
    local_host: Option<&str>,
) -> Option<Window> {
    let (id, rest) = split_x11_prefix(line)?;
    if rest.is_empty() {
        return None;
    }
    let (wm_class, after_class) = if rest == "N/A"
        || rest
            .strip_prefix("N/A")
            .is_some_and(|s| s.starts_with(char::is_whitespace))
    {
        ("N/A", rest[3..].trim_start())
    } else if rest.as_bytes().get(19..=20) == Some(b"  ") {
        (rest[..20].trim_end(), rest[21..].trim_start())
    } else if let Some(pair) = split_at_known_host(rest, known_hosts, 1) {
        pair
    } else if let Some(host) = local_host
        && let Some(pair) = split_at_known_host(rest, &[host], 20)
    {
        pair
    } else {
        let (class, after) = strip_token(rest)?;
        (class, after.trim_start())
    };
    let (_host, after_host) = strip_token(after_class)?;
    Some(Window {
        id: id.into(),
        app: x11_class(wm_class).into(),
        title: after_host.split_whitespace().collect::<Vec<_>>().join(" "),
    })
}

fn parse_x11_with_host(output: &str, local_host: Option<&str>) -> Vec<Window> {
    let mut hosts = Vec::new();
    for line in output.lines() {
        let Some((_, rest)) = split_x11_prefix(line) else {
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
        .filter_map(|line| parse_x11_line(line, &hosts, local_host))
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

fn sway(node: &Value, windows: &mut Vec<Window>) {
    if let Some(id) = node["id"].as_u64().filter(|id| *id > 0)
        && (node["app_id"].is_string() || node["window"].is_number() || node["pid"].is_number())
    {
        windows.push(Window {
            id: id.to_string(),
            app: node["app_id"]
                .as_str()
                .or_else(|| node["window_properties"]["class"].as_str())
                .unwrap_or_default()
                .into(),
            title: node["name"].as_str().unwrap_or_default().into(),
        });
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node[key].as_array() {
            for child in children {
                sway(child, windows);
            }
        }
    }
}

fn filter_windows(windows: &[Window], query: &str, limit: usize) -> Vec<CatalogEntry> {
    let query = query.to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    windows
        .iter()
        .filter_map(|w| {
            let title = w.title.split_whitespace().collect::<Vec<_>>().join(" ");
            let app = w.app.trim();
            if app.is_empty() && title.is_empty() {
                return None;
            }
            let text = format!("{app} {title}").to_lowercase();
            if !terms.iter().all(|t| text.contains(t)) {
                return None;
            }
            Some(CatalogEntry {
                title: if title.is_empty() {
                    "Untitled Window".into()
                } else {
                    title
                },
                subtitle: (!app.is_empty()).then(|| app.into()),
                actions: vec![action("focus", "Focus Window")],
                payload: BTreeMap::from([("window".into(), w.id.clone())]),
                ..command()
            })
        })
        .take(limit)
        .collect()
}

impl Desktop {
    fn list(
        self,
        runner: &dyn Runner,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<Window>, String> {
        Ok(match self {
            Self::Unsupported => return Err(UNSUPPORTED.into()),
            #[cfg(windows)]
            Self::Windows => cast_backend_windows::desktop::list(true, _cancelled)?
                .into_iter()
                .map(|w| Window {
                    id: format!("{}:{}", w.id, w.pid),
                    app: w
                        .image
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    title: w.title,
                })
                .collect(),
            Self::X11 => parse_x11_with_host(
                &runner.run("wmctrl", &["-u", "-l", "-x"])?,
                local_hostname().as_deref(),
            ),
            Self::Sway => {
                let tree = json(&runner.run("swaymsg", &["-r", "-t", "get_tree"])?)?;
                let mut windows = vec![];
                sway(&tree, &mut windows);
                windows
            }
            Self::Mac | Self::Hypr => {
                let output = match self {
                    Self::Mac => runner
                        .run("/usr/bin/osascript", &["-l", "JavaScript", "-e", MAC])
                        .map_err(|e| {
                            format!(
                                "{e}. Check Accessibility and Automation access to System Events."
                            )
                        })?,
                    _ => runner.run("hyprctl", &["-j", "clients"])?,
                };
                json(&output)?
                    .as_array()
                    .ok_or("Expected a window list")?
                    .iter()
                    .filter_map(|w| {
                        let id = w["address"].as_str()?;
                        if matches!(self, Self::Hypr)
                            && (hex_id(id).is_none() || w["mapped"] == false)
                        {
                            return None;
                        }
                        Some(Window {
                            id: id.into(),
                            app: w["class"].as_str().unwrap_or_default().into(),
                            title: w["title"].as_str().unwrap_or_default().into(),
                        })
                    })
                    .collect()
            }
        })
    }

    #[cfg(test)]
    fn rows(
        self,
        runner: &dyn Runner,
        query: &str,
        limit: usize,
    ) -> Result<Vec<CatalogEntry>, String> {
        let windows = self.list(runner, &|| false)?;
        Ok(filter_windows(&windows, query, limit))
    }

    fn focus(self, runner: &dyn Runner, id: &str) -> Result<(), String> {
        match self {
            Self::Unsupported => return Err(UNSUPPORTED.into()),
            #[cfg(windows)]
            Self::Windows => {
                let (handle, pid) = windows_target(id)?;
                cast_backend_windows::desktop::focus(handle, pid)?;
            }
            Self::X11 => {
                let xid = u32::try_from(hex_id(id).ok_or(STALE)?).map_err(|_| STALE)?;
                runner.run("wmctrl", &["-i", "-a", &format!("0x{xid:x}")])?;
            }
            Self::Sway => {
                let con = id.parse::<u64>().ok().filter(|n| *n > 0).ok_or(STALE)?;
                let out = runner.run("swaymsg", &["-r", &format!("[con_id={con}] focus")])?;
                if json(&out)?[0]["success"] != true {
                    return Err(STALE.into());
                }
            }
            Self::Hypr => {
                hex_id(id).ok_or(STALE)?;
                if runner
                    .run(
                        "hyprctl",
                        &["dispatch", "focuswindow", &format!("address:{id}")],
                    )?
                    .trim()
                    != "ok"
                {
                    return Err(STALE.into());
                }
            }
            Self::Mac => {
                if id.split(':').count() != 3 || !id.split(':').all(|s| s.parse::<u32>().is_ok()) {
                    return Err(STALE.into());
                }
                let out = runner.run("/usr/bin/osascript", &["-l", "JavaScript", "-e", MAC, id])?;
                if out.trim() != "ok" {
                    return Err(STALE.into());
                }
            }
        }
        Ok(())
    }
}

// System Events addresses windows by position. Guard against a reordered list
// without exposing window titles in the osascript argument vector.
const MAC: &str = r#"
function run(argv) {
    const se = Application('System Events');
    function key(pid, index, title) {
        let hash = 0;
        for (let i = 0; i < title.length; i++)
            hash = (hash * 31 + title.charCodeAt(i)) >>> 0;
        return [pid, index, hash].join(':');
    }
    if (argv.length) {
        try {
            const [pid, index] = argv[0].split(':').map(Number);
            const process = se.applicationProcesses.whose({unixId: pid})()[0];
            if (!process) return 'stale';
            const win = process.windows[index];
            if (!win.exists() || key(pid, index, win.name() || '') !== argv[0]) return 'stale';
            const minimized = win.attributes.byName('AXMinimized');
            if (minimized.exists() && minimized.value()) minimized.value = false;
            const raise = win.actions.byName('AXRaise');
            if (raise.exists()) raise.perform();
            process.frontmost = true;
            return 'ok';
        } catch (e) {
            if (e && (e.errorNumber === -600 || e.errorNumber === -1719 || e.errorNumber === -1728)) return 'stale';
            throw e;
        }
    }
    const rows = [];
    se.applicationProcesses.whose({backgroundOnly: false})().forEach(function (p) {
        try {
            const pid = p.unixId(), app = p.name();
            p.windows.name().forEach(function (name, index) {
                const title = name || '';
                rows.push({address: key(pid, index, title), class: app, title: title});
            });
        } catch (e) {
            // Ignore per-process AX/AppleEvent errors; permission errors fail enumeration above.
        }
    });
    return JSON.stringify(rows);
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixture(&'static str, &'static [&'static str], &'static str);
    impl Runner for Fixture {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
            assert_eq!(program, self.0);
            assert_eq!(args, self.1);
            Ok(self.2.into())
        }
    }

    #[test]
    fn opens_empty_search_without_native_io() {
        let plugin = Windows::new(Desktop::Unsupported);
        let root = plugin.root_items().pop().unwrap();
        assert!(plugin.search_on_empty());
        assert!(matches!(
            plugin.execute(&root.stable_key, "search", &root.payload, None),
            PluginActionOutcome::PushSearch { .. }
        ));
        assert!(plugin.search("", 10, &|| true).unwrap().is_empty());
        assert_eq!(plugin.search("", 10, &|| false).unwrap_err(), UNSUPPORTED);
    }

    #[test]
    fn x11_handles_spaces_reverse_dns_and_na_without_shifting_host() {
        let output = concat!(
            "0x00000001  0 test.Editor          myhost Notes\n",
            "0x00000002  0 code.Visual Studio Code myhost main.rs - aerocast\n",
            "0x00000003  0 my app.My App        myhost Hello World\n",
            "0x00000004  0 org.gnome.Terminal.org.gnome.Terminal myhost bash\n",
            "0x00000005  0 N/A                  myhost Bare Title\n",
            "0x00000006  0 N/A                  myhost\n",
        );
        let list = Fixture("wmctrl", &["-u", "-l", "-x"], output);
        let rows = Desktop::X11.rows(&list, "", 10).unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].title, "Notes");
        assert_eq!(rows[0].subtitle.as_deref(), Some("Editor"));
        assert_eq!(rows[1].title, "main.rs - aerocast");
        assert_eq!(rows[1].subtitle.as_deref(), Some("Visual Studio Code"));
        assert_eq!(rows[2].title, "Hello World");
        assert_eq!(rows[2].subtitle.as_deref(), Some("My App"));
        assert_eq!(rows[3].title, "bash");
        assert_eq!(rows[3].subtitle.as_deref(), Some("org.gnome.Terminal"));
        assert_eq!(rows[4].title, "Bare Title");
        assert_eq!(rows[4].subtitle, None);
    }

    #[test]
    fn ttl_cache_reuses_list_for_typing_and_invalidates_on_empty_or_clear() {
        struct Counting(AtomicUsize);
        impl Runner for Counting {
            fn run(&self, _: &str, _: &[&str]) -> Result<String, String> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok("0x0001 0 test.Editor host Notes\n0x0002 0 test.Browser host Docs".into())
            }
        }
        let plugin = Windows::new(Desktop::X11);
        let runner = Counting(AtomicUsize::new(0));
        let search = |query| plugin.search_with(&runner, query, 10, &|| false).unwrap();
        assert_eq!(search("").len(), 2);
        assert_eq!(runner.0.load(Ordering::SeqCst), 1);
        assert_eq!(search("ed").len(), 1);
        assert_eq!(search("doc").len(), 1);
        assert_eq!(runner.0.load(Ordering::SeqCst), 1);
        plugin.clear_session();
        assert_eq!(search("doc").len(), 1);
        assert_eq!(runner.0.load(Ordering::SeqCst), 2);
        assert_eq!(search("").len(), 2);
        assert_eq!(runner.0.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn x11_matches_across_title_and_class_before_limiting() {
        let list = Fixture(
            "wmctrl",
            &["-u", "-l", "-x"],
            "invalid\n0x0001 0 test.Editor host Notes\n0x0002 -1 test.Editor host Café file\n0x0003 1 test.Editor host Café file",
        );
        let rows = Desktop::X11.rows(&list, "CAFÉ edi", 2).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "Café file");
        assert_eq!(rows[0].subtitle.as_deref(), Some("Editor"));
        assert_ne!(rows[0].payload, rows[1].payload);
        assert_eq!(Desktop::X11.rows(&list, "café", 1).unwrap().len(), 1);
        Desktop::X11
            .focus(
                &Fixture("wmctrl", &["-i", "-a", "0x3"], ""),
                &rows[1].payload["window"],
            )
            .unwrap();
    }

    #[test]
    fn wayland_targets_floating_windows_and_mapped_clients() {
        let tree = Fixture(
            "swaymsg",
            &["-r", "-t", "get_tree"],
            r#"{"nodes":[{"floating_nodes":[{"id":7,"window":1,"window_properties":{"class":"Terminal"},"name":"shell"}]}]}"#,
        );
        let rows = Desktop::Sway.rows(&tree, "terminal", 10).unwrap();
        Desktop::Sway
            .focus(
                &Fixture(
                    "swaymsg",
                    &["-r", "[con_id=7] focus"],
                    r#"[{"success":true}]"#,
                ),
                &rows[0].payload["window"],
            )
            .unwrap();
        let clients = Fixture(
            "hyprctl",
            &["-j", "clients"],
            r#"[{"address":"0x10","mapped":false,"title":"closed"},{"address":"0xab","class":"Browser","title":"Doc"}]"#,
        );
        let rows = Desktop::Hypr.rows(&clients, "", 10).unwrap();
        assert_eq!(rows.len(), 1);
        Desktop::Hypr
            .focus(
                &Fixture(
                    "hyprctl",
                    &["dispatch", "focuswindow", "address:0xab"],
                    "ok\n",
                ),
                &rows[0].payload["window"],
            )
            .unwrap();
    }

    #[test]
    fn mac_focus_passes_only_the_window_reference_and_rejects_stale_results() {
        let list = Fixture(
            "/usr/bin/osascript",
            &["-l", "JavaScript", "-e", MAC],
            r#"[{"address":"55:0:32","class":"Preview","title":"Private"}]"#,
        );
        let rows = Desktop::Mac.rows(&list, "preview", 1).unwrap();
        let focus = Fixture(
            "/usr/bin/osascript",
            &["-l", "JavaScript", "-e", MAC, "55:0:32"],
            "stale",
        );
        assert_eq!(
            Desktop::Mac
                .focus(&focus, &rows[0].payload["window"])
                .unwrap_err(),
            STALE
        );
    }

    #[test]
    fn windows_targets_require_both_handle_and_process() {
        assert_eq!(windows_target("4294967300:47").unwrap(), (4294967300, 47));
        for bad in ["", "0:12", "1:0", "42", "42:1:2", "-1:3", "4:4294967296"] {
            assert_eq!(windows_target(bad).unwrap_err(), STALE);
        }
    }

    #[test]
    fn malformed_targets_never_reach_the_runner() {
        for desktop in [Desktop::Mac, Desktop::X11, Desktop::Hypr, Desktop::Sway] {
            for id in ["", "-1", "0x1;quit", "3] kill", "0x0", "1:2:-3"] {
                assert!(desktop.focus(&Fixture("unexpected", &[], ""), id).is_err());
            }
        }
    }
}
