//! Native macOS capability implementations and portable parsers/validators:
//! - Synthetic paste (`Cmd+V` via static AppleScript after frontmost PID verification)
//! - Accessibility selected text (`AXSelectedText` via static JXA, 1.5s timeout, 256 KiB cap)
//! - Finder selection via static AppleScript (`valid_file_search_path` validated)
//! - Frontmost app menu bar enumeration & invocation (static JXA, depth <= 3, max 500 items, argv-only)
//! - Native color picker (`choose color` -> `#RRGGBB`)
//! - Safe Finder Trash movement (strict path validation + argv-only, never `rm -rf`)
//! - `diskutil list -plist external physical` & `pmset -g batt` parsers
//! - Carbon hotkey parsing supporting Hyperkey (`mod-ctrl-alt-shift-<key>`)

use cast_platform::{AppMenuItem, PlatformError, valid_file_search_path};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

pub const MAX_SELECTED_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_MENU_ITEMS: usize = 500;
pub const MAX_FINDER_ITEMS: usize = 500;

pub const CARBON_CMD_KEY: u32 = 1 << 8;
pub const CARBON_SHIFT_KEY: u32 = 1 << 9;
pub const CARBON_OPTION_KEY: u32 = 1 << 11;
pub const CARBON_CONTROL_KEY: u32 = 1 << 12;

/// Parses a hotkey specification for Carbon `RegisterEventHotKey`.
///
/// - Supports all standard chords, Meh (`ctrl-alt-shift-<key>`), and Hyperkey
///   (`hyper-<key>` -> `mod-ctrl-alt-shift-<key>`).
/// - Double taps require a separate event monitor and cannot be registered with Carbon.
pub fn parse_carbon_hotkey_spec(spec: &str) -> Result<Option<(u32, u32)>, PlatformError> {
    let canonical = cast_platform::hotkey::canonical(spec).map_err(PlatformError::Failed)?;
    if cast_platform::hotkey::is_double_tap(&canonical) {
        return Err(PlatformError::Unsupported(format!(
            "{canonical} requires a modifier event monitor; choose a key chord"
        )));
    }

    let mut mods = 0u32;
    let mut keycode = None;
    for part in canonical.split('-') {
        match part {
            "alt" => mods |= CARBON_OPTION_KEY,
            "mod" => mods |= CARBON_CMD_KEY,
            "ctrl" => mods |= CARBON_CONTROL_KEY,
            "shift" => mods |= CARBON_SHIFT_KEY,
            "space" => keycode = Some(49),
            "enter" => keycode = Some(36),
            "tab" => keycode = Some(48),
            "a" => keycode = Some(0),
            "b" => keycode = Some(11),
            "c" => keycode = Some(8),
            "d" => keycode = Some(2),
            "e" => keycode = Some(14),
            "f" => keycode = Some(3),
            "g" => keycode = Some(5),
            "h" => keycode = Some(4),
            "i" => keycode = Some(34),
            "j" => keycode = Some(38),
            "k" => keycode = Some(40),
            "l" => keycode = Some(37),
            "m" => keycode = Some(46),
            "n" => keycode = Some(45),
            "o" => keycode = Some(31),
            "p" => keycode = Some(35),
            "q" => keycode = Some(12),
            "r" => keycode = Some(15),
            "s" => keycode = Some(1),
            "t" => keycode = Some(17),
            "u" => keycode = Some(32),
            "v" => keycode = Some(9),
            "w" => keycode = Some(13),
            "x" => keycode = Some(7),
            "y" => keycode = Some(16),
            "z" => keycode = Some(6),
            "0" => keycode = Some(29),
            "1" => keycode = Some(18),
            "2" => keycode = Some(19),
            "3" => keycode = Some(20),
            "4" => keycode = Some(21),
            "5" => keycode = Some(23),
            "6" => keycode = Some(22),
            "7" => keycode = Some(26),
            "8" => keycode = Some(28),
            "9" => keycode = Some(25),
            _ => return Err(PlatformError::Failed("Invalid hotkey".into())),
        }
    }
    let keycode = keycode.ok_or_else(|| PlatformError::Failed("Invalid hotkey".into()))?;
    Ok(Some((keycode, mods)))
}

/// Validates and deduplicates newline-separated Finder POSIX paths.
pub fn parse_finder_selection_output(raw: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || !valid_file_search_path(trimmed) {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(PathBuf::from(trimmed));
            if out.len() >= MAX_FINDER_ITEMS {
                break;
            }
        }
    }
    out
}

