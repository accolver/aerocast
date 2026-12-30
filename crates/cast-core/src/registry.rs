//! Provider policy resolution and atomic catalog installation.
use super::*;

#[derive(Debug, Clone)]
pub struct RegisteredPlugin {
    pub manifest: PluginManifest,
    pub enabled: bool,
    pub priority: i32,
    pub approved_cap_hash: Option<[u8; 32]>,
}

impl RegisteredPlugin {
    pub fn is_authorized(&self) -> bool {
        if self.manifest.id.is_builtin() || self.manifest.capabilities.is_empty() {
            return true;
        }
        self.approved_cap_hash == Some(self.manifest.capabilities.canonical_hash())
    }
}

/// Universal microkernel registry for Tier 0–3 plugins (`I11`).
#[derive(Debug, Clone, Default)]
pub struct PluginRegistry {
    plugins: BTreeMap<PluginId, RegisteredPlugin>,
    superseded: HashSet<PluginId>,
}

impl PluginRegistry {
    pub fn register(
        &mut self,
        manifest: PluginManifest,
        enabled: bool,
        priority: i32,
    ) -> Result<(), String> {
        let mut next = self.clone();
        next.plugins.insert(
            manifest.id.clone(),
            RegisteredPlugin {
                manifest,
                enabled,
                priority,
                approved_cap_hash: None,
            },
        );
        next.resolve()?;
        *self = next;
        Ok(())
    }

    pub fn approve_capabilities(&mut self, id: &PluginId, hash: [u8; 32]) -> Result<(), String> {
        let mut next = self.clone();
        if let Some(p) = next.plugins.get_mut(id) {
            p.approved_cap_hash = Some(hash);
        }
        next.resolve()?;
        *self = next;
        Ok(())
    }

    // Each connected component must be a chain. Resolve from the outermost
    // replacement inward: a suppressed provider cannot itself suppress another.
    fn resolve(&mut self) -> Result<(), String> {
        let mut edges = BTreeMap::new();
        let mut targets = HashSet::new();
        for (id, plugin) in &self.plugins {
            if plugin.enabled && plugin.is_authorized() {
                if let Some(target) = &plugin.manifest.replaces {
                    if !targets.insert(target.clone()) {
                        return Err(format!("multiple replacements for {}", target.as_str()));
                    }
                    edges.insert(id.clone(), target.clone());
                }
            }
        }
        self.superseded.clear();
        for start in self.plugins.keys().filter(|id| !targets.contains(*id)) {
            let mut id = start.clone();
            while let Some(target) = edges.remove(&id) {
                if !self.superseded.contains(&id) {
                    self.superseded.insert(target.clone());
                }
                id = target;
            }
        }
        if !edges.is_empty() {
            return Err("cyclic plugin replacement".into());
        }
        Ok(())
    }

    pub fn is_active(&self, id: &PluginId) -> bool {
        if self.superseded.contains(id) {
            return false;
        }
        self.plugins
            .get(id)
            .map(|p| p.enabled && p.is_authorized())
            .unwrap_or(false)
    }

    pub fn priority_of(&self, id: &PluginId) -> i32 {
        self.plugins.get(id).map(|p| p.priority).unwrap_or(0)
    }

    pub fn iter(&self) -> impl Iterator<Item = &RegisteredPlugin> {
        self.plugins.values()
    }

    pub fn get(&self, id: &PluginId) -> Option<&RegisteredPlugin> {
        self.plugins.get(id)
    }
}

impl LauncherState {
    pub fn config(&self) -> &AeroCastConfig {
        &self.config
    }

    pub fn plugins(&self) -> &PluginRegistry {
        &self.plugins
    }

    pub fn is_locked(&self) -> bool {
        self.session_locked
    }

