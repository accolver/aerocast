//! Resolve an activated template on workers, never during search or indexing.
use super::*;
use cast_platform::PasteOutcome;
use cast_plugins_builtin::snippets::{Expansion, expand_now};
use std::time::Duration;

impl BrainHost {
    pub(super) fn expand_template(&mut self, template: String) {
        let Some((ticket, _)) = self.state.active_root_query() else {
            return;
        };
        // Reserve a one-shot read on the current visible UI revision. The
        // clipboard is never requested for a template without this token.
        let read = template
            .contains("{clipboard}")
            .then(|| self.mailbox.request_clipboard(self.state.lock_epoch()))
            .flatten();
        let cancelled = self.cancellation();
        let sender = self.sender.clone();
        let job = move || {
            if cancelled() {
                return;
            }
            let clip = read.and_then(|rx| rx.recv_timeout(Duration::from_secs(2)).ok().flatten());
            if cancelled() {
                return;
            }
            let result = expand_now(&template, clip.as_deref());
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled() || brain.state.active_root_query().map(|(t, _)| t) != Some(ticket) {
                    return;
                }
                match result {
                    Ok(expansion) => brain.insert_expansion(expansion, ticket),
                    Err(message) => brain.state.show_toast(ToastStyle::Failure, message, None),
                }
                brain.publish_snapshot();
            }));
        };
        if self.workers.actions.try_send(Box::new(job)).is_err() {
            self.state
                .show_toast(ToastStyle::Failure, "Worker busy, try again", None);
            self.publish_snapshot();
        }
    }

    fn insert_expansion(&mut self, expansion: Expansion, ticket: cast_core::QueryTicket) {
        let Expansion { text, cursor_left } = expansion;
        let mut nonce = [0; 16];
        if getrandom::fill(&mut nonce).is_err() {
            self.state
                .show_toast(ToastStyle::Failure, "Clipboard unavailable", None);
            return;
        }
        self.state
            .arm_paste_echo(nonce, &text, self.now_monotonic());
        // The platform paste contract cannot reposition the caret. Preserve
        // that instruction in the copy HUD for non-terminal cursor markers.
        let origin = self
            .state
            .paste_origin()
            .filter(|app| cursor_left == 0 && app.pid != std::process::id());
        let backend = self.backend.clone();
        let sender = self.sender.clone();
        let cancelled = self.cancellation();
        Self::schedule(&mut self.state, &self.workers.clipboard, move || {
            if cancelled() {
                return;
            }
            let outcome =
                origin.and_then(|app| backend.paste_to_origin_app(&app, &text, nonce).ok());
            if cancelled() {
                return;
            }
            let ui_copy =
                outcome.is_none() && backend.write_clipboard(&text, false, nonce).is_err();
            let paste = if backend.profile() == OsProfile::Macos {
                "Cmd+V"
            } else {
                "Ctrl+V"
            };
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled() || brain.state.active_root_query().map(|(t, _)| t) != Some(ticket) {
                    return;
                }
                if matches!(outcome, Some(PasteOutcome::Pasted)) {
                    brain.state.hide(false, brain.now_monotonic());
                } else if ui_copy
                    && !brain
                        .mailbox
                        .queue_clipboard(text, brain.state.lock_epoch())
                {
                    brain
                        .state
                        .show_toast(ToastStyle::Failure, "Clipboard unavailable", None);
                } else {
                    let mut message = format!("Copied — Esc, then {paste}");
                    if cursor_left > 0 {
                        message.push_str(&format!(", then ← × {cursor_left}"));
                    }
                    brain.state.show_hud(message);
                }
                brain.publish_snapshot();
            }));
        });
    }
}
