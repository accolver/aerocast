//! Ordered root catalog pins. Only the action panel receives management actions,
//! so pinning never replaces a provider's primary or secondary shortcut.
use super::*;

const PIN: &str = "builtin.favorites:pin";
const UNPIN: &str = "builtin.favorites:unpin";
const UP: &str = "builtin.favorites:up";
const DOWN: &str = "builtin.favorites:down";

enum Edit {
    Pin(StableCommandKey),
    Unpin(usize),
    Swap(usize, usize),
}

impl LauncherState {
    /// Restore the daemon's ordered stable keys before showing the launcher.
    /// Unavailable providers may return on a later catalog refresh.
    pub fn set_favorites(&mut self, keys: Vec<String>) {
        let mut seen = HashSet::new();
        self.favorites = keys
            .into_iter()
            .map(StableCommandKey)
            .filter(|key| {
                key.plugin_id().is_some_and(|s| !s.is_empty())
                    && key.command_id().is_some_and(|s| !s.is_empty())
                    && seen.insert(key.clone())
            })
            .collect();
    }

    pub(super) fn favorite_ranks(&self, query: &str) -> HashMap<&StableCommandKey, usize> {
        if self.favorites.is_empty()
            || !query.trim().is_empty()
            || !self.plugins.is_active(&PluginId::new("builtin.favorites"))
        {
            return HashMap::new();
        }
        self.favorites
            .iter()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect()
    }

    fn favorite_actions(&self, target: &ItemId) -> Vec<(ActionNode, Edit)> {
        if !target.0.starts_with("catalog:")
            || self.active_root_query().is_none()
            || !self.plugins.is_active(&PluginId::new("builtin.favorites"))
        {
            return Vec::new();
        }
        let Some(item) = self.ranked.iter().find(|item| &item.id == target) else {
            return Vec::new();
        };
        // Exclude picker children even when surfaced by an exact root search.
        let is_root = |key: &StableCommandKey| {
            self.by_key.get(key).is_some_and(|entry| {
                self.search_index
                    .candidates(None, "")
                    .any(|(id, child)| !child && id == *entry)
            })
        };
        if !is_root(&item.stable_key) {
            return Vec::new();
        }
        let mut actions = Vec::new();
        let mut add = |id: &str, title: &str, edit| {
            if !item.actions.iter().any(|a| a.id.0 == id) {
                actions.push((
                    ActionNode {
                        id: ActionId(id.into()),
                        title: title.into(),
                        shortcut: None,
                        destructive: false,
                        section: Some("Favorites".into()),
                    },
                    edit,
                ));
            }
        };
        if let Some(index) = self.favorites.iter().position(|k| k == &item.stable_key) {
            add(UNPIN, "Unpin from Favorites", Edit::Unpin(index));
            let available = |i: &usize| is_root(&self.favorites[*i]);
            if let Some(prev) = (0..index).rev().find(available) {
                add(UP, "Move Favorite Up", Edit::Swap(index, prev));
            }
            if let Some(next) = (index + 1..self.favorites.len()).find(available) {
                add(DOWN, "Move Favorite Down", Edit::Swap(index, next));
            }
        } else {
            add(PIN, "Pin to Favorites", Edit::Pin(item.stable_key.clone()));
        }
        actions
    }

    pub(super) fn append_favorite_actions(&mut self) {
        let OverlayState::Visible {
            action_panel: Some(panel),
            ..
        } = &self.overlay
        else {
            return;
        };
        let Some(target) = &panel.target_item_id else {
            return;
        };
        let actions = self.favorite_actions(target);
        if let OverlayState::Visible {
            action_panel: Some(panel),
            ..
        } = &mut self.overlay
        {
            for (action, _) in actions {
                panel.all_actions.push(action.clone());
                panel.filtered_actions.push(action);
            }
        }
    }

