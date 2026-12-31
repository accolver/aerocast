//! A fixed Windows PowerShell/.NET capture helper. Pixels travel over bounded pipes;
//! neither capture nor OCR uses the system clipboard as an intermediate buffer.
use super::*;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const PAINT: &str = r"C:\Windows\System32\mspaint.exe";
const TESSERACT: &str = r"C:\Program Files\Tesseract-OCR\tesseract.exe";
const DATA: &str = r"C:\Program Files\Tesseract-OCR\tessdata";
const CANCELLED: &str = "Screenshot cancelled or screen access denied";
const STORAGE: &str = "Could not save screenshot in Pictures/AeroCast";
const OCR_FAILED: &str = "Local OCR requires Tesseract with English data in Program Files";

pub(super) fn commands(exists: impl Fn(&str) -> bool) -> Vec<Capture> {
    if !exists(POWERSHELL) {
        return Vec::new();
    }
    COMMANDS
        .iter()
        .copied()
        .filter_map(|(id, title, subtitle)| {
            let subtitle = match id {
                "screen" => "Save the main display in Pictures/AeroCast and open the PNG",
                "region" => "Select an area on the main display to save in Pictures/AeroCast",
                "annotate" if exists(PAINT) => {
                    "Save a region of the main display and open it in Paint"
                }
                "ocr" if has_ocr(&exists) => subtitle,
                _ => return None,
            };
            Some((id, title, subtitle))
        })
        .collect()
}

fn has_ocr(exists: impl Fn(&str) -> bool) -> bool {
    exists(TESSERACT) && exists(&format!(r"{DATA}\eng.traineddata"))
}

fn helper(path: &'static str) -> Command {
    let mut cmd = Command::new(path);
    if let Some(parent) = Path::new(path).parent() {
        cmd.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW: no console in the capture.
    }
    cmd
}

fn capture(region: bool) -> Command {
    // Never interpolate query text, image bytes, paths, or payloads into PowerShell.
    const SCRIPT: &str = concat!(
        "$ErrorActionPreference = 'Stop'\n",
        "Add-Type -ReferencedAssemblies System.Drawing.dll,System.Windows.Forms.dll -TypeDefinition @'\n",
        include_str!("capture.cs"),
        "\n'@\n",
    );
    let invoke = if region {
        "[AeroCastCapture]::Run($true)"
    } else {
        "[AeroCastCapture]::Run($false)"
    };
    let mut cmd = helper(POWERSHELL);
    cmd.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-STA",
        "-Command",
    ])
    .arg(format!("{SCRIPT}{invoke}"));
    cmd
}

fn run(
    mut cmd: Command,
    input: Option<&[u8]>,
    cap: usize,
    cancelled: &dyn Fn() -> bool,
    failure: &'static str,
) -> Result<Zeroizing<Vec<u8>>> {
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| failure)?;
    runtime.block_on(async {
        if cancelled() {
            return Err(CANCELLED);
        }
        let mut child = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| failure)?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or(failure)?;
        let result = tokio::select! {
            result = async {
                let send = async {
                    if let (Some(mut stdin), Some(bytes)) = (stdin, input) {
                        stdin.write_all(bytes).await.map_err(|_| failure)?;
                    }
                    Ok(())
                };
                let receive = async {
                    let mut bytes = Zeroizing::new(Vec::new());
                    stdout.take(cap as u64 + 1).read_to_end(&mut bytes).await.map_err(|_| failure)?;
                    if bytes.len() > cap {
                        return Err("Screenshot tool output too large");
                    }
                    Ok(bytes)
                };
                let (_, bytes) = tokio::try_join!(send, receive)?;
                let status = child.wait().await.map_err(|_| failure)?;
                if !status.success() {
                    return Err(failure);
                }
                Ok(bytes)
            } => result,
            _ = tokio::time::sleep(Duration::from_secs(90)) => Err("Screenshot action timed out"),
            _ = async {
                while !cancelled() {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            } => Err(CANCELLED),
        };
        if child.id().is_some() {
            let _ = child.kill().await;
        }
        if cancelled() { Err(CANCELLED) } else { result }
    })
}