/// Parses `\x1f`-delimited lines emitted by our static JXA menu traversal script.
///
/// Line format: `<seg1\x1dseg2[\x1dseg3]>\x1f<title>\x1f<shortcut>\x1f<1|0>`
pub fn parse_app_menu_items_output(raw: &str) -> Vec<AppMenuItem> {
    let mut items = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split('\x1f');
        let Some(raw_path) = parts.next() else {
            continue;
        };
        let Some(title) = parts.next() else {
            continue;
        };
        let Some(shortcut_raw) = parts.next() else {
            continue;
        };
        let Some(enabled_raw) = parts.next() else {
            continue;
        };
        if parts.next().is_some() {
            continue;
        }

        let path: Vec<String> = raw_path
            .split('\x1d')
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(String::from)
            .collect();
        let title = title.trim();
        if path.len() < 2
            || path.len() > 3
            || title.is_empty()
            || title.chars().any(char::is_control)
        {
            continue;
        }
        let shortcut_trimmed = shortcut_raw.trim();
        let shortcut = if shortcut_trimmed.is_empty()
            || shortcut_trimmed.chars().any(char::is_control)
        {
            None
        } else {
            Some(shortcut_trimmed.to_string())
        };
        let enabled = match enabled_raw.trim() {
            "1" | "true" => true,
            "0" | "false" => false,
            _ => continue,
        };

        items.push(AppMenuItem {
            path,
            title: title.to_string(),
            shortcut,
            enabled,
        });
        if items.len() >= MAX_MENU_ITEMS {
            break;
        }
    }
    items
}

/// Validates a menu bar breadcrumb path before passing segments via `argv` to JXA.
pub fn validate_menu_path(path: &[String]) -> Result<(), PlatformError> {
    if path.len() < 2 || path.len() > 6 {
        return Err(PlatformError::Failed(
            "menu path must have between 2 and 6 segments".into(),
        ));
    }
    for segment in path {
        if segment.trim().is_empty()
            || segment.len() > 256
            || segment.chars().any(char::is_control)
        {
            return Err(PlatformError::Failed(
                "invalid menu item segment".into(),
            ));
        }
    }
    Ok(())
}

/// Parses 16-bit comma-separated RGB output from AppleScript `choose color` into `#RRGGBB`.
pub fn parse_macos_choose_color(raw: &str) -> Result<String, PlatformError> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(PlatformError::Failed(format!(
            "unexpected color picker output: '{trimmed}'"
        )));
    }
    let parse_chan = |s: &str| -> Result<u8, PlatformError> {
        let v: u32 = s
            .parse()
            .map_err(|_| PlatformError::Failed(format!("invalid color channel: '{s}'")))?;
        if v > 65535 {
            return Err(PlatformError::Failed(format!(
                "color channel out of range: {v}"
            )));
        }
        Ok(((v * 255 + 32767) / 65535) as u8)
    };
    let r = parse_chan(parts[0])?;
    let g = parse_chan(parts[1])?;
    let b = parse_chan(parts[2])?;
    Ok(format!("#{r:02X}{g:02X}{b:02X}"))
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Pure safety check rejecting relative paths, `..` traversal, control characters, `/` and `$HOME`.
pub fn validate_trash_path_safety(path: &Path, home: Option<&Path>) -> Result<(), PlatformError> {
    if !path.is_absolute() {
        return Err(PlatformError::Failed(
            "trash target must be an absolute path".into(),
        ));
    }
    let raw = path.to_str().ok_or_else(|| {
        PlatformError::Failed("trash target path is not valid UTF-8".into())
    })?;
    if !valid_file_search_path(raw) {
        return Err(PlatformError::Failed(
            "trash target path contains disallowed characters or exceeds length limit".into(),
        ));
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(PlatformError::Failed(
            "trash target must not contain '..' path traversal".into(),
        ));
    }
    let normalized = normalize_lexical_path(path);
    if normalized == Path::new("/") {
        return Err(PlatformError::Failed(
            "refusing to trash filesystem root '/'".into(),
        ));
    }
    if let Some(home_dir) = home {
        let normalized_home = normalize_lexical_path(home_dir);
        if !normalized_home.as_os_str().is_empty() && normalized == normalized_home {
            return Err(PlatformError::Failed(
                "refusing to trash user home directory".into(),
            ));
        }
    }
    Ok(())
}

