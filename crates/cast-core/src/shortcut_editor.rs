//! Recorder targets come from validated search rows or the current action panel,
//! never from a key supplied by the renderer.
use super::*;
use cast_platform::hotkey::canonical;
use cast_protocol::{ShortcutEdit, ShortcutRecorder};

const EDITOR: &str = "builtin.shortcuts";
const LAUNCHER: &str = "general.hotkey";
const ASSIGN: &str = "builtin.shortcuts:assign";
const ALIAS: &str = "builtin.shortcuts:alias";

/// Match the words people type as well as the provider's label. Don't index
/// action IDs: for some providers they contain opaque tokens.
pub(super) fn action_matches(action: &ActionNode, query: &str) -> bool {
    let title = action.title.to_lowercase();
    if title.contains(query) {
        return true;
    }
    if action.id.0.starts_with("preset:") {
        return action
            .section
            .as_ref()
            .is_some_and(|s| s.eq_ignore_ascii_case(query));
    }
    let aliases = match action.id.0.as_str() {
        ASSIGN => "assign record shortcut hotkey keybinding",
        ALIAS => "edit assign keyword alias",
        "reveal" => "show reveal finder file manager explorer",
        "create_note" => "create new blank note",
        "compose_email" => "write new mail message email",
        _ if title.contains("url") => "link",
        _ if title.contains("link") => "url",
        _ => "",
    };
    query
        .split_whitespace()
        .all(|word| title.contains(word) || aliases.contains(word))
}

impl LauncherState {
    fn editable_catalog_item(&self, target: &ItemId) -> Option<&ListItem> {
        if !target.0.starts_with("catalog:")
            || self.active_root_query().is_none()
            || !self.plugins.is_active(&PluginId::new(EDITOR))
        {
            return None;
        }
        let item = self.ranked.iter().find(|item| &item.id == target)?;
        let key = item.stable_key.as_str();
        if key.starts_with("builtin.settings:setting:")
            || !self.hotkey_available(key)
            || item
                .actions
                .iter()
                .any(|a| matches!(a.id.0.as_str(), ASSIGN | ALIAS))
        {
            return None;
        }
        Some(item)
    }

    pub(super) fn append_shortcut_actions(&mut self) {
        let OverlayState::Visible {
            action_panel: Some(panel),
            ..
        } = &self.overlay
        else {
            return;
        };
        let Some(item) = panel
            .target_item_id
            .as_ref()
            .and_then(|t| self.editable_catalog_item(t))
        else {
            return;
        };
        let key = item.stable_key.as_str();
        let hotkey = if self.config.hotkeys.contains_key(key) {
            "Edit Hotkey"
        } else {
            "Assign Hotkey"
        };
        let alias = if self.config.aliases.contains_key(key) {
            "Edit Alias"
        } else {
            "Assign Alias"
        };
        if let OverlayState::Visible {
            action_panel: Some(panel),
            ..
        } = &mut self.overlay
        {
            for (id, title) in [(ASSIGN, hotkey), (ALIAS, alias)] {
                let action = ActionNode {
                    id: ActionId(id.into()),
                    title: title.into(),
                    shortcut: None,
                    destructive: false,
                    section: Some("AeroCast".into()),
                };
                panel.all_actions.push(action.clone());
                panel.filtered_actions.push(action);
            }
        }
    }

    pub(super) fn run_shortcut_action(&mut self, target: &ItemId, id: &ActionId) -> bool {
        if !matches!(id.0.as_str(), ASSIGN | ALIAS) {
            return false;
        }
        let Some(item) = self.editable_catalog_item(target) else {
            return false;
        };
        self.start_recorder(item.stable_key.0.clone(), item.title.clone(), id.0 == ALIAS);
        true
    }

    /// Desktop grabs may deliver the chord to the daemon instead of the window.
    /// Keep the recorder modal and show the same conflict as a local keypress.
    pub fn capture_registered_shortcut(&mut self, chord: &str) -> bool {
        let OverlayState::Visible {
            session_id,
            action_panel: Some(panel),
            confirmation: None,
            ..
        } = &self.overlay
        else {
            return false;
        };
        let Some(recorder) = &panel.recorder else {
            return false;
        };
        if !recorder.alias && !self.session_locked {
            self.edit_shortcut(
                *session_id,
                panel.revision,
                ShortcutEdit::Input(chord.into()),
            );
        }
        true
    }