    pub(super) fn run_favorite_action(
        &mut self,
        target: &ItemId,
        action: &ActionId,
        wall_now: SimWallTime,
    ) -> Option<CoreEffect> {
        if !matches!(action.0.as_str(), PIN | UNPIN | UP | DOWN) {
            return None;
        }
        let (_, edit) = self
            .favorite_actions(target)
            .into_iter()
            .find(|(a, _)| a.id == *action)?;
        match edit {
            Edit::Pin(key) => self.favorites.push(key),
            Edit::Unpin(i) => {
                self.favorites.remove(i);
            }
            Edit::Swap(i, j) => self.favorites.swap(i, j),
        }
        self.recompute_root_items(wall_now);
        if let OverlayState::Visible { stack, .. } = &mut self.overlay {
            if let Some(frame) = stack.first_mut() {
                if let FrameKind::RootSearch { rendered_items, .. } = &frame.kind {
                    if let Some(index) = rendered_items.iter().position(|item| &item.id == target) {
                        frame.selected_index = Some(index);
                    }
                }
            }
        }
        Some(CoreEffect::SaveFavorites(
            self.favorites.iter().map(|k| k.0.clone()).collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_manifest;
    use cast_platform::OsProfile;
    use cast_protocol::IconSpec;

    fn launcher(enabled: bool, saved: &[&str]) -> LauncherState {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        config
            .plugin_overrides
            .entry("builtin.favorites".into())
            .or_default()
            .enabled = enabled;
        let mut state = LauncherState::new(config, BackendCapabilities::GLOBAL_HOTKEYS);
        state
            .configure_plugins(
                [
                    test_manifest("builtin.apps"),
                    test_manifest("builtin.favorites"),
                    test_manifest("builtin.themes"),
                ],
                &HashMap::new(),
            )
            .unwrap();
        state.set_favorites(saved.iter().map(|s| s.to_string()).collect());
        let apps = PluginId::new("builtin.apps");
        let entries = ["Alpha", "Beta", "Gamma"]
            .into_iter()
            .map(|title| CatalogEntry {
                stable_key: StableCommandKey::new(apps.as_str(), title),
                plugin_id: apps.clone(),
                title: title.into(),
                subtitle: None,
                keywords: Vec::new(),
                icon: IconSpec::Symbol("app".into()),
                category: "Application".into(),
                priority: 0,
                actions: vec![ActionNode {
                    id: ActionId("open".into()),
                    title: "Open".into(),
                    shortcut: None,
                    destructive: false,
                    section: None,
                }],
                payload: BTreeMap::new(),
            })
            .collect();
        state
            .set_plugin_entries(&apps, entries, SimWallTime(0))
            .unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        state
    }

    fn send(state: &mut LauncherState, intent: UiIntent) -> Vec<CoreEffect> {
        state.handle_intent(intent, SimInstant(1), SimWallTime(1))
    }

    fn panel(state: &mut LauncherState) -> ActionPanelModel {
        let (ticket, _) = state.active_root_query().unwrap();
        send(
            state,
            UiIntent::ToggleActionPanel {
                session_id: ticket.session,
                frame_id: ticket.frame,
            },
        );
        state.snapshot().action_panel.unwrap()
    }

    fn edit(state: &mut LauncherState, id: &str) -> Vec<String> {
        let session_id = state.active_root_query().unwrap().0.session;
        let panel = panel(state);
        let row = panel.actions.iter().find(|a| a.id.0 == id).unwrap();
        send(
            state,
            UiIntent::ActionPanelQueryChanged {
                session_id,
                query: row.title.clone(),
            },
        );
        let run = |revision| UiIntent::ActionPanelRunSelected {
            session_id,
            revision,
            action_id: row.id.clone(),
        };
        assert!(send(state, run(panel.revision + 1)).is_empty());
        let effects = send(state, run(panel.revision));
        assert!(state.snapshot().action_panel.is_none());
        assert!(state.frecency.is_empty());
        let [CoreEffect::SaveFavorites(keys)] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        keys.clone()
    }

    #[test]
    fn floating_panel_click_requires_current_row() {
        let mut state = launcher(true, &[]);
        let session_id = state.active_root_query().unwrap().0.session;
        let panel = panel(&mut state);
        let index = panel.actions.iter().position(|a| a.id.0 == PIN).unwrap();
        let click = |revision, index| UiIntent::ActionPanelClick {
            session_id, revision, index, action_id: ActionId(PIN.into()),
        };
        assert!(send(&mut state, click(panel.revision + 1, index)).is_empty());
        assert!(send(&mut state, click(panel.revision, index + 1)).is_empty());
        assert_eq!(state.snapshot().action_panel, Some(panel.clone()));
        assert!(matches!(send(&mut state, click(panel.revision, index)).as_slice(), [CoreEffect::SaveFavorites(_)]));
    }

    #[test]
    fn compact_command_expires_when_the_catalog_changes() {
        let mut state = launcher(true, &[]);
        state.config.plugin_overrides.entry("builtin.themes".into()).or_default()
            .preferences.insert("window-mode".into(), "compact".into());
        let key = StableCommandKey::new("builtin.apps", "Gamma");
        let intent = state.focus_command(&key, None, SimInstant(10), SimWallTime(10))
            .unwrap().unwrap();
        let mut replacement = state.entries[state.by_key[&key]].clone();
        replacement.actions[0].destructive = true;
        state.set_plugin_entries(&PluginId::new("builtin.apps"), vec![replacement], SimWallTime(11)).unwrap();
        let effects = state.handle_intent(intent, SimInstant(12), SimWallTime(12));
        assert!(!effects.iter().any(|e| matches!(e, CoreEffect::ExecutePluginAction { .. })));
    }

    #[test]
    fn compact_home_accepts_explicit_commands_outside_favorites() {
        for favorites in [false, true] {
            let mut state = launcher(true, &["builtin.apps:Beta"]);
            let prefs = &mut state.config.plugin_overrides.entry("builtin.themes".into()).or_default().preferences;
            prefs.insert("window-mode".into(), "compact".into());
            if favorites {
                prefs.insert("compact-favorites".into(), "on".into());
            }
            let key = StableCommandKey::new("builtin.apps", "Gamma");
            let intent = state.focus_command(&key, None, SimInstant(10), SimWallTime(10))
                .unwrap().unwrap();
            let effects = state.handle_intent(intent.clone(), SimInstant(11), SimWallTime(11));
            assert!(effects.iter().any(|effect| matches!(effect,
                CoreEffect::ExecutePluginAction { stable_key, .. } if stable_key == &key
            )));
            let ViewNode::List { sections, .. } = state.snapshot().active_view.unwrap() else { panic!() };
            assert!(!sections.iter().flat_map(|s| &s.items).any(|i| i.stable_key == key));
            assert!(state.handle_intent(intent, SimInstant(12), SimWallTime(12)).is_empty());
        }
    }

    #[test]
    fn compact_home_only_selects_visible_favorites_and_expands_on_search() {
        let mut state = launcher(true, &["builtin.apps:Beta"]);
        let (ticket, _) = state.active_root_query().unwrap();
        let query = |text: &str| UiIntent::QueryChanged {
            session_id: ticket.session,
            frame_id: ticket.frame,
            query: text.into(),
        };
        let prefs = state.config.plugin_overrides.entry("builtin.themes".into()).or_default();
        prefs.preferences.insert("window-mode".into(), "compact".into());
        send(&mut state, query("Alpha"));
        send(&mut state, query(""));
        let ViewNode::List { sections, selected_index, .. } = state.snapshot().active_view.unwrap() else { panic!() };
        assert!(sections.is_empty());
        assert_eq!(selected_index, None);
        state.config.plugin_overrides.get_mut("builtin.themes").unwrap().preferences
            .insert("compact-favorites".into(), "on".into());
        send(&mut state, query("Alpha"));
        let ViewNode::List { sections, .. } = state.snapshot().active_view.unwrap() else { panic!() };
        assert_eq!(sections[0].items[0].title, "Alpha");
        send(&mut state, query(""));
        let ViewNode::List { sections, .. } = state.snapshot().active_view.unwrap() else { panic!() };
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].items.len(), 1);
        assert_eq!(sections[0].items[0].title, "Beta");
    }

    #[test]
    fn panel_edits_skip_missing_apps_and_follow_selection() {
        let mut state = launcher(
            true,
            &[
                "builtin.apps:Beta",
                "invalid",
                "builtin.apps:Beta",
                "missing:id",
            ],
        );
        let (ticket, _) = state.active_root_query().unwrap();
        let query = |text: &str| UiIntent::QueryChanged {
            session_id: ticket.session,
            frame_id: ticket.frame,
            query: text.into(),
        };
        send(&mut state, query("Gamma"));
        assert_eq!(
            edit(&mut state, PIN),
            ["builtin.apps:Beta", "missing:id", "builtin.apps:Gamma"]
        );
        send(&mut state, query(""));
        let ViewNode::List { sections, .. } = state.snapshot().active_view.unwrap() else {
            panic!()
        };
        assert_eq!(sections[0].title.as_deref(), Some("Favorites"));
        assert_eq!(sections[0].items.len(), 2);
        assert_eq!(sections[1].items.len(), 1);
        assert_eq!(
            edit(&mut state, DOWN),
            ["builtin.apps:Gamma", "missing:id", "builtin.apps:Beta"]
        );
        assert_eq!(
            edit(&mut state, UP),
            ["builtin.apps:Beta", "missing:id", "builtin.apps:Gamma"]
        );
        assert_eq!(
            edit(&mut state, UNPIN),
            ["missing:id", "builtin.apps:Gamma"]
        );
        assert_eq!(state.ranked[0].title, "Gamma");
        send(&mut state, query("a"));
        assert_eq!(state.ranked[0].title, "Alpha");
    }

    #[test]
    fn disabled_plugin_removes_ranking_and_actions() {
        let mut state = launcher(false, &["builtin.apps:Gamma"]);
        assert_eq!(state.ranked[0].title, "Alpha");
        assert_eq!(panel(&mut state).actions.len(), 1);
    }
}