fn validate_png(bytes: &[u8]) -> Result<()> {
    if !(45..=MAX_PNG).contains(&bytes.len())
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB`\x82")
    {
        return Err("Invalid PNG image");
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 64 * 1024 * 1024 {
        return Err("Invalid PNG dimensions");
    }
    Ok(())
}

pub(super) fn ocr_png_bytes(
    backend: &dyn PlatformBackend,
    png: &[u8],
    cancelled: &dyn Fn() -> bool,
) -> Result<String> {
    validate_png(png)?;
    if !has_ocr(|path| Path::new(path).is_file()) {
        return Err(OCR_FAILED);
    }
    let mut cmd = helper(TESSERACT);
    cmd.args(["stdin", "stdout", "--tessdata-dir", DATA, "-l", "eng"]);
    let bytes = run(
        cmd,
        Some(png),
        MAX_TEXT,
        &|| cancelled() || backend.is_session_locked(),
        "Could not recognize text locally",
    )?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "Invalid OCR output")?
        .trim_end();
    if text.is_empty() || text.contains('\0') {
        return Err("No readable text found");
    }
    Ok(text.to_owned())
}

fn save(png: &[u8], path: &Path, cancelled: &dyn Fn() -> bool) -> Result<()> {
    let dir = path.parent().filter(|p| p.is_absolute()).ok_or(STORAGE)?;
    std::fs::create_dir_all(dir).map_err(|_| STORAGE)?;
    let mut file = tempfile::Builder::new()
        .prefix(".aerocast-")
        .tempfile_in(dir)
        .map_err(|_| STORAGE)?;
    file.write_all(png)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| STORAGE)?;
    if cancelled() {
        return Err(CANCELLED);
    }
    file.persist_noclobber(path).map_err(|_| STORAGE)?;
    Ok(())
}

pub(super) fn execute(
    backend: &dyn PlatformBackend,
    id: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<PluginActionOutcome> {
    let stopped = || cancelled() || backend.is_session_locked();
    if stopped() {
        return Err(CANCELLED);
    }
    if !commands(|p| Path::new(p).is_file())
        .iter()
        .any(|c| c.0 == id)
    {
        return Err("Screenshot tool unavailable");
    }
    // Let the launcher leave the compositor before sampling the screen.
    std::thread::sleep(Duration::from_millis(200));
    let png = run(capture(id != "screen"), None, MAX_PNG, &stopped, CANCELLED)?;
    if png.is_empty() {
        return Err(CANCELLED);
    }
    if id == "ocr" {
        let text = ocr_png_bytes(backend, &png, cancelled)?;
        return Ok(PluginActionOutcome::CopyToClipboard {
            text,
            concealed: false,
            hide_overlay: false,
            hud: Some("Recognized text sent to clipboard".into()),
        });
    }
    validate_png(&png)?;
    let saved = dirs::picture_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Pictures")))
        .ok_or(STORAGE)?
        .join("AeroCast")
        .join(format!(
            "Screenshot {}.png",
            jiff::Zoned::now().strftime("%Y-%m-%d %H.%M.%S%.9f")
        ));
    save(&png, &saved, &stopped)?;
    if stopped() {
        return Err(CANCELLED);
    }
    if id == "screen" {
        return Ok(PluginActionOutcome::OpenTarget {
            target: saved
                .to_str()
                .ok_or("Screenshot saved, but could not open preview")?
                .into(),
            hide_overlay: false,
        });
    }
    if id == "annotate" {
        let mut child = Command::new(PAINT)
            .arg(saved)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Screenshot saved, but Paint could not start")?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn only_available_windows_actions_can_be_dismissed_or_dispatched() {
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Windows);
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Windows),
            ..Default::default()
        });
        let mut plugin = Screenshots {
            backend: backend.clone(),
            gallery: gallery::Gallery::new(&cfg),
            commands: commands(|_| false),
        };
        let roots = plugin.root_items();
        assert_eq!(roots.len(), 1);
        let gallery = &roots[0];
        assert_eq!(gallery.actions.len(), 1);
        assert!(matches!(
            plugin.execute(&gallery.stable_key, "gallery", &gallery.payload, None),
            PluginActionOutcome::PushGrid { .. }
        ));

        plugin.commands = commands(|path| matches!(path, POWERSHELL | TESSERACT));
        let roots = plugin.root_items();
        assert_eq!(roots.len(), 3);
        for row in roots {
            assert!(
                !row.actions
                    .iter()
                    .any(|a| matches!(a.id.0.as_str(), "ocr" | "annotate"))
            );
            assert!(!plugin.dismiss_before_execute(&row.stable_key, "ocr", &row.payload));
            assert!(matches!(
                plugin.execute(&row.stable_key, "ocr", &row.payload, None),
                PluginActionOutcome::Error(_)
            ));
        }
        plugin.commands = commands(|_| true);
        assert_eq!(plugin.commands.len(), 4);
        assert!(plugin.dismiss_before_execute(&gallery.stable_key, "ocr", &gallery.payload));
        assert!(execute(backend.as_ref(), "screen", &|| true).is_err());
        *backend.locked.lock().unwrap() = true;
        assert!(execute(backend.as_ref(), "screen", &|| false).is_err());
    }

    #[test]
    fn region_is_never_launched_as_a_full_capture() {
        let picker = capture(true);
        assert_eq!(picker.get_program(), POWERSHELL);
        let script = picker.get_args().last().unwrap().to_str().unwrap();
        assert!(script.ends_with("::Run($true)"));
        assert!(!script.contains("::Run($false)"));
    }

    #[test]
    fn png_envelope_rejects_truncation_and_oversize_before_ocr() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        assert!(validate_png(&png).is_ok());
        assert!(validate_png(&png[..png.len() - 1]).is_err());
        png[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(validate_png(&png).is_err());
    }

    #[test]
    fn cancelled_saves_leave_no_file_and_success_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Screenshot.png");
        assert_eq!(save(b"cancelled", &path, &|| true), Err(CANCELLED));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        save(b"first", &path, &|| false).unwrap();
        assert_eq!(save(b"second", &path, &|| false), Err(STORAGE));
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn pipe_runner_cancels_silent_children_and_bounds_binary_io() {
        let data = vec![0x81; 160 * 1024];
        let copy = |cap| {
            run(
                Command::new("/bin/cat"),
                Some(&data),
                cap,
                &|| false,
                "failed",
            )
        };
        assert_eq!(*copy(data.len()).unwrap(), data);
        assert!(copy(1024).is_err());
        let mut sleep = Command::new("/bin/sleep");
        sleep.arg("5");
        let start = std::time::Instant::now();
        assert_eq!(
            run(
                sleep,
                None,
                32,
                &|| start.elapsed() > Duration::from_millis(50),
                "failed"
            )
            .unwrap_err(),
            CANCELLED
        );
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