    pub(super) fn open_shortcut_editor(&mut self, effect: &CoreEffect, title: &str) -> bool {
        let CoreEffect::ExecutePluginAction {
            plugin_id,
            action_id,
            payload,
            ..
        } = effect
        else {
            return false;
        };
        if plugin_id.as_str() == "builtin.settings"
            && action_id.0 == "record-launcher"
            && payload.get("setting").is_some_and(|path| path == LAUNCHER)
        {
            self.start_recorder(LAUNCHER.into(), title.to_owned(), false);
            return true;
        }
        if plugin_id.as_str() != EDITOR || !matches!(action_id.0.as_str(), "record" | "edit-alias")
        {
            return false;
        }
        let Some(key) = payload.get("key") else {
            return false;
        };
        self.start_recorder(key.clone(), title.to_owned(), action_id.0 == "edit-alias");
        true
    }

    fn start_recorder(&mut self, key: String, title: String, alias: bool) {
        let OverlayState::Visible { action_panel, .. } = &mut self.overlay else {
            return;
        };
        let bindings = if alias {
            &self.config.aliases
        } else {
            &self.config.hotkeys
        };
        self.next_view_gen += 1;
        *action_panel = Some(ActionPanelState {
            theme_picker: None,
            revision: self.next_view_gen,
            recorder: Some(ShortcutRecorder {
                current: if key == LAUNCHER {
                    Some(self.config.general.hotkey.clone())
                } else {
                    bindings.get(&key).cloned()
                },
                key,
                title,
                alias,
                candidate: None,
                error: None,
            }),
            system: HashMap::new(),
            filter_query: String::new(),
            all_actions: vec![],
            filtered_actions: vec![],
            selected_index: None,
            target_item_id: None,
        });
    }

