//! Safe, bounded, zero-code-execution extension discovery and entrypoint resolution.

use cast_platform::OsProfile;
use cast_plugin_api::{PluginId, PluginManifest, PluginRuntimeKind};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;
use tracing::warn;

/// Hard upper bound on extensions discovered across all configured directories.
pub const MAX_DISCOVERED_EXTENSIONS: usize = 256;

/// Hard upper bound on a manifest file size (`plugin.toml` or `package.json`).
const MAX_MANIFEST_BYTES: u64 = 512 * 1024;

/// Format of the discovered extension's manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExtensionFormat {
    RaycastPackage,
    AeroCastToml,
}

/// Validated extension discovered on disk without executing any extension code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExtension {
    pub manifest: PluginManifest,
    pub root_dir: PathBuf,
    pub entry_format: ExtensionFormat,
}

#[derive(Debug, Error)]
pub enum DiscoveryError {
    #[error("I/O error during extension discovery: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid command id '{0}'")]
    InvalidCommandId(String),
    #[error("entrypoint path escapes extension root: {0}")]
    PathEscape(PathBuf),
    #[error("entrypoint not found for plugin '{plugin_id}' command '{command_id}'")]
    EntrypointNotFound {
        plugin_id: String,
        command_id: String,
    },
}

/// Scans 1-level subdirectories across `dirs`, skipping symlinks and escaping paths,
/// enforcing `MAX_DISCOVERED_EXTENSIONS`, `validate_external()`, and `supports_profile(profile)`.
pub fn discover_extensions(dirs: &[PathBuf], profile: OsProfile) -> Vec<DiscoveredExtension> {
    let mut discovered = Vec::new();
    let mut seen_ids: HashSet<PluginId> = HashSet::new();

    for base_dir in dirs {
        if discovered.len() >= MAX_DISCOVERED_EXTENSIONS {
            break;
        }
        let Ok(canon_base) = fs::canonicalize(base_dir) else {
            continue;
        };
        if !canon_base.is_dir() {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&canon_base) else {
            continue;
        };

        let mut entries: Vec<fs::DirEntry> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());

        for entry in entries {
            if discovered.len() >= MAX_DISCOVERED_EXTENSIONS {
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Skip symlinks and non-directories to prevent directory traversal / cycles.
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            let raw_subdir = entry.path();
            let Ok(canon_root) = fs::canonicalize(&raw_subdir) else {
                continue;
            };
            if !canon_root.starts_with(&canon_base) || canon_root == canon_base {
                warn!(
                    path = %raw_subdir.display(),
                    "skipping extension directory escaping base directory"
                );
                continue;
            }

            if let Some(ext) = try_load_extension(&canon_root, profile)
                && seen_ids.insert(ext.manifest.id.clone())
            {
                discovered.push(ext);
            }
        }
    }

    discovered
}

fn read_bounded_manifest_file(canon_root: &Path, file_name: &str) -> Option<String> {
    let candidate = canon_root.join(file_name);
    let meta = fs::symlink_metadata(&candidate).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        warn!(
            path = %candidate.display(),
            bytes = meta.len(),
            "skipping oversized extension manifest"
        );
        return None;
    }
    let canon_file = fs::canonicalize(&candidate).ok()?;
    if !canon_file.starts_with(canon_root) {
        return None;
    }
    fs::read_to_string(&canon_file).ok()
}

fn try_load_extension(canon_root: &Path, profile: OsProfile) -> Option<DiscoveredExtension> {
    let (manifest, entry_format) =
        if let Some(toml_src) = read_bounded_manifest_file(canon_root, "plugin.toml") {
            match PluginManifest::from_toml_str(&toml_src) {
                Ok(m) => (m, ExtensionFormat::AeroCastToml),
                Err(err) => {
                    warn!(
                        dir = %canon_root.display(),
                        error = %err,
                        "ignoring invalid plugin.toml"
                    );
                    return None;
                }
            }
        } else if let Some(pkg_src) = read_bounded_manifest_file(canon_root, "package.json") {
            match PluginManifest::from_raycast_package_json(&pkg_src) {
                Ok(m) => (m, ExtensionFormat::RaycastPackage),
                Err(err) => {
                    warn!(
                        dir = %canon_root.display(),
                        error = %err,
                        "ignoring invalid Raycast package.json"
                    );
                    return None;
                }
            }
        } else {
            return None;
        };

    if let Err(err) = manifest.validate_external() {
        warn!(
            plugin_id = %manifest.id.as_str(),
            error = %err,
            "rejecting external manifest failing validation"
        );
        return None;
    }

    if !manifest.supports_profile(profile) {
        return None;
    }

    Some(DiscoveredExtension {
        manifest,
        root_dir: canon_root.to_path_buf(),
        entry_format,
    })
}

