//! A deliberately narrow Linux Node profile. No host home, support directory,
//! network namespace, session bus, runtime socket directory or writable bind.
//! An unsupported option or refused namespace must stop bwrap before exec.

use crate::RuntimePaths;
use cast_plugin_api::PluginRuntimeKind;
use std::io;
use std::path::Path;
use tokio::process::Command;

const BWRAP: &str = "/usr/bin/bwrap";
pub(crate) const PACKAGE: &str = "/extension";
pub(crate) const RUNTIME: &str = "/runtime";
pub(crate) const SUPPORT: &str = "/tmp/support";
pub(crate) const FAILURE: &str = "Isolated Node worker failed. Check /usr/bin/bwrap, user namespaces, Node and package dependencies. See docs/extensions.md.";

/// Sandbox paths (including /tmp/support) are never host paths. Do not
/// let an isolated worker select a host executable or open a local file.
/// All other requests still go through the normal broker checks.
pub(crate) fn check_request(op: &str, params: &serde_json::Value) -> Result<(), String> {
    let forbidden = match op {
        "system.show_in_finder" | "system.trash" => true,
        "system.open" => {
            !params["application"].is_null()
                || params["target"]
                    .as_str()
                    .is_some_and(|s| Path::new(s).is_absolute())
        }
        _ => false,
    };
    if forbidden {
        return Err("capability denied: isolated extensions cannot operate on host files or select applications".into());
    }
    Ok(())
}

pub(crate) fn check(runtime: PluginRuntimeKind) -> io::Result<()> {
    if !cfg!(target_os = "linux") || runtime != PluginRuntimeKind::NodeCompat {
        return Err(io::Error::other(
            "isolation requires Linux and Node; see docs/extensions.md for trusted local development",
        ));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if !std::fs::metadata(BWRAP).is_ok_and(|m| {
            m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
        }) {
            return Err(io::Error::other(
                "install system Bubblewrap (/usr/bin/bwrap) to run isolated Node extensions",
            ));
        }
    }
    Ok(())
}

pub(crate) fn node(
    binary: &Path,
    package: &Path,
    runtime: &RuntimePaths,
    heap_mb: usize,
) -> io::Result<Command> {
    check(PluginRuntimeKind::NodeCompat)?;
    let mut cmd = Command::new(BWRAP);
    cmd.current_dir("/").args([
        "--unshare-all",
        "--unshare-user",
        "--disable-userns",
        "--assert-userns-disabled",
        "--die-with-parent",
        "--new-session",
        "--cap-drop",
        "ALL",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--size",
        "33554432",
        "--tmpfs",
        "/tmp",
        "--dir",
        SUPPORT,
    ]);
    // Dynamic loader, system libraries and distro Node's built-in JS modules.
    for path in [
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/usr/share/nodejs",
    ] {
        if Path::new(path).is_dir() {
            cmd.args(["--ro-bind", path, path]);
        }
    }
    for (source, target) in [
        (binary, "/node"),
        (package, PACKAGE),
        (&runtime.loader, "/runtime/loader.mjs"),
        (&runtime.jsx, "/runtime/jsx.mjs"),
        (&runtime.shim, "/runtime/shim.mjs"),
    ] {
        cmd.arg("--ro-bind").arg(source).arg(target);
    }
    cmd.args(["--remount-ro", "/", "--chdir", PACKAGE, "--", "/node"])
        .arg(format!("--max-old-space-size={heap_mb}"))
        .args(["--no-warnings", "/runtime/loader.mjs"]);
    Ok(cmd)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn isolated_broker_never_translates_guest_support_to_host_or_selects_an_app() {
    use serde_json::json;
    let path = json!({"target": "/tmp/support/item"});
    assert!(check_request("system.open", &path).is_err());
    assert!(check_request("system.show_in_finder", &path).is_err());
    assert!(check_request("system.trash", &json!({"paths": ["/tmp/support/item"]})).is_err());
    let mut url = json!({"target": "https://example.org"});
    assert!(check_request("system.open", &url).is_ok());
    url["application"] = json!("Viewer");
    assert!(check_request("system.open", &url).is_err());
}
