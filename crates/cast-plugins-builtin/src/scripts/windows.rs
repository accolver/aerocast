use super::*;

// A Python launcher can delegate to an arbitrary shebang; Bun can auto-install
// dependencies. Use only direct interpreters, never a shell or file association.
fn interpreters(path: &Path) -> Option<impl Iterator<Item = &'static str>> {
    let ext = path.extension()?.to_str()?;
    let candidates = cast_script::windows_interpreter(ext, "", false)?;
    Some(candidates.iter().copied().filter(|name| {
        matches!(
            *name,
            "python.exe" | "node.exe" | "pwsh.exe" | "powershell.exe"
        )
    }))
}

pub(super) fn manual_script(path: &Path, mut meta: ScriptMetadata) -> Option<ScriptMetadata> {
    if meta.mode == ScriptMode::Inline || interpreters(path)?.next().is_none() {
        return None;
    }
    // NTFS has no Unix executable bit. Indexing a file never opts it into
    // unattended execution, even if its author omitted the confirmation tag.
    meta.needs_confirmation = true;
    Some(meta)
}

#[cfg(windows)]
pub(crate) fn local_path(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    use std::path::{Component, Prefix};

    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || !path
            .to_str()
            .is_some_and(cast_platform::valid_file_search_path)
    {
        return false;
    }
    let mut current = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => {
                current.push(part);
                continue;
            }
            Component::Normal(name) if valid_name(&name.to_string_lossy()) => {}
            _ => return false,
        }
        current.push(part);
        // Check parents before inspecting a descendant (junctions included).
        if !current
            .symlink_metadata()
            .is_ok_and(|m| m.file_attributes() & 0x400 == 0)
        {
            return false;
        }
    }
    true
}

fn valid_name(name: &str) -> bool {
    if name.ends_with([' ', '.']) || name.contains([':', '/', '\\']) {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|s| {
            s.chars().count() == 1
                && s.contains([
                    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³',
                ])
        })
    })
}

#[cfg(windows)]
pub(crate) fn open_file(path: &Path) -> std::io::Result<std::fs::File> {
    use std::io::Error;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    if !local_path(path) {
        return Err(Error::other("Expected a local, non-reparse path"));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1) // FILE_SHARE_READ only
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(Error::other("Expected a regular file"));
    }
    Ok(file)
}

#[cfg(windows)]
pub(super) fn editor() -> Option<String> {
    // The generic repository launcher resolves PATHEXT, which can select
    // code.cmd. Don't start a batch file even for the Edit action.
    let path = PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\notepad.exe");
    (local_path(&path) && path.is_file()).then(|| path.display().to_string())
}

