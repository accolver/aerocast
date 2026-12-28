use super::*;
use cast_platform::OsProfile;
use std::path::Path;
use std::process::Stdio;

const MAC: &str = "/usr/bin/osascript";

fn linux_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .map(|base| Path::new(base).join(name))
        .find(|path| path.is_file())
}

pub(super) fn supported(profile: OsProfile) -> bool {
    match profile {
        OsProfile::Macos => Path::new(MAC).is_file(),
        OsProfile::LinuxX11 => linux_tool("xdotool").is_some() && linux_tool("xprop").is_some(),
        _ => false,
    }
}

// Fire-and-forget helper: never pipes stdout so a descendant or chatty binary cannot block exit.
fn run_silent(program: &Path, args: &[&str], active: &dyn Fn() -> bool) -> bool {
    if !active() {
        return false;
    }
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if active() && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

// Bounded non-blocking stdout reader: fails closed on stalled desktop, oversized output,
// grandchild holding stdout open after exit, cancellation, or nonzero exit.
#[cfg(unix)]
fn run_output(program: &Path, args: &[&str], active: &dyn Fn() -> bool) -> Option<String> {
    use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
    use std::io::{ErrorKind, Read};

    const MAX_OUTPUT: usize = 16 * 1024;
    if !active() {
        return None;
    }
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    let result = (|| {
        let mut out = child.stdout.take()?;
        fcntl_getfl(&out)
            .and_then(|f| fcntl_setfl(&out, f | OFlags::NONBLOCK))
            .ok()?;
        let until = Instant::now() + Duration::from_secs(2);
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        let mut exited = false;
        let mut eof = false;
        loop {
            if !active() || Instant::now() >= until {
                return None;
            }
            if !exited && let Some(status) = child.try_wait().ok()? {
                if !status.success() {
                    return None;
                }
                exited = true;
            }
            if !eof {
                match out.read(&mut buf) {
                    Ok(0) => eof = true,
                    Ok(n) => {
                        if bytes.len() + n > MAX_OUTPUT {
                            return None;
                        }
                        bytes.extend_from_slice(&buf[..n]);
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if exited {
                            return None;
                        }
                    }
                    Err(_) => return None,
                }
            }
            if exited && eof {
                return String::from_utf8(bytes).ok();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(not(unix))]
fn run_output(_program: &Path, _args: &[&str], _active: &dyn Fn() -> bool) -> Option<String> {
    None
}

pub(super) fn notify(message: &str) {
    #[cfg(target_os = "macos")]
    let ok = run_silent(
        Path::new(MAC),
        &[
            "-e",
            "on run argv\n display notification (item 1 of argv) with title \"AeroCast\"\nend run",
            "--",
            message,
        ],
        &|| true,
    );
    #[cfg(all(unix, not(target_os = "macos")))]
    let ok = linux_tool("notify-send").is_some_and(|tool| {
        run_silent(
            &tool,
            &["-a", "AeroCast", "--", "AeroCast", message],
            &|| true,
        )
    });
    #[cfg(not(unix))]
    let _ = message;
    #[cfg(unix)]
    if !ok {
        tracing::warn!("Focus desktop notification unavailable");
    }
}

fn active_window(xdo: &Path, active: &dyn Fn() -> bool) -> Option<u32> {
    run_output(xdo, &["getactivewindow"], active)?
        .trim()
        .parse()
        .ok()
        .filter(|id| *id != 0)
}

fn window_class(output: &str) -> Option<&str> {
    let (_, class) = output
        .trim_end()
        .strip_prefix("WM_CLASS(STRING) = \"")?
        .strip_suffix('"')?
        .split_once("\", \"")?;
    Some(class)
}

pub(super) fn hide_matching(
    backend: &dyn PlatformBackend,
    apps: &[String],
    active: &dyn Fn() -> bool,
) {
    if !active() {
        return;
    }
    match backend.profile() {
        OsProfile::Macos => {
            let Some(app) = backend.frontmost_app() else {
                return;
            };
            if app.pid == 0 || app.pid == std::process::id() || !apps.contains(&app.app_id) {
                return;
            }
            // Recheck the foreground PID and bundle identifier in AppKit.
            const HIDE: &str = r#"ObjC.import("AppKit");
                function run(argv) {
                    const app = $.NSWorkspace.sharedWorkspace.frontmostApplication;
                    if (app.processIdentifier === Number(argv[0]) &&
                        ObjC.unwrap(app.bundleIdentifier) === argv[1]) app.hide;
                }"#;
            run_silent(
                Path::new(MAC),
                &[
                    "-l",
                    "JavaScript",
                    "-e",
                    HIDE,
                    "--",
                    &app.pid.to_string(),
                    &app.app_id,
                ],
                active,
            );
        }
        OsProfile::LinuxX11 => {
            let (Some(xdo), Some(xprop)) = (linux_tool("xdotool"), linux_tool("xprop")) else {
                return;
            };
            let Some(id) = active_window(&xdo, active) else {
                return;
            };
            let window = id.to_string();
            let Some(property) = run_output(&xprop, &["-id", &window, "WM_CLASS"], active) else {
                return;
            };
            if window_class(&property).is_some_and(|class| apps.iter().any(|app| app == class))
                && active_window(&xdo, active) == Some(id)
            {
                run_silent(&xdo, &["windowminimize", &window], active);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[test]
fn only_match_the_x11_class_field() {
    assert_eq!(
        window_class("WM_CLASS(STRING) = \"discord\", \"Discord\"\n"),
        Some("Discord")
    );
    assert_eq!(
        window_class("WM_CLASS(STRING) = \"google-chrome\", \"Google Chrome\"\n"),
        Some("Google Chrome")
    );
    assert_eq!(window_class("WM_CLASS: not found."), None);
}