/// Validates every trash target for safety AND filesystem existence (including canonical `$HOME`/`/` checks).
pub fn validate_trash_paths(
    paths: &[PathBuf],
    home: Option<&Path>,
) -> Result<Vec<PathBuf>, PlatformError> {
    let canonical_home = home.and_then(|h| std::fs::canonicalize(h).ok());
    let mut validated = Vec::with_capacity(paths.len());
    for path in paths {
        validate_trash_path_safety(path, home)?;
        if std::fs::symlink_metadata(path).is_err() {
            return Err(PlatformError::Failed(format!(
                "path does not exist: {}",
                path.display()
            )));
        }
        if let Ok(canon) = std::fs::canonicalize(path) {
            if canon == Path::new("/") {
                return Err(PlatformError::Failed(
                    "refusing to trash filesystem root '/'".into(),
                ));
            }
            if canonical_home.as_ref().is_some_and(|h| *h == canon) {
                return Err(PlatformError::Failed(
                    "refusing to trash user home directory".into(),
                ));
            }
        }
        validated.push(path.clone());
    }
    Ok(validated)
}

/// Parses `diskutil list -plist external physical` XML plist output into ejectable volume paths/identifiers.
pub fn parse_diskutil_plist(raw: &str) -> Vec<String> {
    let Ok(val) = plist::Value::from_reader_xml(raw.as_bytes()) else {
        return Vec::new();
    };
    let Some(root) = val.as_dictionary() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    fn push_valid(out: &mut Vec<String>, candidate: &str) {
        let trimmed = candidate.trim();
        if !trimmed.is_empty()
            && !trimmed.starts_with('-')
            && !trimmed.chars().any(char::is_control)
            && trimmed != "/"
        {
            out.push(trimmed.to_string());
        }
    }

    if let Some(entries) = root
        .get("AllDisksAndPartitions")
        .and_then(plist::Value::as_array)
    {
        for entry in entries {
            let Some(dict) = entry.as_dictionary() else {
                continue;
            };
            let before = out.len();
            if let Some(mp) = dict.get("MountPoint").and_then(plist::Value::as_string) {
                push_valid(&mut out, mp);
            }
            for subkey in ["Partitions", "APFSVolumes"] {
                if let Some(children) = dict.get(subkey).and_then(plist::Value::as_array) {
                    for child in children {
                        if let Some(mp) = child
                            .as_dictionary()
                            .and_then(|d| d.get("MountPoint"))
                            .and_then(plist::Value::as_string)
                        {
                            push_valid(&mut out, mp);
                        }
                    }
                }
            }
            if out.len() == before
                && let Some(dev) = dict
                    .get("DeviceIdentifier")
                    .and_then(plist::Value::as_string)
            {
                push_valid(&mut out, dev);
            }
        }
    } else if let Some(whole) = root.get("WholeDisks").and_then(plist::Value::as_array) {
        for dev in whole {
            if let Some(s) = dev.as_string() {
                push_valid(&mut out, s);
            }
        }
    }

    out.sort();
    out.dedup();
    out
}

/// Parses `/usr/bin/pmset -g batt` output into a concise, human-readable status string.
pub fn parse_pmset_batt(raw: &str) -> Result<String, String> {
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(pct_idx) = trimmed.find('%') else {
            continue;
        };
        // Find the numeric percentage immediately preceding '%'.
        let prefix = &trimmed[..pct_idx];
        let digits: String = prefix
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let Ok(pct) = digits.parse::<u8>() else {
            continue;
        };
        if pct > 100 {
            continue;
        }
        let rest = &trimmed[pct_idx + 1..];
        let mut fields = rest.split(';').map(str::trim);
        // First slice before first ';' is empty (right after '%').
        let _ = fields.next();
        let state = fields
            .next()
            .map(strip_pmset_present_suffix)
            .unwrap_or("")
            .trim();
        let remaining_raw = fields
            .next()
            .map(strip_pmset_present_suffix)
            .unwrap_or("")
            .trim();
        let remaining = if remaining_raw.is_empty()
            || remaining_raw.eq_ignore_ascii_case("(no estimate)")
            || remaining_raw.starts_with("0:00")
            || remaining_raw.eq_ignore_ascii_case("not charging")
        {
            None
        } else {
            Some(remaining_raw)
        };

        return Ok(match (state.is_empty(), remaining) {
            (true, _) => format!("{pct}%"),
            (false, Some(rem)) => format!("{pct}% ({state}, {rem})"),
            (false, None) => format!("{pct}% ({state})"),
        });
    }

    if raw.contains("AC Power") {
        return Ok("AC Power (no battery)".into());
    }
    Err("Battery status unavailable".into())
}

fn strip_pmset_present_suffix(s: &str) -> &str {
    s.split("present:").next().unwrap_or(s).trim()
}

#[cfg(target_os = "macos")]
pub(crate) mod native {
    use super::*;
    use cast_platform::{FrontmostApp, PasteOutcome};
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::ffi::OsStr;
    use std::io::{ErrorKind, Read};
    use std::os::fd::AsFd;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    const MAX_STDERR_BYTES: usize = 4096;