    pub(super) fn edit_shortcut(
        &mut self,
        session: SessionId,
        revision: u64,
        edit: ShortcutEdit,
    ) -> Option<CoreEffect> {
        let OverlayState::Visible {
            session_id,
            stack,
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return None;
        };
        let panel = action_panel.as_mut()?;
        if *session_id != session || panel.revision != revision {
            return None;
        }
        if let ShortcutEdit::Start(id) = edit {
            let action = panel.filtered_actions.get(panel.selected_index?)?;
            if action.id != id || id.0.trim().is_empty() || id.0.chars().any(char::is_control) {
                return None;
            }
            let mut title = action.title.clone();
            if matches!(id.0.as_str(), ASSIGN | ALIAS)
                && let Some(target) = panel.target_item_id.clone()
            {
                self.run_shortcut_action(&target, &id);
                return None;
            }
            let frame = stack.last()?;
            let mut key = if panel.system.is_empty() {
                frame.context_hotkey_key(&id)
            } else {
                AeroCastConfig::scoped_hotkey("builtin.system", &id.0)
            };
            if let Some(target) = &panel.target_item_id
                && let FrameKind::RootSearch { rendered_items, .. } = &frame.kind
            {
                let item = rendered_items.iter().find(|i| &i.id == target)?;
                if frame.owner_plugin.as_str() == EDITOR
                    && matches!(id.0.as_str(), "record" | "edit-alias")
                {
                    let title = item.title.clone();
                    let target = target.clone();
                    let effect = self.search_action(&target, &id)?;
                    self.open_shortcut_editor(&effect, &title);
                    return None;
                }
                if frame.owner_plugin.as_str() == "core.root"
                    && item.id.0.starts_with("catalog:")
                    && let Some(entry_id) = self.by_key.get(&item.stable_key)
                    && let Some(entry) = self.entries.get(*entry_id)
                    && let Some(index) = entry.actions.iter().position(|a| a.id == id)
                {
                    key = entry.stable_key.0.clone();
                    if index > 0 {
                        key.push('#');
                        key.push_str(&id.0);
                        if self.app_action_entry(&entry.stable_key, &id).is_none()
                            && self.catalog_binding(&key) != Some((*entry_id, Some(id.clone())))
                        {
                            key = AeroCastConfig::scoped_hotkey(entry.stable_key.as_str(), &id.0);
                            title = format!("Key collision · Context only · {title}");
                        }
                    }
                    title = format!("{} · {title}", entry.title);
                }
            }
            self.start_recorder(key, title, false);
            return None;
        }
        let recorder = panel.recorder.as_mut()?;
        match edit {
            ShortcutEdit::Start(_) => return None,
            ShortcutEdit::Save => {
                if recorder.error.is_some() {
                    return None;
                }
                let value = recorder.candidate.clone()?;
                if value.is_empty() && recorder.current.is_none() {
                    return None;
                }
                let key = recorder.key.clone();
                let section = if recorder.alias { "aliases" } else { "hotkeys" };
                *action_panel = None;
                if key == LAUNCHER {
                    let operation = if value.is_empty() {
                        "launcher:reset".to_owned()
                    } else {
                        format!("launcher:hotkey:{value}")
                    };
                    return Some(CoreEffect::ExecutePluginAction {
                        plugin_id: PluginId::new("builtin.settings"),
                        stable_key: StableCommandKey::new("builtin.settings", "search"),
                        action_id: ActionId(operation),
                        payload: BTreeMap::from([("setting".into(), key)]),
                        fallback_text: None,
                    });
                }
                return Some(CoreEffect::ExecutePluginAction {
                    plugin_id: PluginId::new(EDITOR),
                    stable_key: StableCommandKey::new(EDITOR, "manage"),
                    action_id: ActionId(section.into()),
                    payload: BTreeMap::from([("key".into(), key), ("value".into(), value)]),
                    fallback_text: None,
                });
            }
            ShortcutEdit::Clear => recorder.candidate = Some(String::new()),
            ShortcutEdit::Backspace if recorder.alias => {
                recorder.candidate.get_or_insert_default().pop();
            }
            ShortcutEdit::Backspace => recorder.candidate = Some(String::new()),
            ShortcutEdit::Input(text) if recorder.alias => {
                if !text.chars().any(|c| c.is_control() || c.is_whitespace()) {
                    recorder.candidate.get_or_insert_default().push_str(&text);
                }
            }
            ShortcutEdit::Input(text) => match canonical(&text) {
                Ok(chord) => recorder.candidate = Some(chord),
                Err(err) => {
                    recorder.candidate = None;
                    recorder.error = Some(err);
                    return None;
                }
            },
        }
        recorder.error = conflict(&self.config, recorder);
        None
    }
}

