#![forbid(unsafe_code)]

//! `cargo run -p xtask -- verify-deps` checks workspace edges on *all* targets.
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

#[derive(Deserialize)]
struct Workspace {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    kind: Option<String>,
    target: Option<String>,
}

// Use package names, not local aliases. An edge that points out of the pure
// layer must be rejected even when it is optional or only built on another OS.
fn allowed_edges(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "protocol" | "platform" | "cli-args" | "script" | "xtask" => &[],
        "calc" | "launch" | "file-search" => &["platform"],
        "plugin-api" | "storage" => &["platform", "protocol"],
        "config" => &["calc", "platform"],
        "core" => &["config", "platform", "plugin-api", "protocol"],
        "ipc" => &["protocol"],
        "ext-host" => &["platform", "plugin-api", "protocol"],
        "connections" => &["ext-host", "storage"],
        "backend-linux" | "backend-macos" | "backend-windows" => {
            &["file-search", "launch", "platform"]
        }
        "plugins-builtin" => &[
            "calc",
            "config",
            "core",
            "ipc",
            "platform",
            "plugin-api",
            "protocol",
            "script",
            "storage",
        ],
        "ui" => &["backend-macos", "config", "platform", "protocol", "script"],
        "cli" => &[
            "cli-args",
            "ext-host",
            "ipc",
            "plugin-api",
            "plugins-builtin",
            "protocol",
            "storage",
        ],
        "daemon" => &[
            "backend-linux",
            "backend-macos",
            "backend-windows",
            "cli-args",
            "config",
            "connections",
            "core",
            "ext-host",
            "ipc",
            "platform",
            "plugin-api",
            "plugins-builtin",
            "protocol",
            "script",
            "storage",
            "ui",
        ],
        _ => return None,
    })
}

fn check_edges(pkg: &Package, errors: &mut Vec<String>) {
    let name = pkg.name.strip_prefix("cast-").unwrap_or(&pkg.name);
    let Some(allowed) = allowed_edges(name) else {
        errors.push(format!("{} needs an explicit dependency policy", pkg.name));
        return;
    };
    let pure = matches!(
        name,
        "core" | "config" | "platform" | "plugin-api" | "protocol" | "calc" | "script" | "cli-args"
    );
    for dep in &pkg.dependencies {
        if dep.kind.as_deref() == Some("dev") {
            continue;
        }
        let forbidden = match dep.name.strip_prefix("cast-") {
            // Search Windows and Workspaces share the native HWND adapter.
            Some("backend-windows") if name == "plugins-builtin" => {
                dep.target.as_deref() != Some("cfg(windows)")
            }
            Some(edge) => !allowed.contains(&edge),
            // Desktop registration belongs behind a backend. Check target-only
            // dependencies too, even when running this on a different host.
            None if matches!(
                dep.name.as_str(),
                "ashpd" | "x11rb" | "wayland-client" | "zbus" | "objc2" | "windows" | "windows-sys"
            ) && (pure || matches!(name, "daemon" | "cli")) =>
            {
                true
            }
            None if pure || name == "cli" => matches!(
                dep.name.as_str(),
                "tokio" | "gpui" | "gpui_platform" | "rusqlite" | "reqwest" | "keyring"
            ),
            None => false,
        };
        if forbidden {
            errors.push(format!("{} must not depend on {}", pkg.name, dep.name));
        }
    }
}

fn check_safety(pkg: &Package) -> Result<(), String> {
    let (root, expected) = match pkg.name.as_str() {
        "cast-backend-macos" | "cast-backend-windows" | "cast-daemon" | "cast-ui" => return Ok(()),
        // Only the Windows pipe adapter needs FFI. Other targets still forbid it.
        "cast-ipc" => (
            "src/lib.rs",
            "#![cfg_attr(not(windows), forbid(unsafe_code))]",
        ),
        "cast-cli" | "xtask" => ("src/main.rs", "#![forbid(unsafe_code)]"),
        _ => ("src/lib.rs", "#![forbid(unsafe_code)]"),
    };
    let file = pkg.manifest_path.with_file_name(root);
    let source = fs::read_to_string(&file).map_err(|err| format!("{}: {err}", file.display()))?;
    if !source.lines().any(|line| line.trim() == expected) {
        return Err(format!("{} needs {expected}", file.display()));
    }
    Ok(())
}

fn verify() -> Result<(), String> {
    let output = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")))
        .args(["metadata", "--no-deps", "--format-version=1"])
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let workspace: Workspace = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let mut errors = Vec::new();
    for pkg in &workspace.packages {
        check_edges(pkg, &mut errors);
        if let Err(err) = check_safety(pkg) {
            errors.push(err);
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    println!(
        "Verified dependency and safety rules for {} packages.",
        workspace.packages.len()
    );
    Ok(())
}

fn main() -> ExitCode {
    if !env::args().skip(1).eq(["verify-deps"]) {
        eprintln!("Usage: cargo run -p xtask -- verify-deps");
        return ExitCode::FAILURE;
    }
    match verify() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_specific_and_renamed_edges_count_but_test_fixtures_do_not() {
        let pkg: Package = serde_json::from_str(
            r#"{
            "name":"cast-core", "manifest_path":"Cargo.toml",
            "dependencies":[
                {"name":"cast-storage","rename":"db","target":"cfg(windows)","kind":null},
                {"name":"cast-config","kind":null},
                {"name":"cast-ui","kind":"dev"},
                {"name":"tokio","kind":"build"}
            ]
        }"#,
        )
        .unwrap();
        let mut errors = Vec::new();
        check_edges(&pkg, &mut errors);
        assert_eq!(
            errors,
            [
                "cast-core must not depend on cast-storage",
                "cast-core must not depend on tokio"
            ]
        );
    }

    #[test]
    fn daemon_uses_adapters_for_desktop_apis_on_all_targets() {
        let pkg: Package = serde_json::from_str(
            r#"{
            "name":"cast-daemon", "manifest_path":"Cargo.toml",
            "dependencies":[
                {"name":"cast-backend-windows","target":"cfg(windows)","kind":null},
                {"name":"windows-sys","target":"cfg(windows)","kind":null},
                {"name":"ashpd","target":"cfg(target_os = \"linux\")","kind":null},
                {"name":"objc2","target":"cfg(target_os = \"macos\")","kind":null}
            ]
        }"#,
        )
        .unwrap();
        let mut errors = Vec::new();
        check_edges(&pkg, &mut errors);
        assert_eq!(
            errors,
            [
                "cast-daemon must not depend on windows-sys",
                "cast-daemon must not depend on ashpd",
                "cast-daemon must not depend on objc2",
            ]
        );
    }
}
