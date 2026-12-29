use super::*;
use cast_plugin_api::PreferenceKind;
use cast_storage::preference_key;

impl DaemonHostBridge {
    pub(super) fn resolve_preferences(
        &self,
        manifest: &PluginManifest,
        command_id: &str,
        overrides: BTreeMap<String, String>,
        granted: &CapabilitySet,
    ) -> Result<BTreeMap<String, String>, String> {
        let epoch = self.check_unlocked()?;
        if granted != &manifest.capabilities {
            return Err("Extension capabilities have changed".into());
        }
        let command = manifest
            .commands
            .iter()
            .find(|cmd| cmd.id == command_id)
            .ok_or("Unknown extension command")?;
        let mut values = BTreeMap::new();
        let mut passwords = BTreeMap::new();
        let mut required = HashSet::new();
        for pref in manifest.preferences.iter().chain(&command.preferences) {
            if pref.required {
                required.insert(&pref.name);
            }
            if pref.kind == PreferenceKind::Password {
                passwords.insert(&pref.name, preference_key(&pref.name));
            } else if let Some(value) = overrides.get(&pref.name).or(pref.default_value.as_ref()) {
                values.insert(pref.name.clone(), value.clone());
            }
        }
        for &name in &required {
            if !passwords.contains_key(name) && values.get(name).is_none_or(|v| v.trim().is_empty())
            {
                return Err(format!("Missing required preference: {name}"));
            }
        }
        if passwords.is_empty() {
            return Ok(values);
        }
        let id = manifest.id.as_str();
        // with_storage retries on a private connection after keychain unlock.
        // Recheck persisted authorization on both sides of a potential prompt.
        let secrets = self
            .with_storage(false, |db| {
                if !granted.is_empty()
                    && db.load_ext_grants()?.get(id) != Some(&granted.canonical_hash())
                {
                    return Ok(None);
                }
                let mut secrets = Vec::new();
                for (&name, key) in &passwords {
                    let secret = if db.has_ext_secret(id, key)? {
                        db.get_ext_secret(id, key)?
                    } else {
                        None
                    };
                    secrets.push((name, secret));
                }
                Ok(Some(secrets))
            })?
            .ok_or("Extension authorization has changed")?;
        for (name, secret) in secrets {
            values.remove(name);
            if let Some(bytes) = secret.filter(|v| !v.is_empty()) {
                let text =
                    std::str::from_utf8(&bytes).map_err(|_| "Invalid password preference")?;
                values.insert(name.clone(), text.to_owned());
            } else if required.contains(name) {
                return Err(format!(
                    "Missing password. Run: aerocast plugin set-password {id} {name}"
                ));
            }
        }
        if self.check_unlocked()? != epoch {
            return Err("Session changed".into());
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::MockPlatformBackend;
    use cast_storage::Store;

    fn manifest() -> PluginManifest {
        PluginManifest::from_raycast_package_json(
            r#"{
          "name":"demo","title":"Demo","version":"1.0.0",
          "preferences":[{"name":"region","title":"Region","type":"textfield","default":"global"},
                         {"name":"color","title":"Color","type":"password"}],
          "commands":[{"name":"one","title":"One","mode":"view","preferences":[
            {"name":"region","title":"Region","type":"textfield","default":"local"},
            {"name":"nickname","title":"Nickname","type":"password","required":true}]},
            {"name":"two","title":"Two","mode":"view","preferences":[
            {"name":"account","title":"Account","type":"textfield","required":true}]}]
        }"#,
        )
        .unwrap()
    }

    fn bridge() -> DaemonHostBridge {
        let (sender, _) = BrainSender::channel(0);
        DaemonHostBridge::new(
            Arc::new(MockPlatformBackend::default()),
            Arc::new(Mutex::new(Some(Store::memory().unwrap()))),
            sender,
            Default::default(),
        )
    }

    #[test]
    fn password_preference_overrides_rejected_before_activation() {
        for name in ["color", "nickname"] {
            let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
            cfg.plugin_overrides
                .entry("ext.demo".into())
                .or_default()
                .preferences
                .insert(name.into(), "do-not-echo".into());
            let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend::default());
            let err = crate::index_catalog(
                cfg,
                &backend,
                vec![manifest()],
                &HashMap::new(),
                crate::CatalogLoad::Startup,
            )
            .err()
            .expect("plaintext accepted");
            assert!(err.contains(name) && !err.contains("do-not-echo"));
        }
    }

    #[test]
    fn password_preference_scope_defaults_and_required() {
        let bridge = bridge();
        let m = manifest();
        let resolve = |cmd, values| bridge.resolve_preferences(&m, cmd, values, &m.capabilities);
        assert!(
            resolve("one", BTreeMap::new())
                .unwrap_err()
                .contains("nickname")
        );
        assert!(
            resolve("two", BTreeMap::new())
                .unwrap_err()
                .contains("account")
        );
        bridge
            .with_storage(true, |db| {
                db.put_ext_secret("ext.demo", "__preference__:nickname", b"private", 1)?;
                db.put_ext_secret("ext.demo", "__preference__:color", b"shared", 1)
            })
            .unwrap();
        let one = resolve("one", BTreeMap::new()).unwrap();
        assert_eq!(one["region"], "local");
        assert_eq!(one["nickname"], "private");
        let two = resolve("two", BTreeMap::from([("account".into(), "bob".into())])).unwrap();
        assert_eq!(two["region"], "global");
        assert_eq!(two["color"], "shared");
        assert!(!two.contains_key("nickname"));
        let custom = resolve("one", BTreeMap::from([("region".into(), "custom".into())])).unwrap();
        assert_eq!(custom["region"], "custom");
    }

    #[test]
    fn password_preference_unauthorized_never_unlocks() {
        let bridge = bridge();
        let mut m = manifest();
        m.capabilities.clipboard_write = true;
        assert!(
            bridge
                .resolve_preferences(&m, "one", BTreeMap::new(), &m.capabilities)
                .is_err()
        );
        assert!(
            bridge
                .resolve_preferences(&m, "one", BTreeMap::new(), &CapabilitySet::default())
                .is_err()
        );
        assert_eq!(
            bridge.store.lock().unwrap().as_ref().unwrap().key_state(),
            cast_storage::KeyStateKind::Locked
        );
    }
}