#[cfg(windows)]
fn executable(name: &str) -> Option<PathBuf> {
    let eligible = |p: &PathBuf| local_path(p) && p.is_file();
    if name == "powershell.exe" {
        let system = PathBuf::from(std::env::var_os("SystemRoot")?);
        return Some(system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            .filter(eligible);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(eligible)
}

#[cfg(windows)]
pub(super) fn command(path: &Path, cwd: &Path) -> Result<Command, &'static str> {
    if !local_path(cwd) || !cwd.is_dir() {
        return Err("Expected a local, non-reparse working directory");
    }
    let (name, program) = interpreters(path)
        .ok_or("Unsupported script type")?
        .find_map(|name| executable(name).map(|p| (name, p)))
        .ok_or("Install a compatible script interpreter on a trusted local PATH")?;
    let mut cmd = Command::new(program);
    match name {
        "powershell.exe" | "pwsh.exe" => {
            cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"]);
        }
        "python.exe" => {
            cmd.args(["-I", "-B", "-X", "utf8"]);
        }
        "node.exe" => {
            cmd.arg("--");
        }
        _ => return Err("Unsupported interpreter"),
    }
    // Windows PowerShell does not consistently accept verbatim disk paths.
    let file = path.to_str().ok_or("Invalid script path")?;
    cmd.arg(file.strip_prefix(r"\\?\").unwrap_or(file));
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_interpreters_and_explicit_runs() {
        let meta = parse_script_header(
            "# @raycast.schemaVersion 1\n# @raycast.title Test\n# @raycast.mode compact\n",
        )
        .unwrap();
        for (path, exe) in [
            ("a.py", "python.exe"),
            ("a.JS", "node.exe"),
            ("a.ts", "node.exe"),
            ("a.PS1", "pwsh.exe"),
        ] {
            let path = Path::new(path);
            assert_eq!(interpreters(path).unwrap().next(), Some(exe));
            assert!(
                manual_script(path, meta.clone())
                    .unwrap()
                    .needs_confirmation
            );
        }
        for path in ["a.bat", "a.CmD", "a.exe", "a.ps1.bat", "a.sh", "a"] {
            assert!(manual_script(Path::new(path), meta.clone()).is_none());
        }
        let mut inline = meta;
        inline.mode = ScriptMode::Inline;
        assert!(manual_script(Path::new("a.py"), inline).is_none());
    }

    #[test]
    fn rejects_ads_device_names_and_ambiguous_suffixes() {
        for name in [
            "a:stream.py",
            "NUL.py",
            "aux .js",
            "COM1.ps1",
            "lpt²",
            "a.",
            "a ",
        ] {
            assert!(!valid_name(name), "{name}");
        }
        assert!(valid_name("company tools.py"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_discovery_binds_source_and_forces_confirmation_even_with_batch_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("space here.ps1");
        let source = "# @raycast.schemaVersion 1\r\n# @raycast.title Example\r\n# @raycast.mode compact\r\nWrite-Output 'ok'\r\n";
        std::fs::write(&path, source).unwrap();
        for name in ["hidden.bat", "hidden.CmD", "hidden.exe"] {
            std::fs::write(dir.path().join(name), source).unwrap();
        }
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Windows);
        config.scripts.directories = vec![dir.path().display().to_string()];
        config.scripts.allow_windows_batch = true;
        let scripts = ScriptsPlugin { config };
        let items = scripts.root_items();
        assert_eq!(items.len(), 1);
        let row = &items[0];
        assert!(row.actions[0].destructive);
        let check = || checked_script(&scripts.config.scripts, &row.stable_key, &row.payload);
        assert!(check().is_some());
        assert!(matches!(
            scripts.execute(&row.stable_key, "run", &row.payload, None),
            PluginActionOutcome::Error(_)
        ));
        std::fs::write(&path, source.replace("'ok'", "'changed'")).unwrap();
        assert!(check().is_none());
    }

    #[cfg(windows)]
    #[test]
    #[expect(
        clippy::zombie_processes,
        reason = "The test leader must exit before its descendant for the Job Object to reap it"
    )]
    fn job_ends_redirected_descendants_on_success() {
        use std::time::Duration;
        // Reuse this binary so the test doesn't depend on script execution
        // policies or a third-party interpreter being installed on the runner.
        let exe = std::env::current_exe().unwrap();
        let mut child = Command::new(exe);
        child.arg("job_ends_redirected_descendants_on_success");
        if let Some(marker) = std::env::var_os("AEROCAST_TEST_JOB_MARKER") {
            if std::env::var_os("AEROCAST_TEST_JOB_DESCENDANT").is_some() {
                std::thread::sleep(Duration::from_millis(500));
                std::fs::write(marker, "escaped").unwrap();
            } else {
                child
                    .env("AEROCAST_TEST_JOB_DESCENDANT", "1")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("escaped");
        child
            .env("AEROCAST_TEST_JOB_MARKER", &marker)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (status, _, _) =
            supervise(child, Duration::from_secs(5), &|| false, false, &|_, _| {}).unwrap();
        assert!(status.success());
        std::thread::sleep(Duration::from_secs(1));
        assert!(!marker.exists());
    }
}
