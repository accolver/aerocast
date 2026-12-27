use super::*;
use cast_platform::system::SystemAction;

impl LauncherState {
    /// Ephemeral picker. The UI sees opaque indices, never a dispatchable target.
    pub fn system_choices(&mut self, ticket: QueryTicket, choices: Vec<(String, SystemAction)>) {
        if self.active_root_query().map(|x| x.0) != Some(ticket) || choices.is_empty() {
            return;
        }
        let OverlayState::Visible {
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return;
        };
        if action_panel.is_some() {
            return;
        }
        let (actions, system): (Vec<_>, Vec<_>) = choices
            .into_iter()
            .enumerate()
            .map(|(i, (title, op))| {
                (
                    ActionNode {
                        id: ActionId(i.to_string()),
                        title: sanitize_bidi_and_controls(&title),
                        shortcut: None,
                        destructive: op.destructive(),
                        section: None,
                    },
                    op,
                )
            })
            .unzip();
        self.next_view_gen += 1;
        *action_panel = Some(ActionPanelState {
            revision: self.next_view_gen,
            system,
            filter_query: String::new(),
            all_actions: actions.clone(),
            filtered_actions: actions,
            selected_index: Some(0),
            target_item_id: None,
        });
    }

    pub fn process_panel(&self) -> Option<u64> {
        let OverlayState::Visible {
            action_panel: Some(panel),
            confirmation: None,
            ..
        } = &self.overlay
        else {
            return None;
        };
        matches!(panel.system.first(), Some(SystemAction::Signal(..))).then_some(panel.revision)
    }

    /// Preserve the exact selected identity and signal across CPU reordering.
    /// Close rather than silently selecting another process when it disappears.
    pub fn refresh_processes(&mut self, revision: u64, choices: Vec<(String, SystemAction)>) {
        if self.process_panel() != Some(revision) {
            return;
        }
        let Some((ticket, _)) = self.active_root_query() else {
            return;
        };
        let OverlayState::Visible { action_panel, .. } = &mut self.overlay else {
            return;
        };
        let Some(old) = action_panel.take() else {
            return;
        };
        let selected = old
            .selected_index
            .and_then(|i| old.filtered_actions.get(i))
            .and_then(|row| row.id.0.parse::<usize>().ok())
            .and_then(|i| old.system.get(i));
        self.system_choices(ticket, choices);
        let OverlayState::Visible { action_panel, .. } = &mut self.overlay else {
            return;
        };
        let Some(panel) = action_panel else { return };
        panel.revision = revision;
        panel.filter_query = old.filter_query;
        let filter = panel.filter_query.to_ascii_lowercase();
        panel
            .filtered_actions
            .retain(|a| a.title.to_ascii_lowercase().contains(&filter));
        panel.selected_index = match selected {
            None => (!panel.filtered_actions.is_empty()).then_some(0),
            Some(op) => panel.filtered_actions.iter().position(|row| {
                row.id
                    .0
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| panel.system.get(i))
                    == Some(op)
            }),
        };
        if selected.is_some() && panel.selected_index.is_none() {
            *action_panel = None;
        }
    }

    pub(super) fn run_system_choice(
        &mut self,
        session: SessionId,
        now: SimInstant,
    ) -> Option<Vec<CoreEffect>> {
        let OverlayState::Visible {
            session_id,
            action_panel,
            confirmation: None,
            ..
        } = &mut self.overlay
        else {
            return None;
        };
        if session != *session_id || action_panel.as_ref()?.system.is_empty() {
            return None;
        }
        let panel = action_panel.take()?;
        let selected = panel
            .selected_index
            .and_then(|i| panel.filtered_actions.get(i));
        let Some(row) = selected else {
            return Some(vec![]);
        };
        let Some(op) = row
            .id
            .0
            .parse::<usize>()
            .ok()
            .and_then(|i| panel.system.get(i))
        else {
            return Some(vec![]);
        };
        let effect = CoreEffect::System(op.clone());
        if op.destructive() {
            self.request_confirmation(
                "Confirm System Action".into(),
                row.title.clone(),
                "Run".into(),
                true,
                effect,
                now,
            );
            Some(vec![])
        } else {
            Some(vec![effect])
        }
    }
}
