//! Session-only recall. Never save query text, payloads or result labels.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct Recall {
    entry: EntryId,
    prefix_len: usize,
}

impl LauncherState {
    pub(super) fn remember_search(&mut self, entry: &CatalogEntry, query: &str) {
        // Only accept a literal prefix of a public, built-in catalog title.
        // Fuzzy matches, arguments, scoped searches and dynamic providers
        // cannot contribute arbitrary text to recall.
        if !self.config.search.search_history
            || !matches!(
                entry.plugin_id.as_str(),
                "builtin.apps"
                    | "builtin.system"
                    | "builtin.settings"
                    | "builtin.themes"
                    | "builtin.emoji"
            )
            || !(1..=48).contains(&query.len())
            || !query.bytes().all(|c| c.is_ascii_alphabetic() || c == b' ')
            || query.trim() != query
            || !entry
                .title
                .get(..query.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(query))
            || self.active_root_query().is_none_or(|(_, q)| q != query)
            || self.is_scoped_root_query()
        {
            return;
        }
        self.search_history = self.by_key.get(&entry.stable_key).map(|&entry| Recall {
            entry,
            prefix_len: query.len(),
        });
    }

    pub(super) fn recall_search(
        &self,
        session: SessionId,
        frame: FrameId,
        generation: ViewGen,
    ) -> Option<String> {
        let recall = self.search_history.as_ref()?;
        let OverlayState::Visible {
            session_id,
            stack,
            action_panel: None,
            confirmation: None,
            ..
        } = &self.overlay
        else {
            return None;
        };
        let [root] = stack.as_slice() else {
            return None;
        };
        if !self.config.search.search_history
            || session != *session_id
            || frame != root.frame_id
            || generation != root.view_gen
            || root.is_extension
            || root.private.is_some()
            || root.search.is_some()
            || root.selected_index.is_some_and(|i| i != 0)
            || !matches!(&root.kind, FrameKind::RootSearch { query, .. } if query.is_empty())
        {
            return None;
        }
        let entry = self.entries.get(recall.entry)?;
        if !self.plugins.is_active(&entry.plugin_id) {
            return None;
        }
        self.titles
            .get(recall.entry)?
            .get(..recall.prefix_len)
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_manifest;
    use cast_platform::OsProfile;
    use cast_protocol::IconSpec;

    fn row(provider: &str, title: &str, action: &str) -> CatalogEntry {
        CatalogEntry {
            stable_key: StableCommandKey::new(provider, "search"),
            plugin_id: PluginId::new(provider),
            title: title.into(),
            subtitle: None,
            keywords: vec![],
            icon: IconSpec::Symbol("app".into()),
            category: "Command".into(),
            priority: 0,
            actions: vec![ActionNode {
                id: ActionId(action.into()),
                title: action.into(),
                shortcut: None,
                destructive: false,
                section: None,
            }],
            payload: BTreeMap::new(),
        }
    }

    fn launcher(config: &str) -> LauncherState {
        let config = AeroCastConfig::parse_for_profile(config, OsProfile::Macos).unwrap();
        let mut state = LauncherState::new(config, BackendCapabilities::all());
        state
            .configure_plugins(
                [
                    test_manifest("builtin.apps"),
                    test_manifest("builtin.settings"),
                ],
                &HashMap::new(),
            )
            .unwrap();
        state
            .set_plugin_entries(
                &PluginId::new("builtin.apps"),
                vec![row("builtin.apps", "Safari", "open")],
                SimWallTime(0),
            )
            .unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        state
    }

    fn send(
        state: &mut LauncherState,
        make: impl FnOnce(SessionId, FrameId, ViewGen, &[ListItem]) -> UiIntent,
    ) {
        let snapshot = state.snapshot();
        let Some(ViewNode::List {
            frame_id,
            view_gen,
            sections,
            ..
        }) = snapshot.active_view
        else {
            panic!()
        };
        let items = sections
            .into_iter()
            .flat_map(|s| s.items)
            .collect::<Vec<_>>();
        let intent = make(snapshot.session_id.unwrap(), frame_id, view_gen, &items);
        state.handle_intent(intent, SimInstant(1), SimWallTime(1));
    }

    fn type_query(state: &mut LauncherState, query: &str) {
        send(state, |session_id, frame_id, _, _| UiIntent::QueryChanged {
            session_id,
            frame_id,
            query: query.into(),
        });
    }

    fn activate(state: &mut LauncherState) {
        send(state, |session_id, frame_id, view_gen, rows| {
            UiIntent::ActivateSelection {
                session_id,
                frame_id,
                view_gen,
                target_item_id: rows[0].id.clone(),
                action_id: rows[0].actions[0].id.clone(),
            }
        });
    }

    fn up(state: &mut LauncherState) {
        send(state, |session_id, frame_id, view_gen, _| {
            UiIntent::MoveSelection {
                session_id,
                frame_id,
                view_gen,
                delta: -1,
            }
        });
    }

    #[test]
    fn search_history_requires_opt_in_empty_root_and_unlocked_session() {
        for config in ["", "[search]\nsearch-history = true"] {
            let mut state = launcher(config);
            type_query(&mut state, "saf");
            activate(&mut state);
            type_query(&mut state, "sa");
            up(&mut state);
            assert_eq!(state.active_root_query().unwrap().1, "sa");
            type_query(&mut state, "");
            send(&mut state, |session_id, frame_id, _, _| {
                UiIntent::MoveSelection {
                    session_id,
                    frame_id,
                    view_gen: ViewGen(0),
                    delta: -1,
                }
            });
            assert_eq!(state.active_root_query().unwrap().1, "");
            up(&mut state);
            assert_eq!(
                state.active_root_query().unwrap().1,
                if config.is_empty() { "" } else { "saf" }
            );
            state.on_session_locked();
            assert!(state.search_history.is_none());
        }
    }

    #[test]
    fn theme_picker_single_search_result_waits_for_navigation_and_enter() {
        for mode in ["System", "Custom · AeroCast Light"] {
            let mut state = launcher("");
            state.push_search_view(PluginId::new("builtin.settings"), "Settings".into(), true);
            type_query(&mut state, "Tokyo Night");
            let (ticket, _, _) = state.active_search().unwrap();
            let mut theme = row("builtin.settings", "Theme", "preset:tokyo-night");
            theme.payload.insert("setting".into(), "theme.preset".into());
            theme.payload.insert("current".into(), mode.into());
            assert!(state.finish_search(ticket, Ok(vec![theme])));
            send(&mut state, |session_id, frame_id, view_gen, items| {
                UiIntent::ToggleSelectionActionPanel {
                    session_id,
                    frame_id,
                    view_gen,
                    target_item_id: items[0].id.clone(),
                }
            });
            let enter = |state: &LauncherState| {
                state.snapshot().action_panel.unwrap().run_selected(ticket.session)
            };
            assert!(enter(&state).is_none());
            state.assert_invariants().unwrap();
            send(&mut state, |session_id, _, _, _| UiIntent::ActionPanelMove {
                session_id, delta: 1,
            });
            let effects = state.handle_intent(enter(&state).unwrap(), SimInstant(2), SimWallTime(2));
            assert!(matches!(effects.as_slice(),
                [CoreEffect::ExecutePluginAction { action_id, .. }] if action_id.0 == "preset:tokyo-night"
            ));
        }
    }

    #[test]
    fn theme_picker_requires_navigation_before_replacing_system_or_custom() {
        for mode in ["System", "Custom · AeroCast Light"] {
            let mut state = launcher("");
            state.push_search_view(PluginId::new("builtin.settings"), "Settings".into(), true);
            let (ticket, _, _) = state.active_search().unwrap();
            let mut theme = row("builtin.settings", "Theme", "preset:dark");
            theme.actions.extend(row("builtin.settings", "Theme", "preset:light").actions);
            theme.payload.insert("setting".into(), "theme.preset".into());
            theme.payload.insert("current".into(), mode.into());
            assert!(state.finish_search(ticket, Ok(vec![theme])));
            send(&mut state, |session_id, frame_id, _, _| {
                UiIntent::ToggleActionPanel { session_id, frame_id }
            });
            let enter = |state: &mut LauncherState| {
                let panel = state.snapshot().action_panel.unwrap();
                panel.run_selected(ticket.session).map(|intent| {
                    state.handle_intent(intent, SimInstant(2), SimWallTime(2))
                })
            };
            assert!(enter(&mut state).is_none(), "{mode} replaced on open");
            for query in ["light", "missing", ""] {
                send(&mut state, |session_id, _, _, _| UiIntent::ActionPanelQueryChanged {
                    session_id, query: query.into(),
                });
                assert!(enter(&mut state).is_none(), "{mode} replaced by filter");
                state.assert_invariants().unwrap();
            }
            let navigate = |state: &mut LauncherState, delta| {
                send(state, |session_id, _, _, _| UiIntent::ActionPanelMove { session_id, delta });
            };
            navigate(&mut state, 1);
            assert_eq!(state.snapshot().action_panel.unwrap().selected_index, Some(0));
            navigate(&mut state, 1);
            assert!(matches!(
                enter(&mut state).unwrap().as_slice(),
                [CoreEffect::ExecutePluginAction { action_id, .. }] if action_id.0 == "preset:light"
            ));
        }
    }

    #[test]
    fn theme_picker_opens_and_reopens_on_saved_action() {
        let mut state = launcher("");
        state.push_search_view(PluginId::new("builtin.settings"), "Settings".into(), true);
        let (ticket, _, _) = state.active_search().unwrap();
        let mut theme = row("builtin.settings", "Theme", "preset:dark");
        theme.actions.extend(row("builtin.settings", "Theme", "preset:light").actions);
        theme.payload.insert("setting".into(), "theme.preset".into());
        theme.payload.insert("current-action".into(), "preset:light".into());
        assert!(state.finish_search(ticket, Ok(vec![theme])));
        let toggle = |session_id, frame_id, _, _: &[ListItem]| UiIntent::ToggleActionPanel {
            session_id, frame_id,
        };
        send(&mut state, toggle);
        let panel = state.snapshot().action_panel.unwrap();
        assert_eq!(panel.selected_index, Some(1));
        assert!(matches!(panel.run_selected(ticket.session),
            Some(UiIntent::ActionPanelRunSelected { action_id, .. }) if action_id.0 == "preset:light"));
        send(&mut state, |session_id, _, _, _| UiIntent::ActionPanelMove { session_id, delta: -1 });
        let moved = state.snapshot().action_panel.unwrap();
        assert_eq!(moved.selected_index, Some(0));
        let saved = Some(ActionId("preset:light".into()));
        assert_eq!(moved.theme_picker.unwrap().current, saved);
        for (query, expected) in [("zzz", None), ("", Some(1)), ("dark", Some(0))] {
            send(&mut state, |session_id, _, _, _| UiIntent::ActionPanelQueryChanged {
                session_id, query: query.into(),
            });
            let filtered = state.snapshot().action_panel.unwrap();
            assert_eq!(filtered.selected_index, expected);
            assert_eq!(filtered.theme_picker.unwrap().current, saved);
        }
        send(&mut state, |session_id, _, _, _| UiIntent::Escape { session_id });
        send(&mut state, toggle);
        assert_eq!(state.snapshot().action_panel.unwrap().selected_index, Some(1));
    }

    #[test]
    fn search_history_rejects_free_text_and_can_be_reset_in_settings() {
        let mut state = launcher("[search]\nsearch-history = true");
        for query in ["sfr", "safari secret", "https://example.com", "123456"] {
            type_query(&mut state, query);
            state.remember_search(&row("builtin.apps", "Safari", "open"), query);
            assert!(state.search_history.is_none());
        }
        type_query(&mut state, "saf");
        activate(&mut state);
        assert!(state.search_history.is_some());
        state.push_search_view(PluginId::new("builtin.settings"), "Settings".into(), true);
        up(&mut state);
        let (ticket, _, query) = state.active_search().unwrap();
        assert!(query.is_empty());
        assert!(state.finish_search(
            ticket,
            Ok(vec![row(
                "builtin.settings",
                "Reset Search History",
                "reset-search-history"
            )])
        ));
        activate(&mut state);
        assert!(state.search_history.is_none());
    }
}
