use super::*;
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, Permissions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;
const CANCELLED: &str = "Screenshot cancelled or screen access denied";
const STORAGE: &str = "Cannot create private screenshot file";
const OCR_FAILED: &str = "Could not recognize text locally";

// Never reuse a directory or overwrite an existing file, even after a crash.
struct Scratch(PathBuf);

impl Scratch {
    fn create(parent: &Path) -> Result<Self> {
        if !parent.is_absolute() {
            return Err(STORAGE);
        }
        for _ in 0..8 {
            let mut rand = [0u8; 8];
            getrandom::fill(&mut rand).map_err(|_| STORAGE)?;
            let mut suffix = String::with_capacity(16);
            for b in rand {
                let _ = write!(&mut suffix, "{b:02x}");
            }
            let dir = parent.join(format!(".aerocast-{}-{suffix}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(STORAGE),
            }
        }
        Err(STORAGE)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn check(backend: &dyn PlatformBackend, cancelled: &dyn Fn() -> bool) -> Result<()> {
    if cancelled() || backend.is_session_locked() {
        Err(CANCELLED)
    } else {
        Ok(())
    }
}

pub(super) fn execute(
    backend: &dyn PlatformBackend,
    id: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<PluginActionOutcome> {
    let profile = backend.profile();
    let mut editor = (id == "annotate").then(|| editor(profile)).transpose()?;
    let mut recognizer = (id == "ocr").then(|| recognizer(profile)).transpose()?;
    let parent = if recognizer.is_some() {
        std::env::temp_dir()
    } else {
        let pictures = dirs::picture_dir()
            .or_else(|| dirs::home_dir().map(|p| p.join("Pictures")))
            .ok_or(STORAGE)?;
        let destination = pictures.join("AeroCast");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&destination)
            .map_err(|_| STORAGE)?;
        destination
    };
    let scratch = Scratch::create(&parent)?;
    let png = scratch.0.join("capture.png");
    // Give the compositor a few frames after the daemon publishes Hidden.
    std::thread::sleep(Duration::from_millis(200));
    check(backend, cancelled)?;
    let mut command = capture(profile, id != "screen", cancelled)?;
    check(backend, cancelled)?;
    run_silent(command.arg(&png), cancelled, CANCELLED)?;
    check(backend, cancelled)?;
    let meta = fs::symlink_metadata(&png).map_err(|_| CANCELLED)?;
    if !meta.is_file() || !(24..=64 * 1024 * 1024).contains(&meta.len()) {
        return Err("Missing or oversized screenshot");
    }
    let mut signature = [0; 8];
    fs::File::open(&png)
        .and_then(|mut f| f.read_exact(&mut signature))
        .map_err(|_| CANCELLED)?;
    if &signature != b"\x89PNG\r\n\x1a\n" {
        return Err("Invalid screenshot");
    }
    if let Some(ref mut ocr) = recognizer {
        ocr.arg(&png);
        if profile != OsProfile::Macos {
            ocr.arg("stdout");
        }
        let text = run(ocr, cancelled, OCR_FAILED)?;
        check(backend, cancelled)?;
        return clipboard(profile, text);
    }
    fs::set_permissions(&png, Permissions::from_mode(0o600)).map_err(|_| STORAGE)?;
    let name = format!(
        "Screenshot {}.png",
        jiff::Zoned::now().strftime("%Y-%m-%d %H.%M.%S%.9f")
    );
    let saved = parent.join(name);
    check(backend, cancelled)?;
    persist_private(&png, &saved)?;
    if let Some(ref mut editor) = editor {
        check(backend, cancelled)?;
        let mut child = editor
            .arg(&saved)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Screenshot saved, but the editor could not start")?;
        // An editor can stay open indefinitely; don't occupy the actions lane.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(PluginActionOutcome::Done {
        hide_overlay: false,
        hud: Some("Screenshot saved in Pictures/AeroCast".into()),
        toast: None,
    })
}

pub(super) fn ocr_png_bytes(
    backend: &dyn PlatformBackend,
    png_bytes: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    check(backend, cancelled)?;
    if !(24..=64 * 1024 * 1024).contains(&png_bytes.len()) || !png_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Invalid PNG image");
    }
    let profile = backend.profile();
    let mut ocr = recognizer(profile)?;
    let scratch = Scratch::create(&std::env::temp_dir())?;
    let png = scratch.0.join("clipboard.png");
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&png)
        .map_err(|_| STORAGE)?;
    std::io::Write::write_all(&mut file, png_bytes).map_err(|_| STORAGE)?;
    drop(file);
    check(backend, cancelled)?;
    ocr.arg(&png);
    if profile != OsProfile::Macos {
        ocr.arg("stdout");
    }
    let mut text = run(&mut ocr, cancelled, OCR_FAILED)?;
    check(backend, cancelled)?;
    if text.trim().is_empty() || text.contains('\0') {
        return Err("No readable text found");
    }
    text.truncate(text.trim_end().len());
    Ok(text)
}

