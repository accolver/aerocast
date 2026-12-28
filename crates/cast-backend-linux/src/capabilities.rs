//! Native Linux capability implementations and portable parsers/validators:
//! - Fixed-directory tool lookup (`["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]`)
//! - Synthetic paste (`xdotool` on X11, `wtype` on Wayland) with clean fallback
//! - Primary selection text (`wl-paste --primary`, `xclip`, `xsel`), 256 KiB / 1.5s cap
//! - File manager clipboard URI list (`text/uri-list`) decoding & validation
//! - Screen color picking (`xdg-desktop-portal` `PickColor`, `hyprpicker`, `xcolor`, `grabc`)
//! - Safe trash (`gio trash --` with XDG Trash `~/.local/share/Trash` fallback, never `rm -rf`)
//! - Removable disk discovery (`lsblk -rn -o NAME,RM,MOUNTPOINT`) & `/sys/class/power_supply` battery status

use cast_platform::{OsProfile, PlatformError, valid_file_search_path};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const FIXED_TOOL_DIRS: &[&str] = &["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"];
pub const MAX_SELECTED_TEXT_BYTES: usize = 256 * 1024;
pub const MAX_URI_LIST_ITEMS: usize = 500;

/// Resolves a helper binary strictly from fixed system directories (never trusts `$PATH`).
pub fn find_fixed_tool(bin: &str) -> Option<PathBuf> {
    if bin.is_empty() || bin.contains('/') || bin.contains('\\') || bin.contains('\0') {
        return None;
    }
    for dir in FIXED_TOOL_DIRS {
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Returns whether a synthetic paste helper is available for the active display profile.
pub fn has_synthetic_paste_tool(profile: OsProfile) -> bool {
    match profile {
        OsProfile::LinuxX11 => find_fixed_tool("xdotool").is_some(),
        OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome => {
            find_fixed_tool("wtype").is_some()
        }
        _ => false,
    }
}

/// Decodes a `text/uri-list` payload containing `file://` URIs into validated absolute `PathBuf`s.
pub fn parse_file_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(path) = decode_file_uri(trimmed) else {
            continue;
        };
        if seen.insert(path.clone()) {
            out.push(PathBuf::from(path));
            if out.len() >= MAX_URI_LIST_ITEMS {
                break;
            }
        }
    }
    out
}

fn decode_file_uri(uri: &str) -> Option<String> {
    if uri.as_bytes().len() < 7 || !uri.as_bytes()[..7].eq_ignore_ascii_case(b"file://") {
        return None;
    }
    let after_scheme = &uri[7..];
    let raw_path = if after_scheme.starts_with('/') {
        after_scheme
    } else if after_scheme.as_bytes().len() >= 10
        && after_scheme.as_bytes()[..9].eq_ignore_ascii_case(b"localhost")
        && after_scheme.as_bytes()[9] == b'/'
    {
        &after_scheme[9..]
    } else {
        // Reject non-local hostnames (e.g. `file://remote-host/share`).
        return None;
    };

    // Strip any unencoded query or fragment component per RFC 3986.
    let path_only = raw_path
        .split(['?', '#'])
        .next()
        .unwrap_or(raw_path);

    let decoded_bytes = percent_decode(path_only)?;
    if decoded_bytes.contains(&0) {
        return None;
    }
    let decoded = String::from_utf8(decoded_bytes).ok()?;
    if !valid_file_search_path(&decoded) {
        return None;
    }
    Some(decoded)
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Converts normalized `0.0..=1.0` portal RGB floats into `#RRGGBB`.
pub fn format_portal_rgb(r: f64, g: f64, b: f64) -> Result<String, PlatformError> {
    let to_u8 = |v: f64| -> Result<u8, PlatformError> {
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(PlatformError::Failed(format!(
                "color channel out of range [0.0, 1.0]: {v}"
            )));
        }
        Ok((v * 255.0).round() as u8)
    };
    let r = to_u8(r)?;
    let g = to_u8(g)?;
    let b = to_u8(b)?;
    Ok(format!("#{r:02X}{g:02X}{b:02X}"))
}