    const PASTE_APPLESCRIPT: &str = r#"on run argv
        set targetID to (item 1 of argv) as integer
        tell application "System Events"
            set activeID to unix id of first application process whose frontmost is true
            if activeID is not targetID then error "Paste target changed"
            keystroke "v" using command down
        end tell
    end run"#;

    const SELECTED_TEXT_JXA: &str = r#"(() => {
  const se = Application("System Events");
  const procs = se.applicationProcesses.whose({ frontmost: true });
  if (procs.length === 0) return "";
  const proc = procs[0];
  const focusAttr = proc.attributes.byName("AXFocusedUIElement");
  if (!focusAttr.exists()) return "";
  const focused = focusAttr.value();
  if (!focused) return "";
  try {
    const selAttr = focused.attributes.byName("AXSelectedText");
    if (!selAttr.exists()) return "";
    const sel = selAttr.value();
    return typeof sel === "string" ? sel : "";
  } catch (_) {
    return "";
  }
})()"#;

    const FINDER_SELECTION_APPLESCRIPT: &str = r#"if application "Finder" is not running then return ""
tell application "Finder"
    set sel to get selection
    set out to ""
    set n to 0
    repeat with itemRef in sel
        set n to n + 1
        if n > 500 then exit repeat
        try
            set p to POSIX path of (itemRef as alias)
            if p ends with "/" and length of p > 1 then
                set p to text 1 thru -2 of p
            end if
            if out is "" then
                set out to p
            else
                set out to out & linefeed & p
            end if
        end try
    end repeat
    return out
end tell"#;

    const APP_MENU_ITEMS_JXA: &str = r#"(() => {
  const MAX_ITEMS = 500;
  const clean = (s) => (typeof s === "string" ? s.replace(/[\x00-\x1f]/g, " ").trim() : "");
  const formatShortcut = (item) => {
    try {
      const ch = clean(item.attributes.byName("AXMenuItemCmdChar").value());
      if (!ch) return "";
      let mods = 0;
      try {
        const m = item.attributes.byName("AXMenuItemCmdModifiers").value();
        if (typeof m === "number") mods = m;
      } catch (_) {}
      let prefix = "";
      if (mods & 4) prefix += "⌃";
      if (mods & 2) prefix += "⌥";
      if (mods & 1) prefix += "⇧";
      if ((mods & 8) === 0) prefix += "⌘";
      return prefix + ch;
    } catch (_) {
      return "";
    }
  };

  const se = Application("System Events");
  const procs = se.applicationProcesses.whose({ frontmost: true });
  if (procs.length === 0) return "";
  const bars = procs[0].menuBars();
  if (!bars || bars.length === 0) return "";
  const barItems = bars[0].menuBarItems();
  const out = [];

  for (let i = 0; i < barItems.length && out.length < MAX_ITEMS; i++) {
    let topName = "";
    try { topName = clean(barItems[i].name()); } catch (_) { continue; }
    if (!topName || topName === "Apple") continue;
    let topMenus = [];
    try { topMenus = barItems[i].menus(); } catch (_) { continue; }
    if (!topMenus || topMenus.length === 0) continue;
    let level2 = [];
    try { level2 = topMenus[0].menuItems(); } catch (_) { continue; }

    for (let j = 0; j < level2.length && out.length < MAX_ITEMS; j++) {
      const item2 = level2[j];
      let title2 = "";
      try { title2 = clean(item2.name()); } catch (_) { continue; }
      if (!title2) continue;

      let subMenus = [];
      try { subMenus = item2.menus(); } catch (_) {}
      let emittedSub = false;
      if (subMenus && subMenus.length > 0) {
        let level3 = [];
        try { level3 = subMenus[0].menuItems(); } catch (_) {}
        for (let k = 0; k < level3.length && out.length < MAX_ITEMS; k++) {
          const item3 = level3[k];
          let title3 = "";
          try { title3 = clean(item3.name()); } catch (_) { continue; }
          if (!title3) continue;
          let enabled3 = false;
          try { enabled3 = Boolean(item3.enabled()); } catch (_) {}
          const sc3 = formatShortcut(item3);
          const path3 = [topName, title2, title3].join("\x1d");
          out.push(path3 + "\x1f" + title3 + "\x1f" + sc3 + "\x1f" + (enabled3 ? "1" : "0"));
          emittedSub = true;
        }
      }
      if (!emittedSub && out.length < MAX_ITEMS) {
        let enabled2 = false;
        try { enabled2 = Boolean(item2.enabled()); } catch (_) {}
        const sc2 = formatShortcut(item2);
        const path2 = [topName, title2].join("\x1d");
        out.push(path2 + "\x1f" + title2 + "\x1f" + sc2 + "\x1f" + (enabled2 ? "1" : "0"));
      }
    }
  }
  return out.join("\n");
})()"#;

    const INVOKE_MENU_ITEM_JXA: &str = r#"function run(argv) {
  if (!argv || argv.length < 2) {
    throw new Error("menu path requires at least 2 segments");
  }
  const se = Application("System Events");
  const procs = se.applicationProcesses.whose({ frontmost: true });
  if (procs.length === 0) {
    throw new Error("no frontmost application");
  }
  const bar = procs[0].menuBars[0];
  const top = bar.menuBarItems.byName(argv[0]);
  if (!top.exists()) {
    throw new Error("menu bar item not found");
  }
  let container = top.menus[0];
  let target = null;
  for (let i = 1; i < argv.length; i++) {
    const item = container.menuItems.byName(argv[i]);
    if (!item.exists()) {
      throw new Error("menu item not found");
    }
    if (i === argv.length - 1) {
      target = item;
    } else {
      const subs = item.menus();
      if (!subs || subs.length === 0) {
        throw new Error("submenu not found");
      }
      container = subs[0];
    }
  }
  if (!target || !target.exists()) {
    throw new Error("menu item not found");
  }
  if (!target.enabled()) {
    throw new Error("menu item is disabled");
  }
  target.click();
  return "ok";
}"#;

    const PICK_COLOR_APPLESCRIPT: &str = r#"set c to choose color