fn clipboard(profile: OsProfile, mut text: String) -> Result<PluginActionOutcome> {
    if text.trim().is_empty() || text.contains('\0') {
        return Err("No readable text found");
    }
    text.truncate(text.trim_end().len());
    Ok(PluginActionOutcome::CopyToClipboard {
        text,
        concealed: profile == OsProfile::Macos,
        hide_overlay: false,
        hud: Some("Recognized text sent to clipboard".into()),
    })
}

// Fixed locations, never an executable from the query, payload or working directory.
fn tool(name: &str) -> Option<Command> {
    ["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"]
        .iter()
        .map(|base| Path::new(base).join(name))
        .find(|path| path.is_file())
        .map(Command::new)
}

fn capture(profile: OsProfile, region: bool, cancelled: &dyn Fn() -> bool) -> Result<Command> {
    match profile {
        OsProfile::Macos => {
            let mut cmd = Command::new("/usr/sbin/screencapture");
            cmd.args(["-x", "-t", "png", if region { "-i" } else { "-m" }]);
            return Ok(cmd);
        }
        OsProfile::LinuxX11 => {
            if let Some(mut cmd) = tool("maim") {
                if region {
                    cmd.arg("-s");
                }
                return Ok(cmd);
            }
        }
        OsProfile::LinuxWaylandLayerShell => {
            if let Some(mut cmd) = tool("grim") {
                if region {
                    let mut slurp = tool("slurp").ok_or("Install slurp to select a region")?;
                    let area = run(&mut slurp, cancelled, CANCELLED)?;
                    let area = area.trim();
                    if area.is_empty()
                        || area.len() > 80
                        || !area
                            .bytes()
                            .all(|b| b.is_ascii_digit() || b" ,-x".contains(&b))
                    {
                        return Err(CANCELLED);
                    }
                    cmd.args(["-g", area]);
                }
                return Ok(cmd);
            }
        }
        OsProfile::LinuxWaylandGnome => {}
        OsProfile::Windows => return Err("Screen capture unavailable"),
    }
    let mut cmd = tool("gnome-screenshot")
        .ok_or("Install gnome-screenshot, maim (X11), or grim and slurp (Wayland)")?;
    if region {
        cmd.arg("-a");
    }
    cmd.arg("-f");
    Ok(cmd)
}

fn editor(profile: OsProfile) -> Result<Command> {
    if profile == OsProfile::Macos {
        let mut cmd = Command::new("/usr/bin/open");
        cmd.args(["-b", "com.apple.Preview"]);
        return Ok(cmd);
    }
    if profile != OsProfile::LinuxX11
        && let Some(mut cmd) = tool("swappy")
    {
        cmd.arg("-f");
        return Ok(cmd);
    }
    tool("ksnip").ok_or("Install ksnip or Wayland swappy to annotate screenshots")
}

fn recognizer(profile: OsProfile) -> Result<Command> {
    if profile != OsProfile::Macos {
        return tool("tesseract").ok_or("Install Tesseract and English language data for OCR");
    }
    // Static JXA bridge to Vision. Only the generated image path is passed as argv.
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args([
        "-l",
        "JavaScript",
        "-e",
        r#"
ObjC.import('Vision');
function run(argv) {
    const url = $.NSURL.fileURLWithPath(argv[0]);
    const request = $.VNRecognizeTextRequest.alloc.init;
    const handler = $.VNImageRequestHandler.alloc.initWithURLOptions(url, $({}));
    if (!handler.performRequestsError($([request]), null)) throw Error('OCR failed');
    const lines = [];
    for (let i = 0; i < request.results.count; i++) {
        const candidates = request.results.objectAtIndex(i).topCandidates(1);
        if (candidates.count) lines.push(ObjC.unwrap(candidates.firstObject.string));
    }
    return lines.join('\n');
}"#,
    ]);
    Ok(cmd)
}

fn persist_private(src: &Path, dst: &Path) -> Result<()> {
    match fs::hard_link(src, dst) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::Unsupported | ErrorKind::CrossesDevices | ErrorKind::PermissionDenied
            ) =>
        {
            copy_private(src, dst)
        }
        Err(_) => Err(STORAGE),
    }
}

