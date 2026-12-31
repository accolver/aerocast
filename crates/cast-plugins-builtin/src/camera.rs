//! Camera mirror preview and local camera device inspection.
use super::*;
use cast_platform::OsProfile;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

const ID: &str = "builtin.camera";
const LINUX_BIN_DIRS: &[&str] = &["/usr/bin", "/usr/local/bin", "/run/current-system/sw/bin"];
const LINUX_CAMERA_APPS: &[&str] = &["snapshot", "cheese", "guvcview", "kamoso"];
const MAX_PROBE_BYTES: usize = 64 * 1024;
const WINDOWS_CAMERA: &str = "uwp/Microsoft.WindowsCamera_8wekyb3d8bbwe!App";

struct Camera {
    backend: Arc<dyn PlatformBackend>,
    windows_camera: Option<InstalledApp>,
}

pub(super) fn plugin(
    config: &AeroCastConfig,
    backend: Arc<dyn PlatformBackend>,
) -> Box<dyn BuiltinPlugin> {
    // Match only the packaged app identity, never a similarly named shortcut.
    // This is application catalog discovery, not camera/device enumeration.
    let windows_camera = if backend.profile() == OsProfile::Windows && config.is_plugin_enabled(ID)
    {
        backend.discover_apps().ok().and_then(|apps| {
            apps.into_iter()
                .find(|app| app.app_id == WINDOWS_CAMERA && app.path.as_os_str().is_empty())
        })
    } else {
        None
    };
    Box::new(Camera {
        backend,
        windows_camera,
    })
}

/// Deduplicate Linux `/sys/class/video4linux/video*/name` entries in first-seen order.
pub(crate) fn parse_v4l_devices(entries: &[(&str, &str)]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut devices = Vec::new();
    for &(_dev, raw_name) in entries {
        let cleaned: String = raw_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let cleaned = cleaned.trim();
        if !cleaned.is_empty() && seen.insert(cleaned.to_owned()) {
            devices.push(cleaned.to_owned());
        }
    }
    devices
}