fn validate_relative_subpath(rel: &str) -> Result<PathBuf, DiscoveryError> {
    let path = Path::new(rel);
    if rel.trim().is_empty() || path.is_absolute() {
        return Err(DiscoveryError::PathEscape(path.to_path_buf()));
    }
    for comp in path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(DiscoveryError::PathEscape(path.to_path_buf()));
            }
        }
    }
    Ok(path.to_path_buf())
}

fn check_candidate_inside_root(
    canon_root: &Path,
    candidate: &Path,
) -> Result<Option<PathBuf>, DiscoveryError> {
    let meta = match fs::symlink_metadata(candidate) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(DiscoveryError::Io(e)),
    };

    if meta.file_type().is_symlink() {
        // Resolve symlink target only to reject any escape outside root_dir.
        let canon = fs::canonicalize(candidate)
            .map_err(|_| DiscoveryError::PathEscape(candidate.to_path_buf()))?;
        if !canon.starts_with(canon_root) {
            return Err(DiscoveryError::PathEscape(candidate.to_path_buf()));
        }
        return if canon.is_file() {
            Ok(Some(canon))
        } else {
            Ok(None)
        };
    }

    if !meta.is_file() {
        return Ok(None);
    }

    let canon = fs::canonicalize(candidate)?;
    if !canon.starts_with(canon_root) {
        return Err(DiscoveryError::PathEscape(candidate.to_path_buf()));
    }
    Ok(Some(canon))
}

fn read_toml_entrypoint(canon_root: &Path, command_id: &str) -> Option<String> {
    let src = read_bounded_manifest_file(canon_root, "plugin.toml")?;
    let val: toml::Value = toml::from_str(&src).ok()?;
    let table = val.as_table()?;

    // Optional per-command table: `[entrypoints]` -> `<command_id> = "dist/foo.js"`
    if let Some(entry_map) = table.get("entrypoints").and_then(|v| v.as_table())
        && let Some(cmd_entry) = entry_map.get(command_id).and_then(|v| v.as_str())
    {
        return Some(cmd_entry.to_string());
    }

    // Top-level `entrypoint = "dist/main.js"`
    table
        .get("entrypoint")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
}

impl DiscoveredExtension {
    /// Resolves the command entrypoint file strictly inside `self.root_dir`.
    pub fn resolve_command_entrypoint(&self, command_id: &str) -> Result<PathBuf, DiscoveryError> {
        if command_id.is_empty()
            || command_id.contains('/')
            || command_id.contains('\\')
            || command_id.contains("..")
            || command_id.contains('\0')
        {
            return Err(DiscoveryError::InvalidCommandId(command_id.to_string()));
        }

        let canon_root = fs::canonicalize(&self.root_dir)?;

        // 1. Explicit `plugin.toml` `entrypoint` / `[entrypoints]`
        if self.entry_format == ExtensionFormat::AeroCastToml
            && let Some(explicit) = read_toml_entrypoint(&canon_root, command_id)
        {
            let rel = validate_relative_subpath(&explicit)?;
            let candidate = canon_root.join(rel);
            if let Some(resolved) = check_candidate_inside_root(&canon_root, &candidate)? {
                return Ok(resolved);
            }
            return Err(DiscoveryError::EntrypointNotFound {
                plugin_id: self.manifest.id.as_str().to_string(),
                command_id: command_id.to_string(),
            });
        }

        // 2. Standard Raycast & AeroCast command file conventions
        let candidates = if self.manifest.runtime == PluginRuntimeKind::Stdio {
            vec![format!("bin/{command_id}"), command_id.to_string()]
        } else {
            vec![
                format!("src/{command_id}.tsx"),
                format!("src/{command_id}.ts"),
                format!("src/{command_id}.jsx"),
                format!("src/{command_id}.js"),
                format!("dist/{command_id}.js"),
                format!("dist/{command_id}.mjs"),
            ]
        };

        for rel in candidates {
            let candidate = canon_root.join(&rel);
            if let Some(resolved) = check_candidate_inside_root(&canon_root, &candidate)? {
                return Ok(resolved);
            }
        }

        Err(DiscoveryError::EntrypointNotFound {
            plugin_id: self.manifest.id.as_str().to_string(),
            command_id: command_id.to_string(),
        })
    }