fn copy_private(src: &Path, dst: &Path) -> Result<()> {
    let mut reader = fs::File::open(src).map_err(|_| STORAGE)?;
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(|_| STORAGE)?;
    if std::io::copy(&mut reader, &mut writer)
        .and_then(|_| writer.sync_all())
        .is_err()
    {
        drop(writer);
        let _ = fs::remove_file(dst);
        return Err(STORAGE);
    }
    Ok(())
}

// Drain bounded stdout without blocking on a picker or leaking OCR into diagnostics.
fn run(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    failure: &'static str,
) -> Result<String> {
    run_inner(command, cancelled, failure, true)
}

fn run_silent(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    failure: &'static str,
) -> Result<()> {
    run_inner(command, cancelled, failure, false).map(|_| ())
}

fn run_inner(
    command: &mut Command,
    cancelled: &dyn Fn() -> bool,
    failure: &'static str,
    pipe_stdout: bool,
) -> Result<String> {
    if cancelled() {
        return Err(CANCELLED);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(if pipe_stdout {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|_| failure)?;
    let result = (|| {
        let mut out = if pipe_stdout {
            let out = child.stdout.take().ok_or(failure)?;
            fcntl_getfl(&out)
                .and_then(|f| fcntl_setfl(&out, f | OFlags::NONBLOCK))
                .map_err(|_| failure)?;
            Some(out)
        } else {
            None
        };
        let start = Instant::now();
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        loop {
            if cancelled() {
                return Err(CANCELLED);
            }
            if start.elapsed() > Duration::from_secs(90) {
                return Err("Screenshot action timed out");
            }
            let status = child.try_wait().map_err(|_| failure)?;
            if let Some(out) = out.as_mut() {
                match out.read(&mut buf) {
                    Ok(0) => {
                        if let Some(status) = status {
                            if !status.success() {
                                return Err(failure);
                            }
                            return String::from_utf8(bytes).map_err(|_| failure);
                        }
                    }
                    Ok(n) => {
                        if bytes.len() + n > 256 * 1024 {
                            return Err("Screenshot tool output too large");
                        }
                        bytes.extend_from_slice(&buf[..n]);
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == ErrorKind::WouldBlock && status.is_none() => {}
                    Err(_) => return Err(failure),
                }
            } else if let Some(status) = status {
                if !status.success() {
                    return Err(failure);
                }
                return Ok(String::new());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_region_never_defaults_to_full_display() {
        let region = capture(OsProfile::Macos, true, &|| false).unwrap();
        assert!(region.get_args().any(|arg| arg == "-i"));
        assert!(!region.get_args().any(|arg| arg == "-m"));
        let screen = capture(OsProfile::Macos, false, &|| false).unwrap();
        assert!(screen.get_args().any(|arg| arg == "-m"));
    }

    #[test]
    fn scratch_is_private_and_removed_even_with_files() {
        let tmp = tempfile::tempdir().unwrap();
        let scratch = Scratch::create(tmp.path()).unwrap();
        let dir = scratch.0.clone();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o077, 0);
        fs::write(dir.join("capture.png"), b"private").unwrap();
        drop(scratch);
        assert!(!dir.exists());
    }

    #[test]
    fn ocr_never_interprets_clipboard_envelopes_or_copies_blank_results() {
        assert!(clipboard(OsProfile::LinuxX11, "\0PNG forged".into()).is_err());
        assert!(clipboard(OsProfile::Macos, " \n".into()).is_err());
        assert!(
            matches!(clipboard(OsProfile::Macos, "a\nb\n".into()).unwrap(),
            PluginActionOutcome::CopyToClipboard { text, concealed: true, hide_overlay: false, .. } if text == "a\nb")
        );
    }

    #[test]
    fn cancellation_interrupts_a_silent_process() {
        let mut cmd = Command::new("/bin/sleep");
        cmd.arg("10");
        let start = Instant::now();
        assert_eq!(
            run(
                &mut cmd,
                &|| start.elapsed() > Duration::from_millis(30),
                OCR_FAILED
            ),
            Err(CANCELLED)
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn run_silent_ignores_noisy_stdout_and_copy_private_is_exclusive_0600() {
        let mut noisy = Command::new("/bin/sh");
        noisy.args(["-c", "printf 'noisy stdout\\n'"]);
        assert_eq!(run_silent(&mut noisy, &|| false, CANCELLED), Ok(()));

        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src.png");
        let dst = tmp.path().join("dst.png");
        fs::write(&src, b"\x89PNG\r\n\x1a\npayload").unwrap();
        copy_private(&src, &dst).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"\x89PNG\r\n\x1a\npayload");
        assert_eq!(dst.metadata().unwrap().permissions().mode() & 0o077, 0);
        // Must never overwrite an existing destination file.
        assert_eq!(copy_private(&src, &dst), Err(STORAGE));
    }
}