fn conflict(config: &AeroCastConfig, recorder: &ShortcutRecorder) -> Option<String> {
    let value = recorder.candidate.as_ref().filter(|s| !s.is_empty())?;
    let owner = if recorder.alias {
        config
            .aliases
            .iter()
            .find(|(k, v)| **k != recorder.key && v.eq_ignore_ascii_case(value))
    } else {
        if recorder.key != LAUNCHER && canonical(&config.general.hotkey).as_ref() == Ok(value) {
            return Some("Already used to toggle AeroCast".into());
        }
        config
            .hotkeys
            .iter()
            .find(|(k, v)| **k != recorder.key && canonical(v).as_ref() == Ok(value))
    };
    owner.map(|(key, _)| format!("Already assigned to {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;

    #[test]
    fn panel_assigns_the_selected_secondary_action_without_running_it() {
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::all(),
        );
        let now = SimInstant(10);
        let wall = SimWallTime(10);
        let owner = PluginId::new("builtin.scripts");
        state
            .configure_plugins(
                [crate::tests::test_manifest(owner.as_str())],
                &HashMap::new(),
            )
            .unwrap();
        let entry = |name: &str| CatalogEntry {
            plugin_id: owner.clone(),
            stable_key: StableCommandKey::new(owner.as_str(), name),
            title: name.into(),
            subtitle: None,
            keywords: vec![],
            category: "Scripts".into(),
            priority: 0,
            icon: cast_protocol::IconSpec::Symbol("keyboard".into()),
            actions: ["run", "edit"]
                .map(|id| ActionNode {
                    id: ActionId(id.into()),
                    title: id.into(),
                    destructive: false,
                    shortcut: None,
                    section: None,
                })
                .to_vec(),
            payload: BTreeMap::new(),
        };
        for (entries, expected) in [
            (vec![entry("tool")], "builtin.scripts:tool#edit"),
            (
                vec![entry("tool"), entry("tool#edit")],
                "context:[builtin.scripts:tool]edit",
            ),
            (
                vec![entry("tool]"), entry("tool]#edit")],
                "context:[]21:builtin.scripts:tool]edit",
            ),
        ] {
            let target = entries[0].stable_key.clone();
            state.config.hotkeys.clear();
            state
                .config
                .hotkeys
                .insert(expected.into(), "ctrl-alt-r".into());
            state.set_plugin_entries(&owner, entries, wall).unwrap();
            let _ = state.focus_command(&target, None, now, wall).unwrap();
            let ticket = state.current_ticket().unwrap();
            let session_id = ticket.session;
            state.handle_intent(
                UiIntent::ToggleActionPanel {
                    session_id,
                    frame_id: ticket.frame,
                },
                now,
                wall,
            );
            state.handle_intent(
                UiIntent::ActionPanelMove {
                    session_id,
                    delta: 1,
                },
                now,
                wall,
            );
            let panel = state.snapshot().action_panel.unwrap();
            assert_eq!(
                panel.actions[1].shortcut,
                Some(cast_config::shortcut_label("ctrl-alt-r", false))
            );
            assert!(panel.actions[0].shortcut.is_none());
            let edit = ShortcutEdit::Start(ActionId("edit".into()));
            let effects = state.handle_intent(
                UiIntent::EditShortcut {
                    session_id,
                    revision: panel.revision,
                    edit,
                },
                now,
                wall,
            );
            assert!(effects.is_empty());
            assert_eq!(
                state.snapshot().action_panel.unwrap().recorder.unwrap().key,
                expected
            );
            state.handle_intent(UiIntent::Escape { session_id }, now, wall);
            if expected.starts_with("context:") {
                assert!(state.hotkey_available(expected));
                let intent = state
                    .focus_hotkey(expected, None, now, wall)
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(intent, UiIntent::ActionPanelClick { action_id, .. } if action_id.0 == "edit")
                );
                state.handle_intent(UiIntent::Escape { session_id }, now, wall);
            }
        }
    }

    #[test]
    fn recorder_ignores_stale_edits_and_grabbed_conflicts_before_save() {
        let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
        let toggle = config.general.hotkey.clone();
        let mut state = LauncherState::new(config, BackendCapabilities::all());
        let now = SimInstant(100);
        let wall = SimWallTime(100);
        state.show(None, now, wall);
        let session_id = state.visible_session().unwrap();
        state.start_recorder("example:tool#copy".into(), "Copy".into(), false);
        let revision = state.snapshot().action_panel.unwrap().revision;
        let edit = |state: &mut LauncherState, revision, edit| {
            state.handle_intent(
                UiIntent::EditShortcut {
                    session_id,
                    revision,
                    edit,
                },
                now,
                wall,
            )
        };
        assert!(state.capture_registered_shortcut(&toggle));
        let panel = state.snapshot().action_panel.unwrap();
        assert!(panel.recorder.unwrap().error.unwrap().contains("toggle"));
        assert!(edit(&mut state, revision, ShortcutEdit::Save).is_empty());
        edit(
            &mut state,
            revision,
            ShortcutEdit::Input("Alt+Ctrl+X".into()),
        );
        assert!(edit(&mut state, revision + 1, ShortcutEdit::Save).is_empty());
        let result = edit(&mut state, revision, ShortcutEdit::Save);
        let [
            CoreEffect::ExecutePluginAction {
                action_id, payload, ..
            },
        ] = result.as_slice()
        else {
            panic!()
        };
        assert_eq!(action_id.0, "hotkeys");
        assert_eq!(payload["key"], "example:tool#copy");
        assert_eq!(payload["value"], "ctrl-alt-x");
        assert!(state.snapshot().action_panel.is_none());
    }
}
