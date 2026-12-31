//! Only isolated Python commands have a supported Store-to-interpreter mapping.
//! The shared Store handles reviews, session expiry, selection binding and pins.
use super::*;
#[cfg(windows)]
use cast_backend_windows::managed_scripts::Directory;

pub(super) fn python_source(package: &Package) -> bool {
    package.kind == PackageKind::Script
        && package.source.lines().next() == Some("#!/usr/bin/env -S python3 -I -B -X utf8")
}

/// Reserve the managed basename so an edited script can't quietly become an
/// ordinary script on reload. Verify the pinned file independently of indexing.
#[cfg(windows)]
pub(crate) fn check_managed_script(path: &Path, source: &str) -> Option<()> {
    let name = path.file_name()?.to_str()?;
    if !name.to_ascii_lowercase().starts_with("aerocast-store-") {
        return Some(());
    }
    let id = name.strip_prefix("aerocast-store-")?.strip_suffix(".py")?;
    let parent = path.parent()?.to_str()?;
    let root = Path::new(parent.strip_prefix(r"\\?\").unwrap_or(parent));
    let dir = Directory::open(&dirs::home_dir()?, root, false).ok()??;
    let bytes = dir.read(id).ok()??;
    if bytes != source.as_bytes() {
        return None;
    }
    parse_installed(id, bytes).ok()?;
    Some(())
}

#[cfg(windows)]
impl Store {
    pub(super) fn load(&self, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
        use std::io::Read;
        const MAX: u64 = 512 * 1024;
        if cancelled() {
            return Err("Cancelled".into());
        }
        let Some(location) = &self.catalog else {
            return Ok(EXAMPLES.to_vec());
        };
        let path = scripts::expand_path(location);
        let mut bytes = Vec::new();
        scripts::windows::open_file(&path)
            .and_then(|file| file.take(MAX + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("Use a local, non-reparse catalog on Windows: {e}"))?;
        if bytes.len() as u64 > MAX {
            return Err("Store catalog too large".into());
        }
        if let Some(pin) = &self.pin
            && blake3::Hash::from_hex(pin).ok() != Some(blake3::hash(&bytes))
        {
            return Err("Catalog BLAKE3 mismatch".into());
        }
        Ok(bytes)
    }

    fn directory(&self, create: bool) -> Result<Option<Directory>, String> {
        let profile = dirs::home_dir().ok_or("Windows user profile unavailable")?;
        let root = self
            .root
            .as_deref()
            .ok_or("Configure a private scripts directory")?;
        Directory::open(&profile, root, create).map_err(|e| e.to_string())
    }

    pub(super) fn installed_ids(&self) -> Result<Vec<(String, PackageKind)>, String> {
        let Some(dir) = self.directory(false)? else {
            return Ok(vec![]);
        };
        Ok(dir
            .ids()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|id| (id, PackageKind::Script))
            .collect())
    }

    pub(super) fn installed_for_kind(
        &self,
        id: &str,
        kind: PackageKind,
    ) -> Result<Option<Package>, String> {
        if kind != PackageKind::Script {
            return Ok(None);
        }
        let Some(dir) = self.directory(false)? else {
            return Ok(None);
        };
        dir.read(id)
            .map_err(|e| e.to_string())?
            .map(|bytes| parse_installed(id, bytes))
            .transpose()
    }

    pub(super) fn commit(
        &self,
        id: &str,
        kind: PackageKind,
        old: Option<&Package>,
        new: Option<&Package>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), String> {
        if kind != PackageKind::Script
            || !valid_id(id)
            || old
                .into_iter()
                .chain(new)
                .any(|p| p.id != id || !python_source(p))
            || cancelled()
        {
            return Err("Unsupported package or action cancelled".into());
        }
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| e.to_string())?;
        let dir = self
            .directory(old.is_none())?
            .ok_or("Script directory missing")?;
        dir.commit(
            id,
            old.map(Package::stamped).as_deref().map(str::as_bytes),
            new.map(Package::stamped).as_deref().map(str::as_bytes),
            u128::from_le_bytes(nonce),
            cancelled,
        )
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_allows_only_isolated_python_with_a_valid_stamp() {
        let packages: Vec<Package> = serde_json::from_slice(EXAMPLES).unwrap();
        for package in packages {
            assert_eq!(
                python_source(&package),
                matches!(
                    package.id.as_str(),
                    "base64" | "cidr" | "epoch" | "url-encode" | "uuid"
                )
            );
            if python_source(&package) {
                let text = package.stamped();
                assert!(parse_installed(&package.id, text.as_bytes().to_vec()).is_ok());
                assert!(parse_installed("wrong-id", text.as_bytes().to_vec()).is_err());
                assert!(
                    parse_installed(&package.id, text.replace("-I", "-S").into_bytes()).is_err()
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn managed_python_lifecycle_and_unsupported_packages() {
        use PluginActionOutcome::*;
        let dir = tempfile::tempdir_in(dirs::home_dir().unwrap()).unwrap();
        let root = dir.path().join("scripts");
        let path = root.join("aerocast-store-cidr.py");
        let catalog = dir.path().join("catalog.json");
        std::fs::write(&catalog, EXAMPLES).unwrap();
        let mut config = AeroCastConfig::default_for_profile(cast_platform::OsProfile::Windows);
        config.scripts.directories = vec![root.display().to_string()];
        let mut store = Store {
            root: Some(root),
            catalog: Some(catalog.display().to_string()),
            pin: Some("0".repeat(64)),
            ..Store::default()
        };
        assert!(store.search("", 8, &|| false).is_err());
        store.pin = Some(digest(EXAMPLES).to_uppercase());
        let row = store.search("cidr", 1, &|| false).unwrap().remove(0);
        store.act("review", &row.payload, &|| false).unwrap();
        assert!(store.search("install cidr", 1, &|| false).is_err());
        store.clear_session();
        store.enabled = true;
        store.pin = None;
        let activate = |query| {
            let row = store
                .search(query, 1, &|| false)
                .unwrap_or_else(|e| panic!("search {query}: {e}"))
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("missing row for {query}"));
            assert_ne!(
                row.actions[0].id.0, "blocked",
                "{query}: {:?}",
                row.subtitle
            );
            store.execute(&row.stable_key, &row.actions[0].id.0, &row.payload, None)
        };
        let confirm = |query| {
            let outcome = activate(query);
            assert!(matches!(outcome, ReloadConfig), "{query}: {outcome:?}");
        };
        for id in ["utc", "disk", "time-tools"] {
            assert!(matches!(activate(id), PushDetail { markdown, .. }
                if markdown.contains("Review only") && !markdown.contains(&format!("install {id}"))));
            assert!(
                store
                    .search(&format!("install {id}"), 1, &|| false)
                    .is_err()
            );
        }
        assert!(store.search("install cidr", 1, &|| false).is_err());
        let PushDetailWithActions { payload, .. } = activate("cidr") else {
            panic!()
        };
        assert!(
            matches!(store.act("copy-source", &payload, &|| false), Ok(CopyToClipboard { text, .. })
            if text.contains("ipaddress.ip_network") && !text.contains("AeroCast Store"))
        );
        assert!(store.act("copy-source", &payload, &|| false).is_err());
        assert!(!path.exists());
        activate("cidr");
        let stale_confirmation = store
            .search("install cidr", 1, &|| false)
            .unwrap()
            .remove(0);
        store.clear_session();
        assert!(
            store
                .act("install", &stale_confirmation.payload, &|| false)
                .is_err()
        );
        assert!(!path.exists());
        activate("cidr");
        confirm("install cidr");
        let scripts = ScriptsPlugin { config };
        let row = scripts
            .root_items()
            .into_iter()
            .next()
            .expect("installed cidr should pass script indexing and stamp checks");
        assert!(row.actions[0].destructive);
        let v1 = std::fs::read_to_string(&path).unwrap();
        let mut entries: serde_json::Value = serde_json::from_slice(EXAMPLES).unwrap();
        let entry = entries
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["id"] == "cidr")
            .unwrap();
        entry["version"] = 2.into();
        let v2 = entries.to_string();
        std::fs::write(&catalog, &v2).unwrap();
        activate("cidr");
        std::fs::write(&catalog, EXAMPLES).unwrap();
        assert!(matches!(activate("update cidr"), Error(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), v1);
        std::fs::write(&catalog, v2).unwrap();
        activate("cidr");
        confirm("update cidr");
        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(updated.contains("# AeroCast Store cidr 2 "));
        std::fs::remove_file(&catalog).unwrap();
        activate("installed");
        std::fs::write(&path, "manually edited").unwrap();
        assert!(matches!(activate("remove cidr"), Error(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "manually edited");
        std::fs::write(
            &path,
            updated.replace("import ipaddress", "# edited\nimport ipaddress"),
        )
        .unwrap();
        assert!(scripts.root_items().is_empty());
        std::fs::write(&path, updated).unwrap();
        activate("installed");
        confirm("remove cidr");
        assert!(!path.exists());
    }
}