/// Parse `system_profiler SPCameraDataType` output into deduplicated camera names.
pub(crate) fn parse_macos_cameras(output: &str) -> Vec<String> {
    const IGNORED_KEYS: &[&str] = &[
        "Camera",
        "Model ID",
        "Unique ID",
        "Location ID",
        "Version",
        "Vendor ID",
        "Product ID",
        "System Information",
    ];
    let mut seen = HashSet::new();
    let mut devices = Vec::new();
    for line in output.lines() {
        let leading_ws = line.len() - line.trim_start().len();
        if leading_ws == 0 {
            continue;
        }
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_suffix(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty()
            || IGNORED_KEYS
                .iter()
                .any(|ignored| name.eq_ignore_ascii_case(ignored))
        {
            continue;
        }
        if seen.insert(name.to_owned()) {
            devices.push(name.to_owned());
        }
    }
    devices
}

fn find_linux_camera_app() -> Option<(&'static str, PathBuf)> {
    for &app in LINUX_CAMERA_APPS {
        for &dir in LINUX_BIN_DIRS {
            let candidate = Path::new(dir).join(app);
            if candidate.is_file() {
                return Some((app, candidate));
            }
        }
    }
    None
}

fn detect_linux_v4l_cameras() -> Vec<String> {
    let sysfs = Path::new("/sys/class/video4linux");
    let Ok(entries) = fs::read_dir(sysfs) else {
        return Vec::new();
    };
    let mut dev_names: Vec<String> = entries
        .take(128)
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| {
            name.strip_prefix("video")
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    dev_names.sort();

    let mut owned_pairs: Vec<(String, String)> = Vec::new();
    for dev in dev_names {
        let name_path = sysfs.join(&dev).join("name");
        let Ok(file) = fs::File::open(&name_path) else {
            continue;
        };
        let mut buf = String::new();
        if file.take(256).read_to_string(&mut buf).is_ok() {
            owned_pairs.push((dev, buf));
        }
    }
    let refs: Vec<(&str, &str)> = owned_pairs
        .iter()
        .map(|(d, n)| (d.as_str(), n.as_str()))
        .collect();
    parse_v4l_devices(&refs)
}

fn run_bounded_stdout(mut cmd: Command, cancelled: &dyn Fn() -> bool) -> Option<String> {
    use tokio::io::AsyncReadExt;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        if cancelled() {
            return None;
        }
        let mut cmd = tokio::process::Command::from(cmd);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = cmd.kill_on_drop(true).spawn().ok()?;
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|pid| rustix::process::Pid::from_raw(pid as i32));
        let stdout = child.stdout.take()?;
        let mut output = Vec::new();
        let mut reaped = false;
        let result = tokio::select! {
            res = async {
                let mut reader = stdout.take(MAX_PROBE_BYTES as u64 + 1);
                reader.read_to_end(&mut output).await.ok()?;
                if output.len() > MAX_PROBE_BYTES {
                    output.truncate(MAX_PROBE_BYTES);
                }
                let status = child.wait().await.ok()?;
                reaped = true;
                status.success().then(|| String::from_utf8_lossy(&output).into_owned())
            } => res,
            _ = tokio::time::sleep(Duration::from_secs(5)) => None,
            _ = async {
                while !cancelled() {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            } => None,
        };
        if !reaped && child.id().is_some() {
            #[cfg(unix)]
            if let Some(group) = group {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _ = child.kill().await;
        }
        result
    })
}

fn detect_cameras(profile: OsProfile, cancelled: &dyn Fn() -> bool) -> Vec<String> {
    if cancelled() {
        return Vec::new();
    }
    match profile {
        OsProfile::Macos => {
            let mut cmd = Command::new("/usr/sbin/system_profiler");
            cmd.arg("SPCameraDataType");
            run_bounded_stdout(cmd, cancelled)
                .map(|out| parse_macos_cameras(&out))
                .unwrap_or_default()
        }
        OsProfile::LinuxX11 | OsProfile::LinuxWaylandGnome | OsProfile::LinuxWaylandLayerShell => {
            detect_linux_v4l_cameras()
        }
        OsProfile::Windows => Vec::new(),
    }
}

fn spawn_detached(mut cmd: Command) -> std::io::Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn format_devices_markdown(devices: &[String], footer: Option<&str>) -> String {
    let mut md = String::from("# Detected Cameras\n\n");
    if devices.is_empty() {
        md.push_str("No camera devices detected.\n");
    } else {
        for device in devices {
            md.push_str(&format!("- {device}\n"));
        }
    }
    if let Some(note) = footer {
        md.push_str("\n---\n\n");
        md.push_str(note);
        md.push('\n');
    }
    md
}

fn root_entry(
    id: &str,
    title: &str,
    subtitle: &str,
    keywords: Vec<String>,
    profile: OsProfile,
) -> CatalogEntry {
    let mut actions = Vec::new();
    let mut add = |id: &str, title: &str| {
        actions.push(ActionNode {
            id: ActionId(id.into()),
            title: title.into(),
            shortcut: (id == "run").then(|| "Enter".into()),
            destructive: false,
            section: None,
        });
    };
    if profile == OsProfile::Windows {
        add("run", "Open Windows Camera");
    } else if id == "mirror" {
        add("run", "Open Camera Preview");
        add("list", "List Cameras");
    } else {
        add("run", "List Cameras");
        add("mirror", "Open Camera Preview");
    }
    if profile == OsProfile::Macos {
        add("privacy", "Open Camera Privacy Settings");
    }
    CatalogEntry {
        plugin_id: PluginId::new(ID),
        stable_key: StableCommandKey::new(ID, id),
        title: title.into(),
        subtitle: Some(subtitle.into()),
        keywords,
        category: "Camera".into(),
        priority: 8,
        icon: IconSpec::Symbol("camera".into()),
        actions,
        payload: BTreeMap::new(),
    }
}

impl BuiltinPlugin for Camera {
    fn manifest(&self) -> PluginManifest {
        let mut manifest = builtin_manifest(
            ID,
            "Camera",
            "Open camera mirror preview and inspect detected cameras",
            vec![
                CommandContribution {
                    id: "mirror".into(),
                    title: "Check Camera".into(),
                    subtitle: Some("Open camera mirror preview before meetings".into()),
                    mode: CommandMode::NoView,
                    keywords: vec![
                        "mirror".into(),
                        "webcam".into(),
                        "video".into(),
                        "meeting".into(),
                    ],
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
                CommandContribution {
                    id: "list".into(),
                    title: "List Cameras".into(),
                    subtitle: Some("Inspect detected camera devices".into()),
                    mode: CommandMode::View,
                    keywords: vec![
                        "camera".into(),
                        "webcam".into(),
                        "video".into(),
                        "devices".into(),
                    ],
                    prefix: None,
                    interval_secs: None,
                    arguments: vec![],
                    preferences: vec![],
                },
            ],
        );
        let tools: &[&str] = match self.backend.profile() {
            OsProfile::Macos => &["open", "system_profiler"],
            OsProfile::LinuxX11
            | OsProfile::LinuxWaylandGnome
            | OsProfile::LinuxWaylandLayerShell => LINUX_CAMERA_APPS,
            OsProfile::Windows => {
                manifest.description = "Preview your camera in the Windows Camera app".into();
                if self.windows_camera.is_none() {
                    manifest.commands.clear();
                    return manifest;
                }
                // Windows Camera manages device choice. Never probe devices during discovery.
                manifest.commands.retain(|cmd| cmd.id == "mirror");
                let camera = &mut manifest.commands[0];
                camera.title = "Open Windows Camera".into();
                camera.subtitle = Some("Preview your webcam in the Camera app".into());
                &[]
            }
        };
        manifest.capabilities.exec_binaries = tools.iter().map(|s| (*s).into()).collect();
        manifest
    }

    fn root_items(&self) -> Vec<CatalogEntry> {
        self.manifest()
            .commands
            .into_iter()
            .map(|cmd| {
                root_entry(
                    &cmd.id,
                    &cmd.title,
                    cmd.subtitle.as_deref().unwrap_or_default(),
                    cmd.keywords,
                    self.backend.profile(),
                )
            })
            .collect()
    }

    fn dismiss_before_execute(
        &self,
        key: &StableCommandKey,
        action: &str,
        payload: &BTreeMap<String, String>,
    ) -> bool {
        if !payload.is_empty() {
            return false;
        }
        if self.backend.profile() == OsProfile::Windows {
            return self.windows_preview(key, action);
        }
        matches!(
            (key.as_str(), action),
            ("builtin.camera:mirror", "run") | ("builtin.camera:list", "mirror")
        )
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
        if self.backend.is_session_locked() {
            return PluginActionOutcome::Error("Session locked".into());
        }
        if cancelled() {
            return PluginActionOutcome::Error("Camera action cancelled".into());
        }
        if key.plugin_id() != Some(ID) || !payload.is_empty() {
            return PluginActionOutcome::Error("Unknown camera action".into());
        }
        let profile = self.backend.profile();
        if profile == OsProfile::Windows && !self.windows_preview(key, action) {
            return PluginActionOutcome::Error("Windows Camera action unavailable".into());
        }
        match (key.command_id(), action) {
            (Some("mirror"), "run") | (Some("list"), "mirror") => {
                self.open_mirror(profile, cancelled)
            }
            (Some("list"), "run") | (Some("mirror"), "list") => {
                self.list_cameras(profile, cancelled)
            }
            (Some("list" | "mirror"), "privacy") if profile == OsProfile::Macos => {
                PluginActionOutcome::OpenTarget {
                    target:
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera"
                            .into(),
                    hide_overlay: true,
                }
            }
            _ => PluginActionOutcome::Error("Unknown camera command".into()),
        }
    }
}

impl Camera {
    fn windows_preview(&self, key: &StableCommandKey, action: &str) -> bool {
        self.windows_camera.is_some() && key.as_str() == "builtin.camera:mirror" && action == "run"
    }

    fn open_mirror(&self, profile: OsProfile, cancelled: &dyn Fn() -> bool) -> PluginActionOutcome {
        if self.backend.is_session_locked() || cancelled() {
            return PluginActionOutcome::Error("Camera action cancelled".into());
        }
        match profile {
            OsProfile::Macos => {
                let photo_booth = Path::new("/System/Applications/Photo Booth.app");
                if photo_booth.exists() {
                    let mut cmd = Command::new("/usr/bin/open");
                    cmd.args(["-a", "/System/Applications/Photo Booth.app"]);
                    match spawn_detached(cmd) {
                        Ok(()) => PluginActionOutcome::Done {
                            hide_overlay: true,
                            hud: Some("Opened Photo Booth".into()),
                            toast: None,
                        },
                        Err(_) => PluginActionOutcome::Error("Could not launch Photo Booth".into()),
                    }
                } else {
                    let devices = detect_cameras(profile, cancelled);
                    PluginActionOutcome::PushDetail {
                        title: "Camera Mirror Check".into(),
                        markdown: format_devices_markdown(
                            &devices,
                            Some(
                                "Photo Booth was not found at `/System/Applications/Photo Booth.app`.",
                            ),
                        ),
                        metadata: vec![
                            ("Platform".into(), "macOS".into()),
                            ("Devices".into(), devices.len().to_string()),
                        ],
                    }
                }
            }
            OsProfile::LinuxX11
            | OsProfile::LinuxWaylandGnome
            | OsProfile::LinuxWaylandLayerShell => {
                if let Some((app_name, bin_path)) = find_linux_camera_app() {
                    let cmd = Command::new(bin_path);
                    match spawn_detached(cmd) {
                        Ok(()) => PluginActionOutcome::Done {
                            hide_overlay: true,
                            hud: Some(format!("Opened {app_name}")),
                            toast: None,
                        },
                        Err(_) => {
                            PluginActionOutcome::Error(format!("Could not launch {app_name}"))
                        }
                    }
                } else {
                    let devices = detect_cameras(profile, cancelled);
                    PluginActionOutcome::PushDetail {
                        title: "Camera Mirror Check".into(),
                        markdown: format_devices_markdown(
                            &devices,
                            Some(
                                "No camera preview app found. Install `snapshot` (GNOME Camera), `cheese`, `guvcview`, or `kamoso` to open a live mirror preview.",
                            ),
                        ),
                        metadata: vec![
                            ("Platform".into(), "Linux".into()),
                            ("Devices".into(), devices.len().to_string()),
                        ],
                    }
                }
            }
            OsProfile::Windows => {
                match self
                    .windows_camera
                    .as_ref()
                    .and_then(|app| self.backend.launch_app(app).ok())
                {
                    Some(()) => PluginActionOutcome::Done {
                        hide_overlay: true,
                        hud: None,
                        toast: None,
                    },
                    None => PluginActionOutcome::Error("Could not open Windows Camera".into()),
                }
            }
        }
    }

    fn list_cameras(
        &self,
        profile: OsProfile,
        cancelled: &dyn Fn() -> bool,
    ) -> PluginActionOutcome {
        let devices = detect_cameras(profile, cancelled);
        if self.backend.is_session_locked() || cancelled() {
            return PluginActionOutcome::Error("Camera action cancelled".into());
        }
        PluginActionOutcome::PushDetail {
            title: "Detected Cameras".into(),
            markdown: format_devices_markdown(&devices, None),
            metadata: vec![
                ("Platform".into(), profile.family().into()),
                ("Devices".into(), devices.len().to_string()),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;

    #[test]
    fn parses_and_deduplicates_v4l_devices() {
        let entries = [
            ("video0", "Integrated Camera: Integrated C\n"),
            ("video1", "Integrated Camera: Integrated C\n"),
            ("video2", "   \n"),
            ("video3", "Logitech BRIO\r\n"),
            ("video4", "Logitech BRIO\n"),
        ];
        assert_eq!(
            parse_v4l_devices(&entries),
            vec!["Integrated Camera: Integrated C", "Logitech BRIO"]
        );
    }

    #[test]
    fn parses_and_deduplicates_macos_system_profiler_output() {
        let sample = "\
Camera:

    FaceTime HD Camera (Built-in):

      Model ID: AppleH13CamIn
      Unique ID: 0x8020000005ac8514

    Studio Display Camera:

      Model ID: UVC Camera VendorID_1452 ProductID_34068
      Unique ID: 0x0210000005ac8514

    Studio Display Camera:

      Model ID: Duplicate
";
        assert_eq!(
            parse_macos_cameras(sample),
            vec!["FaceTime HD Camera (Built-in)", "Studio Display Camera"]
        );
        assert!(parse_macos_cameras("Camera:\n").is_empty());
    }

    #[test]
    fn dismiss_before_execute_only_for_mirror() {
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::LinuxX11),
            ..Default::default()
        });
        let cfg = AeroCastConfig::default_for_profile(backend.profile());
        let p = plugin(&cfg, backend);
        let empty = BTreeMap::new();
        assert!(p.dismiss_before_execute(&StableCommandKey::new(ID, "mirror"), "run", &empty));
        assert!(!p.dismiss_before_execute(&StableCommandKey::new(ID, "list"), "run", &empty));
        assert!(!p.dismiss_before_execute(&StableCommandKey::new(ID, "mirror"), "other", &empty));
        assert!(p.dismiss_before_execute(&StableCommandKey::new(ID, "list"), "mirror", &empty));
        assert!(!p.dismiss_before_execute(&StableCommandKey::new(ID, "mirror"), "list", &empty));
    }

    #[test]
    fn windows_activates_only_the_installed_camera_package_on_explicit_request() {
        let backend = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Windows),
            ..Default::default()
        });
        let cfg = AeroCastConfig::default_for_profile(OsProfile::Windows);
        let mut app = InstalledApp {
            app_id: WINDOWS_CAMERA.into(),
            name: "Camera".into(),
            path: PathBuf::from(r"C:\Camera.lnk"),
            keywords: vec![],
        };
        backend.apps.lock().unwrap().push(app.clone());
        assert!(plugin(&cfg, backend.clone()).root_items().is_empty());
        app.path.clear();
        backend.apps.lock().unwrap().push(app);
        let camera = plugin(&cfg, backend.clone());
        let items = camera.root_items();
        assert_eq!(items.len(), 1);
        let key = &items[0].stable_key;
        assert_eq!(key.command_id(), Some("mirror"));
        assert_eq!(
            items[0]
                .actions
                .iter()
                .map(|a| a.id.0.as_str())
                .collect::<Vec<_>>(),
            ["run"]
        );
        let empty = BTreeMap::new();
        let forged = BTreeMap::from([("uri".into(), "other:".into())]);
        assert!(camera.dismiss_before_execute(key, "run", &empty));
        assert!(!camera.dismiss_before_execute(key, "run", &forged));
        assert!(!camera.dismiss_before_execute(key, "privacy", &empty));
        let stale = StableCommandKey::new(ID, "list");
        for outcome in [
            camera.execute(&stale, "mirror", &empty, None),
            camera.execute(key, "list", &empty, None),
            camera.execute(key, "run", &forged, None),
            camera.execute_cancellable(key, "run", &empty, None, &|| true),
        ] {
            assert!(matches!(outcome, PluginActionOutcome::Error(_)));
        }
        *backend.locked.lock().unwrap() = true;
        assert!(matches!(
            camera.execute(key, "run", &empty, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(backend.launched.lock().unwrap().is_empty());
        *backend.locked.lock().unwrap() = false;
        assert!(matches!(
            camera.execute(key, "run", &empty, None),
            PluginActionOutcome::Done {
                hide_overlay: true,
                ..
            }
        ));
        assert_eq!(*backend.launched.lock().unwrap(), [WINDOWS_CAMERA]);
    }

    #[test]
    fn rejects_locked_session_cancelled_and_forged_requests() {
        let backend = Arc::new(MockPlatformBackend::default());
        let cfg = AeroCastConfig::default_for_profile(backend.profile());
        let p = plugin(&cfg, backend.clone());
        let mirror = StableCommandKey::new(ID, "mirror");
        let list = StableCommandKey::new(ID, "list");
        let empty = BTreeMap::new();
        let forged = BTreeMap::from([("bin".into(), "/bin/sh".into())]);

        assert!(matches!(
            p.execute(&mirror, "run", &forged, None),
            PluginActionOutcome::Error(_)
        ));
        assert!(matches!(
            p.execute_cancellable(&list, "run", &empty, None, &|| true),
            PluginActionOutcome::Error(_)
        ));

        *backend.locked.lock().unwrap() = true;
        assert!(matches!(
            p.execute(&mirror, "run", &empty, None),
            PluginActionOutcome::Error(msg) if msg == "Session locked"
        ));
        assert!(matches!(
            p.execute(&list, "run", &empty, None),
            PluginActionOutcome::Error(msg) if msg == "Session locked"
        ));
    }
}