    /// Fail closed when a persisted revocation cannot be followed by a full reload.
    pub fn retire_extension(&mut self, id: &PluginId, now: SimInstant, wall: SimWallTime) {
        if id.is_builtin() {
            return;
        }
        self.hide(false, now);
        self.clear_stashed_form();
        if self.plugins.is_active(id) {
            self.set_plugin_entries(id, Vec::new(), wall)
                .expect("empty replacement for an active extension");
        }
        if let Some(plugin) = self.plugins.plugins.get_mut(id) {
            plugin.approved_cap_hash = None;
            plugin.enabled = false;
        }
    }

    /// Resolve all grants and replacements before indexing any providers.
    pub fn configure_plugins(
        &mut self,
        manifests: impl IntoIterator<Item = PluginManifest>,
        grants: &HashMap<String, [u8; 32]>,
    ) -> Result<(), String> {
        let mut plugins = PluginRegistry::default();
        for manifest in manifests {
            manifest.validate().map_err(|e| e.to_string())?;
            let id = manifest.id.clone();
            if plugins.get(&id).is_some() {
                return Err(format!("duplicate plugin {}", id.as_str()));
            }
            let enabled = self.config.is_plugin_enabled(manifest.id.as_str());
            let priority = self
                .config
                .plugin_overrides
                .get(manifest.id.as_str())
                .map(|o| o.priority)
                .unwrap_or(0);
            let approved_cap_hash = grants.get(id.as_str()).copied();
            plugins.plugins.insert(
                id,
                RegisteredPlugin {
                    manifest,
                    enabled,
                    priority,
                    approved_cap_hash,
                },
            );
        }
        plugins.resolve()?;
        self.hide(false, SimInstant(0));
        self.clear_stashed_form();
        self.entries.clear();
        self.titles.clear();
        self.by_key.clear();
        self.search_index = scope::SearchIndex::default();
        self.plugins = plugins;
        Ok(())
    }

    /// Commit a fully indexed configuration without resetting live clocks,
    /// session IDs, lock state or accumulated frecency.
    pub fn install_catalog(&mut self, staged: Self, now: SimInstant, wall: SimWallTime) {
        self.install_catalog_with_settings(staged, now, wall, None);
    }

    /// Publish freshly computed Settings rows without changing the visible frame identity.
    pub fn install_catalog_with_settings(
        &mut self,
        staged: Self,
        now: SimInstant,
        wall: SimWallTime,
        settings_rows: Option<Result<cast_plugin_api::ListSearchResult, String>>,
    ) {
        let settings = self.settings_positions();
        let preserve_settings = if settings_rows.is_some() && !settings.is_empty() {
            self.active_search()
                .map(|(ticket, _, query)| (ticket.session, ticket.frame, query.to_owned()))
        } else {
            None
        };
        let origin = match &self.overlay {
            OverlayState::Visible { origin_app, .. } => Some(origin_app.clone()),
            _ => None,
        };
        self.hide_after_action(now);
        if self.config.clipboard != staged.config.clipboard {
            self.clipboard_index.clear();
        }
        self.search_history = None;
        self.config = staged.config;
        self.plugins = staged.plugins;
        self.entries = staged.entries;
        self.titles = staged.titles;
        self.by_key = staged.by_key;
        self.search_index = staged.search_index;
        self.hud = None;
        if let Some(origin) = origin {
            self.show(origin, now, wall);
            for position in settings {
                self.restore_settings(position);
            }
            if let (Some((old_session, old_frame, query)), Some(rows)) =
                (preserve_settings, settings_rows)
                && let OverlayState::Visible { session_id, stack, .. } = &mut self.overlay
                && let Some(frame) = stack.last_mut().filter(|frame| frame.search.is_some())
                && let FrameKind::RootSearch {
                    query: current_query,
                    ..
                } = &mut frame.kind
            {
                // Retain UI identity for focus and scroll; the new generations
                // still reject actions and results from before this reload.
                *session_id = old_session;
                frame.frame_id = old_frame;
                *current_query = query;
                if let Some((ticket, _, _)) = self.active_search() {
                    self.finish_list_search(ticket, rows);
                }
            }
        }
    }
}