return (item 1 of c as text) & "," & (item 2 of c as text) & "," & (item 3 of c as text)"#;

    const TRASH_APPLESCRIPT: &str = r#"on run argv
    tell application "Finder"
        repeat with p in argv
            delete (POSIX file (p as text))
        end repeat
    end tell
end run"#;

    struct BoundedOutput {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    }

    fn run_bounded<I, S>(
        program: &str,
        args: I,
        timeout: Duration,
        max_stdout: usize,
    ) -> Result<BoundedOutput, PlatformError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| PlatformError::Failed(format!("failed to start {program}: {e}")))?;

        let res = collect_bounded(program, &mut child, timeout, max_stdout);
        if res.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        res
    }

    fn drain_nonblocking(
        reader: &mut impl Read,
        buf: &mut Vec<u8>,
        cap: usize,
        fail_on_overflow: bool,
        program: &str,
    ) -> Result<bool, PlatformError> {
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => return Ok(true),
                Ok(n) => {
                    if buf.len() + n > cap {
                        if fail_on_overflow {
                            return Err(PlatformError::Failed(format!(
                                "{program} output exceeded {cap} bytes"
                            )));
                        }
                        let rem = cap.saturating_sub(buf.len());
                        buf.extend_from_slice(&chunk[..rem]);
                    } else {
                        buf.extend_from_slice(&chunk[..n]);
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
                Err(e) => {
                    return Err(PlatformError::Failed(format!(
                        "failed reading {program} output: {e}"
                    )));
                }
            }
        }
    }

    fn collect_bounded(
        program: &str,
        child: &mut Child,
        timeout: Duration,
        max_stdout: usize,
    ) -> Result<BoundedOutput, PlatformError> {
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| PlatformError::Failed("missing stdout pipe".into()))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| PlatformError::Failed("missing stderr pipe".into()))?;

        for pipe in [stdout.as_fd(), stderr.as_fd()] {
            let flags = fcntl_getfl(pipe)
                .map_err(|e| PlatformError::Failed(format!("fcntl_getfl failed: {e}")))?;
            fcntl_setfl(pipe, flags | OFlags::NONBLOCK)
                .map_err(|e| PlatformError::Failed(format!("fcntl_setfl failed: {e}")))?;
        }

        let mut out_bytes = Vec::new();
        let mut err_bytes = Vec::new();
        let mut out_eof = false;
        let mut err_eof = false;
        let mut status: Option<ExitStatus> = None;
        let start = Instant::now();

        loop {
            if start.elapsed() >= timeout {
                return Err(PlatformError::Failed(format!("{program} timed out")));
            }
            if !out_eof {
                out_eof = drain_nonblocking(&mut stdout, &mut out_bytes, max_stdout, true, program)?;
            }
            if !err_eof {
                err_eof =
                    drain_nonblocking(&mut stderr, &mut err_bytes, MAX_STDERR_BYTES, false, program)?;
            }
            if status.is_none() {
                status = child
                    .try_wait()
                    .map_err(|e| PlatformError::Failed(format!("wait failed: {e}")))?;
            }
            if let Some(exit) = status {
                if !out_eof {
                    let _ = drain_nonblocking(&mut stdout, &mut out_bytes, max_stdout, true, program)?;
                }
                if !err_eof {
                    let _ = drain_nonblocking(
                        &mut stderr,
                        &mut err_bytes,
                        MAX_STDERR_BYTES,
                        false,
                        program,
                    )?;
                }
                return Ok(BoundedOutput {
                    status: exit,
                    stdout: out_bytes,
                    stderr: err_bytes,
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn is_accessibility_denied(stderr: &str) -> bool {
        let lower = stderr.to_ascii_lowercase();
        lower.contains("not allowed assistive access")
            || lower.contains("not allowed to send keystrokes")
            || lower.contains("accessibility")
            || lower.contains("(1002)")
            || lower.contains("-1719")
            || lower.contains("-25211")
    }

    pub fn paste_to_origin_app(
        current: Option<FrontmostApp>,
        expected: &FrontmostApp,
    ) -> PasteOutcome {
        let Some(front) = current else {
            return PasteOutcome::FallbackCopiedOnly {
                reason: "No frontmost application — copied, press Cmd+V".into(),
            };
        };
        let pid_matches = front.pid == expected.pid;
        let start_matches = expected.process_start_time != 0
            && front.process_start_time == expected.process_start_time;
        if !pid_matches || !start_matches || front.app_id != expected.app_id {
            return PasteOutcome::FallbackCopiedOnly {
                reason: "Frontmost application changed — copied, press Cmd+V".into(),
            };
        }

        match run_bounded(
            "/usr/bin/osascript",
            ["-e", PASTE_APPLESCRIPT, &expected.pid.to_string()],
            Duration::from_millis(1500),
            4096,
        ) {
            Ok(out) if out.status.success() => PasteOutcome::Pasted,
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                if is_accessibility_denied(&err) {
                    PasteOutcome::FallbackCopiedOnly {
                        reason: "Accessibility permission required for auto-paste — copied, press Cmd+V".into(),
                    }
                } else {
                    PasteOutcome::FallbackCopiedOnly {
                        reason: "Synthetic paste failed — copied, press Cmd+V".into(),
                    }
                }
            }
            Err(_) => PasteOutcome::FallbackCopiedOnly {
                reason: "Synthetic paste timed out — copied, press Cmd+V".into(),
            },
        }
    }

    pub fn selected_text() -> Result<String, PlatformError> {
        let out = run_bounded(
            "/usr/bin/osascript",
            ["-l", "JavaScript", "-e", SELECTED_TEXT_JXA],
            Duration::from_millis(1500),
            MAX_SELECTED_TEXT_BYTES + 1,
        )?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if is_accessibility_denied(&err) {
                return Err(PlatformError::Failed(
                    "Accessibility permission required to read selected text".into(),
                ));
            }
            return Err(PlatformError::Failed(format!(
                "failed to read selected text: {}",
                err.trim()
            )));
        }
        let mut text = String::from_utf8(out.stdout)
            .map_err(|_| PlatformError::Failed("selected text is not valid UTF-8".into()))?;
        if text.ends_with('\n') {
            text.pop();
            if text.ends_with('\r') {
                text.pop();
            }
        }
        if text.len() > MAX_SELECTED_TEXT_BYTES {
            return Err(PlatformError::Failed(
                "selected text exceeded 256 KiB limit".into(),
            ));
        }
        if text.is_empty() {
            return Err(PlatformError::Failed("no text selected".into()));
        }
        Ok(text)
    }

    pub fn selected_finder_items() -> Result<Vec<PathBuf>, PlatformError> {
        let out = run_bounded(
            "/usr/bin/osascript",
            ["-e", FINDER_SELECTION_APPLESCRIPT],
            Duration::from_millis(1500),
            MAX_SELECTED_TEXT_BYTES,
        )?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(PlatformError::Failed(format!(
                "failed to query Finder selection: {}",
                err.trim()
            )));
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        Ok(parse_finder_selection_output(&raw))
    }

    pub fn app_menu_items() -> Result<Vec<AppMenuItem>, PlatformError> {
        let out = run_bounded(
            "/usr/bin/osascript",
            ["-l", "JavaScript", "-e", APP_MENU_ITEMS_JXA],
            Duration::from_secs(2),
            512 * 1024,
        )?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if is_accessibility_denied(&err) {
                return Err(PlatformError::Failed(
                    "Accessibility permission required to read application menus".into(),
                ));
            }
            return Err(PlatformError::Failed(format!(
                "failed to enumerate application menus: {}",
                err.trim()
            )));
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        Ok(parse_app_menu_items_output(&raw))
    }

    pub fn invoke_app_menu_item(path: &[String]) -> Result<(), PlatformError> {
        validate_menu_path(path)?;
        let mut args: Vec<&str> = Vec::with_capacity(5 + path.len());
        args.extend(["-l", "JavaScript", "-e", INVOKE_MENU_ITEM_JXA, "--"]);
        for seg in path {
            args.push(seg.as_str());
        }
        let out = run_bounded("/usr/bin/osascript", args, Duration::from_secs(2), 4096)?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if is_accessibility_denied(&err) {
                return Err(PlatformError::Failed(
                    "Accessibility permission required to invoke menu item".into(),
                ));
            }
            return Err(PlatformError::Failed(format!(
                "failed to invoke menu item: {}",
                err.trim()
            )));
        }
        Ok(())
    }

    pub fn pick_screen_color() -> Result<String, PlatformError> {
        let out = run_bounded(
            "/usr/bin/osascript",
            ["-e", PICK_COLOR_APPLESCRIPT],
            Duration::from_secs(60),
            1024,
        )?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let lower = err.to_ascii_lowercase();
            if lower.contains("-128") || lower.contains("cancel") {
                return Err(PlatformError::Failed("cancelled".into()));
            }
            return Err(PlatformError::Failed(format!(
                "color picker failed: {}",
                err.trim()
            )));
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        parse_macos_choose_color(&raw)
    }

    pub fn trash_paths(paths: &[PathBuf]) -> Result<(), PlatformError> {
        if paths.is_empty() {
            return Ok(());
        }
        let home = dirs::home_dir();
        let validated = validate_trash_paths(paths, home.as_deref())?;

        let mut args: Vec<&OsStr> = Vec::with_capacity(3 + validated.len());
        args.push(OsStr::new("-e"));
        args.push(OsStr::new(TRASH_APPLESCRIPT));
        args.push(OsStr::new("--"));
        for p in &validated {
            args.push(p.as_os_str());
        }
        let out = run_bounded("/usr/bin/osascript", args, Duration::from_secs(15), 4096)?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(PlatformError::Failed(format!(
                "failed to move item(s) to Trash: {}",
                err.trim()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pmset_battery_statuses() {
        let discharging = "\
Now drawing from 'Battery Power'
 -InternalBattery-0 (id=12345678)\t84%; discharging; 4:22 remaining present: true
";
        assert_eq!(
            parse_pmset_batt(discharging).unwrap(),
            "84% (discharging, 4:22 remaining)"
        );

        let charging = "\
Now drawing from 'AC Power'
 -InternalBattery-0 (id=12345678)\t62%; charging; 1:05 remaining present: true
";
        assert_eq!(
            parse_pmset_batt(charging).unwrap(),
            "62% (charging, 1:05 remaining)"
        );

        let charged = "\
Now drawing from 'AC Power'
 -InternalBattery-0 (id=12345678)\t100%; charged; 0:00 remaining present: true
";
        assert_eq!(parse_pmset_batt(charged).unwrap(), "100% (charged)");

        let ac_attached = "\
Now drawing from 'AC Power'
 -InternalBattery-0 (id=12345678)\t80%; AC attached; not charging present: true
";
        assert_eq!(
            parse_pmset_batt(ac_attached).unwrap(),
            "80% (AC attached)"
        );

        let no_estimate = "\
Now drawing from 'Battery Power'
 -InternalBattery-0 (id=12345678)\t91%; discharging; (no estimate) present: true
";
        assert_eq!(
            parse_pmset_batt(no_estimate).unwrap(),
            "91% (discharging)"
        );

        let desktop_ac = "Now drawing from 'AC Power'\n";
        assert_eq!(
            parse_pmset_batt(desktop_ac).unwrap(),
            "AC Power (no battery)"
        );

        assert!(parse_pmset_batt("").is_err());
        assert!(parse_pmset_batt("unrelated output").is_err());
    }

    #[test]
    fn parses_diskutil_external_physical_plist() {
        let plist_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>AllDisksAndPartitions</key>
    <array>
        <dict>
            <key>DeviceIdentifier</key>
            <string>disk4</string>
            <key>Partitions</key>
            <array>
                <dict>
                    <key>DeviceIdentifier</key>
                    <string>disk4s1</string>
                    <key>MountPoint</key>
                    <string>/Volumes/Backup Drive</string>
                </dict>
            </array>
            <key>APFSVolumes</key>
            <array>
                <dict>
                    <key>DeviceIdentifier</key>
                    <string>disk5s1</string>
                    <key>MountPoint</key>
                    <string>/Volumes/FastSSD</string>
                </dict>
            </array>
        </dict>
        <dict>
            <key>DeviceIdentifier</key>
            <string>disk6</string>
        </dict>
    </array>
</dict>
</plist>"#;
        assert_eq!(
            parse_diskutil_plist(plist_xml),
            vec!["/Volumes/Backup Drive", "/Volumes/FastSSD", "disk6"]
        );
        assert!(parse_diskutil_plist("not xml").is_empty());
    }

    #[test]
    fn parses_hyperkey_and_rejects_double_tap_for_carbon() {
        let all_four = CARBON_CMD_KEY | CARBON_CONTROL_KEY | CARBON_OPTION_KEY | CARBON_SHIFT_KEY;
        assert_eq!(
            parse_carbon_hotkey_spec("hyper-k").unwrap(),
            Some((40, all_four))
        );
        assert_eq!(
            parse_carbon_hotkey_spec("Hyper+Space").unwrap(),
            Some((49, all_four))
        );
        assert_eq!(
            parse_carbon_hotkey_spec("mod-ctrl-alt-shift-v").unwrap(),
            Some((9, all_four))
        );
        assert_eq!(
            parse_carbon_hotkey_spec("meh-t").unwrap(),
            Some((
                17,
                CARBON_CONTROL_KEY | CARBON_OPTION_KEY | CARBON_SHIFT_KEY
            ))
        );
        // Double-tap modifiers must gracefully return Ok(None) so Carbon skips them.
        for spec in ["double-shift", "double-mod", "double-alt", "double-ctrl"] {
            assert!(matches!(
                parse_carbon_hotkey_spec(spec),
                Err(PlatformError::Unsupported(_))
            ));
        }
        assert!(parse_carbon_hotkey_spec("not-a-valid-chord").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn parses_finder_selection_and_validates_paths() {
        let raw = "/Users/alice/Documents/Report.pdf\n/Users/alice/Documents/Report.pdf\nrelative/bad.txt\n/Users/alice/bad\x07file\n/Users/alice/Notes.md\n";
        assert_eq!(
            parse_finder_selection_output(raw),
            vec![
                PathBuf::from("/Users/alice/Documents/Report.pdf"),
                PathBuf::from("/Users/alice/Notes.md"),
            ]
        );
    }

    #[test]
    fn parses_app_menu_items_and_validates_menu_paths() {
        let raw = "File\x1dExport\x1dExport as PDF...\x1fExport as PDF...\x1f⇧⌘E\x1f1\n\
Edit\x1dPaste\x1fPaste\x1f⌘V\x1f0\n\
BadSingle\x1fBadSingle\x1f\x1f1\n";
        let items = parse_app_menu_items_output(raw);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            AppMenuItem {
                path: vec![
                    "File".into(),
                    "Export".into(),
                    "Export as PDF...".into(),
                ],
                title: "Export as PDF...".into(),
                shortcut: Some("⇧⌘E".into()),
                enabled: true,
            }
        );
        assert_eq!(
            items[1],
            AppMenuItem {
                path: vec!["Edit".into(), "Paste".into()],
                title: "Paste".into(),
                shortcut: Some("⌘V".into()),
                enabled: false,
            }
        );

        assert!(validate_menu_path(&["File".into(), "Save".into()]).is_ok());
        assert!(validate_menu_path(&["File".into()]).is_err());
        assert!(validate_menu_path(&["File".into(), "".into()]).is_err());
        assert!(validate_menu_path(&["File".into(), "Bad\nItem".into()]).is_err());
    }

    #[test]
    fn parses_macos_choose_color_rgb16() {
        assert_eq!(parse_macos_choose_color("65535, 32768, 0").unwrap(), "#FF8000");
        assert_eq!(parse_macos_choose_color("0,0,0").unwrap(), "#000000");
        assert_eq!(parse_macos_choose_color("65535, 65535, 65535").unwrap(), "#FFFFFF");
        assert!(parse_macos_choose_color("70000, 0, 0").is_err());
        assert!(parse_macos_choose_color("100, 200").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_unsafe_trash_targets() {
        let home = Path::new("/Users/alice");
        assert!(validate_trash_path_safety(Path::new("/"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/."), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/Users/alice"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/Users/alice/"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/Users/alice/."), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("relative/file.txt"), Some(home)).is_err());
        assert!(
            validate_trash_path_safety(Path::new("/Users/alice/Downloads/../secret"), Some(home))
                .is_err()
        );
        assert!(
            validate_trash_path_safety(Path::new("/Users/alice/Downloads/report.pdf"), Some(home))
                .is_ok()
        );
    }
}