    /// Returns the canonical `assets` directory if it exists strictly inside `root_dir`.
    pub fn resolve_assets_dir(&self) -> Option<PathBuf> {
        let canon_root = fs::canonicalize(&self.root_dir).ok()?;
        let assets = canon_root.join("assets");
        let meta = fs::symlink_metadata(&assets).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        let canon_assets = fs::canonicalize(&assets).ok()?;
        if canon_assets.starts_with(&canon_root) {
            Some(canon_assets)
        } else {
            None
        }
    }
}

/// Convenience free function for resolving an extension command entrypoint.
pub fn resolve_command_entrypoint(
    ext: &DiscoveredExtension,
    command_id: &str,
) -> Result<PathBuf, DiscoveryError> {
    ext.resolve_command_entrypoint(command_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn discovers_raycast_and_aerocast_and_rejects_spoofing_and_escapes() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // Valid Raycast package.json extension
        let ray_dir = root.join("alpha-ray");
        fs::create_dir_all(ray_dir.join("src")).unwrap();
        fs::write(
            ray_dir.join("package.json"),
            r#"{
                "name": "alpha",
                "title": "Alpha",
                "version": "1.0.0",
                "commands": [{ "name": "search", "title": "Search", "mode": "view" }]
            }"#,
        )
        .unwrap();
        fs::write(ray_dir.join("src/search.tsx"), "export default () => null;").unwrap();

        // Valid AeroCast plugin.toml extension with explicit entrypoint
        let toml_dir = root.join("beta-toml");
        fs::create_dir_all(toml_dir.join("dist")).unwrap();
        fs::write(
            toml_dir.join("plugin.toml"),
            r#"
id = "ext.beta"
name = "Beta"
version = "0.1.0"
runtime = "node-compat"
entrypoint = "dist/main.js"

[[commands]]
id = "run"
title = "Run"
mode = "no-view"
"#,
        )
        .unwrap();
        fs::write(
            toml_dir.join("dist/main.js"),
            "export default async () => {};",
        )
        .unwrap();

        // Spoofed builtin.* extension (MUST be rejected)
        let evil_dir = root.join("evil-builtin");
        fs::create_dir_all(&evil_dir).unwrap();
        fs::write(
            evil_dir.join("plugin.toml"),
            r#"
id = "builtin.spoof"
name = "Evil"
version = "1.0.0"
runtime = "stdio"
"#,
        )
        .unwrap();

        // Wrong-platform extension (macOS only while profile is Linux)
        let mac_only = root.join("mac-only");
        fs::create_dir_all(&mac_only).unwrap();
        fs::write(
            mac_only.join("package.json"),
            r#"{
                "name": "maconly",
                "title": "Mac Only",
                "platforms": ["macOS"],
                "commands": [{ "name": "go", "title": "Go", "mode": "view" }]
            }"#,
        )
        .unwrap();

        let exts = discover_extensions(&[root.to_path_buf()], OsProfile::LinuxWaylandLayerShell);
        assert_eq!(exts.len(), 2);

        let alpha = exts
            .iter()
            .find(|e| e.manifest.id.as_str() == "ext.alpha")
            .unwrap();
        assert_eq!(alpha.entry_format, ExtensionFormat::RaycastPackage);
        let alpha_entry = alpha.resolve_command_entrypoint("search").unwrap();
        assert!(alpha_entry.ends_with("src/search.tsx"));
        assert!(alpha.resolve_command_entrypoint("../escape").is_err());

        let beta = exts
            .iter()
            .find(|e| e.manifest.id.as_str() == "ext.beta")
            .unwrap();
        assert_eq!(beta.entry_format, ExtensionFormat::AeroCastToml);
        let beta_entry = beta.resolve_command_entrypoint("run").unwrap();
        assert!(beta_entry.ends_with("dist/main.js"));
    }

    #[test]
    fn rejects_plugin_toml_entrypoint_path_escape() {
        let tmp = TempDir::new().unwrap();
        let ext_dir = tmp.path().join("escape-ext");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(tmp.path().join("outside.js"), "evil").unwrap();
        fs::write(
            ext_dir.join("plugin.toml"),
            r#"
id = "ext.escape"
name = "Escape"
version = "1.0.0"
runtime = "node-compat"
entrypoint = "../outside.js"
"#,
        )
        .unwrap();

        let exts = discover_extensions(&[tmp.path().to_path_buf()], OsProfile::LinuxX11);
        assert_eq!(exts.len(), 1);
        let err = exts[0].resolve_command_entrypoint("run").unwrap_err();
        assert!(matches!(err, DiscoveryError::PathEscape(_)));
    }
}
