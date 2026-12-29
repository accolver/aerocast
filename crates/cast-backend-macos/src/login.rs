//! Per-user LaunchAgent. Let launchd load it at the next login; never bootstrap a
//! second daemon in the current session or stop the running one on opt-out.
use plist::{Dictionary, Value};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const LABEL: &str = "io.aerocast.AeroCast.login";

pub fn set_login(enabled: bool) -> io::Result<()> {
    if std::env::var_os("AEROCAST_CONFIG").is_some_and(|v| !v.is_empty()) {
        return Err(io::Error::other(
            "custom AEROCAST_CONFIG; login settings left untouched",
        ));
    }
    let home = dirs::home_dir().ok_or_else(|| io::Error::other("no home directory"))?;
    reconcile(
        &home.join("Library/LaunchAgents"),
        &std::env::current_exe()?,
        enabled,
    )
}

fn agent(exe: &Path) -> io::Result<Vec<u8>> {
    let path = exe
        .to_str()
        .filter(|s| exe.is_absolute() && !s.chars().any(char::is_control))
        .ok_or_else(|| io::Error::other("invalid login executable path"))?;
    let mut dict = Dictionary::new();
    dict.insert("Label".into(), LABEL.into());
    dict.insert(
        "ProgramArguments".into(),
        Value::Array(vec![path.into(), "--hidden".into()]),
    );
    dict.insert("RunAtLoad".into(), true.into());
    let mut bytes = Vec::new();
    Value::Dictionary(dict)
        .to_writer_xml(&mut bytes)
        .map_err(io::Error::other)?;
    bytes.extend_from_slice(b"\n<!-- Managed by AeroCast -->\n");
    Ok(bytes)
}

fn reconcile(dir: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    let file = dir.join(format!("{LABEL}.plist"));
    let current = match fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() && meta.len() <= 32768 => {
            let bytes = fs::read(&file)?;
            let plist = Value::from_reader_xml(&bytes[..]).map_err(io::Error::other)?;
            let previous = plist
                .as_dictionary()
                .and_then(|d| d.get("ProgramArguments"))
                .and_then(Value::as_array)
                .and_then(|args| args.first())
                .and_then(Value::as_string);
            if !previous.is_some_and(|p| agent(Path::new(p)).is_ok_and(|a| a == bytes)) {
                return Err(io::Error::other("refusing to change unmanaged LaunchAgent"));
            }
            Some(bytes)
        }
        Ok(_) => return Err(io::Error::other("unexpected LaunchAgent type or size")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if !enabled {
        if current.is_some() {
            fs::remove_file(file)?;
        }
        return Ok(());
    }
    let desired = agent(exe)?;
    if current.as_ref() == Some(&desired) {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{LABEL}.{}.tmp", std::process::id()));
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = output
        .write_all(&desired)
        .and_then(|_| fs::rename(&tmp, file));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
#[test]
fn manages_only_our_agent() {
    let dir = std::env::temp_dir().join(format!("aerocast-login-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join(format!("{LABEL}.plist"));
    let exe = Path::new("/Applications/A & B/daemon");
    reconcile(&dir, exe, true).unwrap();
    assert_eq!(
        Value::from_file(&file).unwrap().as_dictionary().unwrap()["ProgramArguments"],
        Value::Array(vec![exe.to_str().unwrap().into(), "--hidden".into()])
    );
    reconcile(&dir, Path::new("/new/daemon"), true).unwrap();
    reconcile(&dir, exe, false).unwrap();
    assert!(!file.exists());
    fs::write(&file, "external").unwrap();
    assert!(reconcile(&dir, exe, true).is_err());
    assert!(reconcile(&dir, exe, false).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "external");
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}