/// Normalizes `#rrggbb`, `#rgb`, `#rrggbbaa`, `rgb(r, g, b)`, `rgba(r, g, b, a)`,
/// and portal float tuples `(r, g, b)` / `<(r, g, b)>` into `#RRGGBB`.
pub fn parse_color_output(raw: &str) -> Result<String, PlatformError> {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .ok_or_else(|| PlatformError::Failed("empty color picker output".into()))?;

    // 1. Hex format: `#RRGGBB`, `#RGB`, `#RRGGBBAA`
    if let Some(hex) = line.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(format!("#{}", hex.to_ascii_uppercase()));
        }
        if hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(format!("#{}", hex[..6].to_ascii_uppercase()));
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let b = hex.as_bytes();
            let expanded = format!(
                "#{}{}{}{}{}{}",
                b[0] as char,
                b[0] as char,
                b[1] as char,
                b[1] as char,
                b[2] as char,
                b[2] as char
            );
            return Ok(expanded.to_ascii_uppercase());
        }
        return Err(PlatformError::Failed(format!("invalid hex color: '{line}'")));
    }

    // 2. CSS `rgb(r, g, b)` or `rgba(r, g, b, a)`
    let lower = line.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 || parts.len() == 4 {
            let r: u8 = parts[0]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid red channel in '{line}'")))?;
            let g: u8 = parts[1]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid green channel in '{line}'")))?;
            let b: u8 = parts[2]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid blue channel in '{line}'")))?;
            return Ok(format!("#{r:02X}{g:02X}{b:02X}"));
        }
    }

    // 3. Portal float tuple `(r, g, b)` or `<(r, g, b)>`
    let unwrapped = line
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(line)
        .trim();
    if let Some(inner) = unwrapped
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() == 3 {
            let r: f64 = parts[0]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid portal color: '{line}'")))?;
            let g: f64 = parts[1]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid portal color: '{line}'")))?;
            let b: f64 = parts[2]
                .parse()
                .map_err(|_| PlatformError::Failed(format!("invalid portal color: '{line}'")))?;
            return format_portal_rgb(r, g, b);
        }
    }

    Err(PlatformError::Failed(format!(
        "unrecognized color output: '{line}'"
    )))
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
    let canonical_home = home.and_then(|h| fs::canonicalize(h).ok());
    let mut validated = Vec::with_capacity(paths.len());
    for path in paths {
        validate_trash_path_safety(path, home)?;
        if fs::symlink_metadata(path).is_err() {
            return Err(PlatformError::Failed(format!(
                "path does not exist: {}",
                path.display()
            )));
        }
        if let Ok(canon) = fs::canonicalize(path) {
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

/// Percent-encodes a POSIX path for the XDG `.trashinfo` `Path=` field (preserving `/`).
fn encode_trashinfo_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &b in path.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Formats UTC `YYYY-MM-DDTHH:MM:SS` for XDG `.trashinfo` `DeletionDate=` without external crates.
fn format_deletion_date_utc(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
}

/// Moves validated paths into an XDG Trash directory (`files/` + `info/*.trashinfo`) without ever removing data.
pub fn move_to_xdg_trash_in_dir(paths: &[PathBuf], trash_root: &Path) -> Result<(), PlatformError> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir).map_err(|e| {
        PlatformError::Failed(format!("failed to create trash files dir: {e}"))
    })?;
    fs::create_dir_all(&info_dir).map_err(|e| {
        PlatformError::Failed(format!("failed to create trash info dir: {e}"))
    })?;

    let timestamp = format_deletion_date_utc(SystemTime::now());
    for path in paths {
        let base_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| PlatformError::Failed("trash target has no filename".into()))?;
        let path_str = path
            .to_str()
            .ok_or_else(|| PlatformError::Failed("trash target is not valid UTF-8".into()))?;

        let mut chosen = None;
        for attempt in 1..=1000u32 {
            let candidate_name = if attempt == 1 {
                base_name.to_string()
            } else {
                format!("{base_name}.{attempt}")
            };
            let info_path = info_dir.join(format!("{candidate_name}.trashinfo"));
            let dest_path = files_dir.join(&candidate_name);
            if dest_path.exists() {
                continue;
            }
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&info_path)
            {
                Ok(mut file) => {
                    let body = format!(
                        "[Trash Info]\nPath={}\nDeletionDate={timestamp}\n",
                        encode_trashinfo_path(path_str)
                    );
                    if let Err(e) = file.write_all(body.as_bytes()) {
                        let _ = fs::remove_file(&info_path);
                        return Err(PlatformError::Failed(format!(
                            "failed to write trashinfo: {e}"
                        )));
                    }
                    chosen = Some((info_path, dest_path));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(PlatformError::Failed(format!(
                        "failed to create trashinfo: {e}"
                    )));
                }
            }
        }

        let Some((info_path, dest_path)) = chosen else {
            return Err(PlatformError::Failed(
                "could not allocate unique trash filename".into(),
            ));
        };

        if let Err(e) = fs::rename(path, &dest_path) {
            let _ = fs::remove_file(&info_path);
            return Err(PlatformError::Failed(format!(
                "failed to move {} to XDG Trash: {e}",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Parses `lsblk -rn -o NAME,RM,MOUNTPOINT` output, keeping mounted removable volumes (`RM == 1`).
pub fn parse_lsblk_removable_disks(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(3, ' ');
        let Some(_name) = parts.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(rm) = parts.next() else {
            continue;
        };
        if rm.trim() != "1" {
            continue;
        }
        let Some(mp_raw) = parts.next() else {
            continue;
        };
        let mp_trimmed = mp_raw.trim();
        if mp_trimmed.is_empty() || mp_trimmed == "[SWAP]" {
            continue;
        }
        let Some(mp) = unescape_lsblk_field(mp_trimmed) else {
            continue;
        };
        if mp == "/"
            || mp == "/boot"
            || mp == "/boot/efi"
            || mp.starts_with('-')
            || !mp.starts_with('/')
            || mp.chars().any(char::is_control)
        {
            continue;
        }
        out.push(mp);
    }
    out.sort();
    out.dedup();
    out
}

fn unescape_lsblk_field(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'x'
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 2]), hex_nibble(bytes[i + 3]))
        {
            let b = (hi << 4) | lo;
            if b == 0 {
                return None;
            }
            out.push(b);
            i += 4;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Reads Linux battery status from a `/sys/class/power_supply`-structured directory.
pub fn read_battery_status_from_dir(dir: &Path) -> Result<String, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("Battery status unavailable: {e}"))?;
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .collect();
    names.sort();

    let mut batteries = Vec::new();
    let mut ac_online = false;

    for name in names {
        let entry_path = dir.join(&name);
        if name.starts_with("BAT") {
            let Ok(cap_raw) = fs::read_to_string(entry_path.join("capacity")) else {
                continue;
            };
            let Ok(cap) = cap_raw.trim().parse::<u8>() else {
                continue;
            };
            if cap > 100 {
                continue;
            }
            let status = fs::read_to_string(entry_path.join("status"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            batteries.push((name, cap, status));
        } else if (name.starts_with("AC") || name.starts_with("ADP"))
            && fs::read_to_string(entry_path.join("online"))
                .is_ok_and(|v| v.trim() == "1")
        {
            ac_online = true;
        }
    }

    if batteries.len() == 1 {
        let (_, cap, status) = &batteries[0];
        if status.is_empty() {
            return Ok(format!("{cap}%"));
        }
        return Ok(format!("{cap}% ({status})"));
    }
    if batteries.len() > 1 {
        let formatted: Vec<String> = batteries
            .into_iter()
            .map(|(name, cap, status)| {
                if status.is_empty() {
                    format!("{name}: {cap}%")
                } else {
                    format!("{name}: {cap}% ({status})")
                }
            })
            .collect();
        return Ok(formatted.join(", "));
    }
    if ac_online {
        return Ok("AC Power (no battery)".into());
    }
    Err("No battery found".into())
}

#[cfg(target_os = "linux")]
pub(crate) mod native {
    use super::*;
    use cast_platform::{AppMenuItem, FrontmostApp, PasteOutcome};
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::ffi::OsStr;
    use std::io::{ErrorKind, Read};
    use std::os::fd::AsFd;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    const MAX_STDERR_BYTES: usize = 4096;

    const APPMENU_UNSUPPORTED_MSG: &str =
        "App menu search requires macOS or a desktop exporting D-Bus AppMenu";

    struct BoundedOutput {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    }

    fn run_bounded<I, S>(
        program: &Path,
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
            .map_err(|e| {
                PlatformError::Failed(format!("failed to start {}: {e}", program.display()))
            })?;

        let label = program.display().to_string();
        let res = collect_bounded(&label, &mut child, timeout, max_stdout);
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

    pub fn synthetic_paste(
        profile: OsProfile,
        current: Option<FrontmostApp>,
        expected: &FrontmostApp,
    ) -> PasteOutcome {
        if let Some(front) = current {
            let pid_matches = front.pid == expected.pid;
            let start_matches = expected.process_start_time == 0
                || front.process_start_time == 0
                || front.process_start_time == expected.process_start_time;
            if !pid_matches || !start_matches {
                return PasteOutcome::FallbackCopiedOnly {
                    reason: "Frontmost application changed — copied, press Ctrl+V".into(),
                };
            }
        }

        match profile {
            OsProfile::LinuxX11 => {
                let Some(xdotool) = find_fixed_tool("xdotool") else {
                    return PasteOutcome::FallbackCopiedOnly {
                        reason: "xdotool unavailable — copied, press Ctrl+V".into(),
                    };
                };
                match run_bounded(
                    &xdotool,
                    ["key", "--clearmodifiers", "ctrl+v"],
                    Duration::from_millis(1500),
                    4096,
                ) {
                    Ok(out) if out.status.success() => PasteOutcome::Pasted,
                    _ => PasteOutcome::FallbackCopiedOnly {
                        reason: "xdotool paste failed — copied, press Ctrl+V".into(),
                    },
                }
            }
            OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome => {
                let Some(wtype) = find_fixed_tool("wtype") else {
                    return PasteOutcome::FallbackCopiedOnly {
                        reason: "wtype unavailable — copied, press Ctrl+V".into(),
                    };
                };
                match run_bounded(
                    &wtype,
                    ["-M", "ctrl", "-k", "v", "-m", "ctrl"],
                    Duration::from_millis(1500),
                    4096,
                ) {
                    Ok(out) if out.status.success() => PasteOutcome::Pasted,
                    _ => PasteOutcome::FallbackCopiedOnly {
                        reason: "wtype paste failed — copied, press Ctrl+V".into(),
                    },
                }
            }
            _ => PasteOutcome::FallbackCopiedOnly {
                reason: "Copied — press Ctrl+V".into(),
            },
        }
    }

    pub fn selected_text(profile: OsProfile) -> Result<String, PlatformError> {
        let timeout = Duration::from_millis(1500);
        let is_wayland = matches!(
            profile,
            OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome
        );

        let out = if is_wayland {
            let wl_paste = find_fixed_tool("wl-paste").ok_or_else(|| {
                PlatformError::Unsupported("primary selection on Wayland requires wl-paste".into())
            })?;
            run_bounded(
                &wl_paste,
                ["--primary", "--no-newline"],
                timeout,
                MAX_SELECTED_TEXT_BYTES,
            )?
        } else if let Some(xclip) = find_fixed_tool("xclip") {
            run_bounded(
                &xclip,
                ["-o", "-selection", "primary"],
                timeout,
                MAX_SELECTED_TEXT_BYTES,
            )?
        } else if let Some(xsel) = find_fixed_tool("xsel") {
            run_bounded(&xsel, ["-o", "-p"], timeout, MAX_SELECTED_TEXT_BYTES)?
        } else {
            return Err(PlatformError::Unsupported(
                "primary selection on X11 requires xclip or xsel".into(),
            ));
        };

        if !out.status.success() {
            return Err(PlatformError::Failed("no text selected".into()));
        }
        let text = String::from_utf8(out.stdout)
            .map_err(|_| PlatformError::Failed("selected text is not valid UTF-8".into()))?;
        if text.is_empty() {
            return Err(PlatformError::Failed("no text selected".into()));
        }
        Ok(text)
    }

    pub fn selected_finder_items(profile: OsProfile) -> Result<Vec<PathBuf>, PlatformError> {
        let timeout = Duration::from_millis(1500);
        let is_wayland = matches!(
            profile,
            OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome
        );

        let out = if is_wayland {
            let wl_paste = find_fixed_tool("wl-paste").ok_or_else(|| {
                PlatformError::Unsupported(
                    "reading clipboard file URIs on Wayland requires wl-paste".into(),
                )
            })?;
            run_bounded(
                &wl_paste,
                ["--type", "text/uri-list", "--no-newline"],
                timeout,
                MAX_SELECTED_TEXT_BYTES,
            )?
        } else {
            let xclip = find_fixed_tool("xclip").ok_or_else(|| {
                PlatformError::Unsupported(
                    "reading clipboard file URIs on X11 requires xclip".into(),
                )
            })?;
            run_bounded(
                &xclip,
                ["-o", "-selection", "clipboard", "-target", "text/uri-list"],
                timeout,
                MAX_SELECTED_TEXT_BYTES,
            )?
        };

        if !out.status.success() {
            // Clipboard does not currently offer text/uri-list.
            return Ok(Vec::new());
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        Ok(parse_file_uri_list(&raw))
    }

    pub fn app_menu_items() -> Result<Vec<AppMenuItem>, PlatformError> {
        Err(PlatformError::Unsupported(APPMENU_UNSUPPORTED_MSG.into()))
    }

    pub fn invoke_app_menu_item(_path: &[String]) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(APPMENU_UNSUPPORTED_MSG.into()))
    }

    enum PortalPickError {
        Unavailable,
        Cancelled,
        Failed(String),
    }

    fn pick_color_via_portal(timeout: Duration) -> Result<String, PortalPickError> {
        use std::collections::HashMap;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::mpsc;
        use zbus::blocking::{Connection, Proxy};
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("aerocast-portal-color".into())
            .spawn(move || {
                let res = (|| -> Result<String, PortalPickError> {
                    let bus = Connection::session().map_err(|_| PortalPickError::Unavailable)?;
                    let unique = bus
                        .unique_name()
                        .ok_or(PortalPickError::Unavailable)?
                        .as_str()
                        .trim_start_matches(':')
                        .replace('.', "_");
                    let token = format!(
                        "aerocast_pick_{}_{}",
                        std::process::id(),
                        COUNTER.fetch_add(1, Ordering::Relaxed)
                    );
                    let req_path =
                        format!("/org/freedesktop/portal/desktop/request/{unique}/{token}");
                    let req_proxy = Proxy::new(
                        &bus,
                        "org.freedesktop.portal.Desktop",
                        req_path.as_str(),
                        "org.freedesktop.portal.Request",
                    )
                    .map_err(|_| PortalPickError::Unavailable)?;
                    let mut responses = req_proxy
                        .receive_signal("Response")
                        .map_err(|_| PortalPickError::Unavailable)?;

                    let screenshot = Proxy::new(
                        &bus,
                        "org.freedesktop.portal.Desktop",
                        "/org/freedesktop/portal/desktop",
                        "org.freedesktop.portal.Screenshot",
                    )
                    .map_err(|_| PortalPickError::Unavailable)?;

                    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
                    options.insert("handle_token", Value::from(token.as_str()));
                    let _handle: OwnedObjectPath = screenshot
                        .call("PickColor", &("", options))
                        .map_err(|_| PortalPickError::Unavailable)?;

                    let signal = responses.next().ok_or_else(|| {
                        PortalPickError::Failed("portal closed without response".into())
                    })?;
                    let (code, mut results): (u32, HashMap<String, OwnedValue>) =
                        signal.body().deserialize().map_err(|e| {
                            PortalPickError::Failed(format!("invalid portal response: {e}"))
                        })?;
                    if code == 1 {
                        return Err(PortalPickError::Cancelled);
                    }
                    if code != 0 {
                        return Err(PortalPickError::Failed(format!(
                            "portal color picker failed (code {code})"
                        )));
                    }
                    let color_val = results.remove("color").ok_or_else(|| {
                        PortalPickError::Failed("portal response missing color".into())
                    })?;
                    let (r, g, b): (f64, f64, f64) = color_val.try_into().map_err(|e| {
                        PortalPickError::Failed(format!("invalid portal color tuple: {e}"))
                    })?;
                    format_portal_rgb(r, g, b).map_err(|e| PortalPickError::Failed(e.to_string()))
                })();
                let _ = tx.try_send(res);
            })
            .map_err(|e| PortalPickError::Failed(format!("spawn failed: {e}")))?;

        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(_) => Err(PortalPickError::Failed("color picker timed out".into())),
        }
    }

    pub fn pick_screen_color(profile: OsProfile) -> Result<String, PlatformError> {
        let timeout = Duration::from_secs(60);

        match pick_color_via_portal(timeout) {
            Ok(hex) => return Ok(hex),
            Err(PortalPickError::Cancelled) => {
                return Err(PlatformError::Failed("cancelled".into()));
            }
            Err(PortalPickError::Failed(msg)) => return Err(PlatformError::Failed(msg)),
            Err(PortalPickError::Unavailable) => {}
        }

        let is_wayland = matches!(
            profile,
            OsProfile::LinuxWaylandLayerShell | OsProfile::LinuxWaylandGnome
        );
        let candidates: &[(&str, &[&str])] = if is_wayland {
            &[
                ("hyprpicker", &["-n"]),
                ("xcolor", &[]),
                ("grabc", &[]),
            ]
        } else {
            &[
                ("xcolor", &[]),
                ("grabc", &[]),
                ("hyprpicker", &["-n"]),
            ]
        };

        for &(bin, args) in candidates {
            if let Some(tool) = find_fixed_tool(bin) {
                let out = run_bounded(&tool, args, timeout, 4096)?;
                if !out.status.success() {
                    return Err(PlatformError::Failed("cancelled".into()));
                }
                let raw = String::from_utf8_lossy(&out.stdout);
                return parse_color_output(&raw);
            }
        }

        Err(PlatformError::Unsupported(
            "screen color picker requires xdg-desktop-portal, hyprpicker, xcolor, or grabc".into(),
        ))
    }

    pub fn trash_paths(paths: &[PathBuf]) -> Result<(), PlatformError> {
        if paths.is_empty() {
            return Ok(());
        }
        let home = dirs::home_dir();
        let validated = validate_trash_paths(paths, home.as_deref())?;

        if let Some(gio) = find_fixed_tool("gio") {
            let mut args: Vec<&OsStr> = Vec::with_capacity(2 + validated.len());
            args.push(OsStr::new("trash"));
            args.push(OsStr::new("--"));
            for p in &validated {
                args.push(p.as_os_str());
            }
            let out = run_bounded(&gio, args, Duration::from_secs(15), 4096)?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(PlatformError::Failed(format!(
                    "gio trash failed: {}",
                    err.trim()
                )));
            }
            return Ok(());
        }

        let trash_root = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("Trash"))
            .or_else(|| home.map(|h| h.join(".local/share/Trash")))
            .ok_or_else(|| PlatformError::Failed("cannot resolve XDG Trash directory".into()))?;
        move_to_xdg_trash_in_dir(&validated, &trash_root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sys_class_power_supply_batteries() {
        let dir = tempfile::tempdir().unwrap();
        let bat0 = dir.path().join("BAT0");
        fs::create_dir(&bat0).unwrap();
        fs::write(bat0.join("capacity"), "76\n").unwrap();
        fs::write(bat0.join("status"), "Discharging\n").unwrap();
        assert_eq!(
            read_battery_status_from_dir(dir.path()).unwrap(),
            "76% (Discharging)"
        );

        let bat1 = dir.path().join("BAT1");
        fs::create_dir(&bat1).unwrap();
        fs::write(bat1.join("capacity"), "100\n").unwrap();
        fs::write(bat1.join("status"), "Full\n").unwrap();
        assert_eq!(
            read_battery_status_from_dir(dir.path()).unwrap(),
            "BAT0: 76% (Discharging), BAT1: 100% (Full)"
        );

        // AC-only desktop (no BAT*)
        let ac_dir = tempfile::tempdir().unwrap();
        let ac0 = ac_dir.path().join("AC0");
        fs::create_dir(&ac0).unwrap();
        fs::write(ac0.join("online"), "1\n").unwrap();
        assert_eq!(
            read_battery_status_from_dir(ac_dir.path()).unwrap(),
            "AC Power (no battery)"
        );

        // Empty directory
        let empty = tempfile::tempdir().unwrap();
        assert!(read_battery_status_from_dir(empty.path()).is_err());

        // Invalid capacity (> 100) ignored
        let bad = tempfile::tempdir().unwrap();
        let bad_bat = bad.path().join("BAT0");
        fs::create_dir(&bad_bat).unwrap();
        fs::write(bad_bat.join("capacity"), "250\n").unwrap();
        assert!(read_battery_status_from_dir(bad.path()).is_err());
    }

    #[test]
    fn parses_lsblk_removable_disks_only() {
        let raw = "\
nvme0n1 0 
nvme0n1p1 0 /boot/efi
nvme0n1p2 0 /
sda 1 
sda1 1 /run/media/user/MY\\x20USB
sdb1 1 /mnt/backup
sdc1 1 [SWAP]
sdd1 1 /
sr0 1 /run/media/user/DVD
";
        assert_eq!(
            parse_lsblk_removable_disks(raw),
            vec![
                "/mnt/backup",
                "/run/media/user/DVD",
                "/run/media/user/MY USB",
            ]
        );
        assert!(parse_lsblk_removable_disks("").is_empty());
    }

    #[test]
    fn decodes_file_uri_list_safely() {
        let raw = "\
# comment line
file:///home/alice/My%20Doc.pdf\r\n
file://localhost/tmp/caf%C3%A9.txt\n
file:///home/alice/My%20Doc.pdf\n
file://remote-host/share/secret.txt\n
https://example.com/file.txt\n
file:///tmp/bad%00null.txt\n
file:///tmp/bad%ZZhex.txt\n
file:///tmp/bad%0Anewline.txt\n
";
        assert_eq!(
            parse_file_uri_list(raw),
            vec![
                PathBuf::from("/home/alice/My Doc.pdf"),
                PathBuf::from("/tmp/café.txt"),
            ]
        );
    }

    #[test]
    fn parses_and_normalizes_all_color_formats() {
        assert_eq!(parse_color_output("#ff8800\n").unwrap(), "#FF8800");
        assert_eq!(parse_color_output("#1a2b3c").unwrap(), "#1A2B3C");
        assert_eq!(parse_color_output("#f80").unwrap(), "#FF8800");
        assert_eq!(parse_color_output("#112233ff").unwrap(), "#112233");
        assert_eq!(parse_color_output("rgb(255, 128, 0)").unwrap(), "#FF8000");
        assert_eq!(parse_color_output("RGB(0, 16, 255)").unwrap(), "#0010FF");
        assert_eq!(
            parse_color_output("rgba(12, 34, 56, 0.5)").unwrap(),
            "#0C2238"
        );
        assert_eq!(parse_color_output("(1.0, 0.5, 0.0)").unwrap(), "#FF8000");
        assert_eq!(parse_color_output("<(0.0, 1.0, 0.5)>").unwrap(), "#00FF80");
        assert_eq!(format_portal_rgb(0.0, 0.0, 0.0).unwrap(), "#000000");
        assert_eq!(format_portal_rgb(1.0, 1.0, 1.0).unwrap(), "#FFFFFF");

        assert!(parse_color_output("rgb(256, 0, 0)").is_err());
        assert!(parse_color_output("(1.5, 0.0, 0.0)").is_err());
        assert!(parse_color_output("(-0.1, 0.0, 0.0)").is_err());
        assert!(format_portal_rgb(f64::NAN, 0.0, 0.0).is_err());
        assert!(parse_color_output("not-a-color").is_err());
        assert!(parse_color_output("").is_err());
    }

    #[test]
    fn rejects_unsafe_trash_targets_and_moves_to_xdg_trash() {
        let home = Path::new("/home/alice");
        assert!(validate_trash_path_safety(Path::new("/"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/."), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("///"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/home/alice"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/home/alice/"), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("/home/alice/."), Some(home)).is_err());
        assert!(validate_trash_path_safety(Path::new("relative.txt"), Some(home)).is_err());
        assert!(
            validate_trash_path_safety(Path::new("/home/alice/../etc/passwd"), Some(home)).is_err()
        );
        assert!(
            validate_trash_path_safety(Path::new("/home/alice/Downloads/note.txt"), Some(home))
                .is_ok()
        );

        // Verify XDG Trash fallback moves a real temp file and writes valid `.trashinfo`.
        let work = tempfile::tempdir().unwrap();
        let src = work.path().join("hello world.txt");
        fs::write(&src, "safe trash payload").unwrap();
        let trash_root = work.path().join("Trash");

        move_to_xdg_trash_in_dir(std::slice::from_ref(&src), &trash_root).unwrap();
        assert!(!src.exists());
        let trashed = trash_root.join("files/hello world.txt");
        assert_eq!(fs::read_to_string(&trashed).unwrap(), "safe trash payload");
        let info = fs::read_to_string(trash_root.join("info/hello world.txt.trashinfo")).unwrap();
        assert!(info.starts_with("[Trash Info]\nPath="));
        assert!(info.contains("hello%20world.txt"));
        assert!(info.contains("DeletionDate="));
    }

    #[test]
    fn fixed_tool_lookup_rejects_paths_and_empty() {
        assert!(find_fixed_tool("").is_none());
        assert!(find_fixed_tool("/bin/sh").is_none());
        assert!(find_fixed_tool("../sh").is_none());
    }
}
