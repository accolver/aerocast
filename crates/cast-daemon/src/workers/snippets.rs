//! Resolve an activated template on workers, never during search or indexing.
use super::*;
use cast_platform::{ClipboardTextPolicy, PasteOutcome};
use cast_plugins_builtin::snippets::{Expansion, expand_template_rich};
use std::collections::BTreeMap;
use std::time::Duration;

impl BrainHost {
    /// The Brain revokes the generation on every next intent, even another
    /// activation with an identical query ticket. Lock/reload use cancellation.
    pub(super) fn action_cancellation(
        &self,
        activated: bool,
    ) -> impl Fn() -> bool + Send + 'static {
        let cancelled = self.cancellation();
        let generation = self.workers.activation.clone();
        let expected = generation.load(Ordering::Acquire);
        move || cancelled() || (activated && generation.load(Ordering::Acquire) != expected)
    }

    pub(super) fn snippet_read_policy(&self) -> ClipboardTextPolicy {
        let cfg = &self.state.config().clipboard;
        ClipboardTextPolicy {
            excluded_apps: cfg.excluded_apps.clone(),
            max_bytes: cfg.max_item_mb.saturating_mul(1024 * 1024).min(1024 * 1024),
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled: Arc::new(self.action_cancellation(true)),
        }
    }

    pub(crate) fn expand_keyword(&mut self, template: String) {
        let delay = self.state.config().snippets.expand_delay_ms;
        if delay == 0 {
            self.expand_template(template);
            return;
        }
        let Some((ticket, _)) = self.state.active_root_query() else {
            return;
        };
        let cancelled = self.action_cancellation(true);
        let sender = self.sender.clone();
        let deadline = Instant::now() + Duration::from_millis(delay.into());
        // Defer even clipboard and selection reads. Reuse the bounded lane and
        // release it promptly if the user continues typing.
        Self::schedule(&mut self.state, &self.workers.actions, move || {
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                if cancelled() {
                    return;
                }
                std::thread::sleep(left.min(Duration::from_millis(10)));
            }
            if !cancelled() {
                let _ = sender.tx.send(Box::new(move |brain| {
                    if !cancelled()
                        && brain.state.active_root_query().map(|(t, _)| t) == Some(ticket)
                    {
                        brain.expand_template(template);
                        brain.publish_snapshot();
                    }
                }));
            }
        });
    }

    pub(crate) fn expand_template(&mut self, template: String) {
        let Some((ticket, _)) = self.state.active_root_query() else {
            return;
        };
        let read = if self.state.config().clipboard.enabled && template.contains("{clipboard}") {
            let policy = self.snippet_read_policy();
            let deadline = policy.deadline;
            let backend = self.backend.clone();
            let (tx, rx) = sync_channel(1);
            // One bounded lane, never one thread per clipboard request. A
            // misbehaving provider cannot hold the action worker indefinitely.
            let read = move || {
                if !policy.live() || backend.is_session_locked() {
                    return;
                }
                if !policy.live() {
                    return;
                }
                let value = backend
                    .read_filtered_text(&policy)
                    .filter(|capture| policy.permits(capture))
                    .map(|capture| capture.text);
                let _ = tx.try_send(value);
            };
            self.workers
                .clipboard
                .try_send(Box::new(read))
                .ok()
                .map(|_| (rx, deadline))
        } else {
            None
        };
        let needs_selection = template.contains("{selection}");
        let backend_sel = self.backend.clone();
        let cancelled = self.action_cancellation(true);
        let sender = self.sender.clone();
        let job = move || {
            if cancelled() {
                return;
            }
            let clip = read.and_then(|(rx, deadline)| {
                let remaining = deadline.checked_duration_since(Instant::now())?;
                rx.recv_timeout(remaining).ok().flatten()
            });
            if cancelled() {
                return;
            }
            let selection = if needs_selection && !backend_sel.is_session_locked() {
                backend_sel.selected_text().ok().filter(|s| !s.is_empty())
            } else {
                None
            };
            if cancelled() {
                return;
            }
            let result = expand_template_rich(
                &template,
                clip.as_deref(),
                selection.as_deref(),
                &BTreeMap::new(),
                jiff::Zoned::now().datetime(),
            );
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
        let origin = self.state.paste_origin().filter(|app| {
            self.state.config().snippets.paste_on_expand
                && cursor_left == 0
                && app.pid != std::process::id()
        });
        let backend = self.backend.clone();
        let sender = self.sender.clone();
        let cancelled = self.action_cancellation(true);
        Self::schedule(&mut self.state, &self.workers.clipboard, move || {
            if cancelled() || backend.is_session_locked() {
                return;
            }
            // The platform lock probe may itself have blocked.
            if cancelled() {
                return;
            }
            let outcome =
                origin.and_then(|app| backend.paste_to_origin_app(&app, &text, nonce).ok());
            if cancelled() {
                if matches!(
                    outcome,
                    Some(PasteOutcome::Pasted | PasteOutcome::FallbackCopiedOnly { .. })
                ) {
                    let _ = sender.tx.send(Box::new(move |brain| {
                        if !brain.state.is_locked() {
                            brain
                                .state
                                .clear_saved_state_for_session(ticket.session_id());
                        }
                    }));
                }
                return;
            }
            let ui_copy =
                outcome.is_none() && backend.write_clipboard(&text, false, nonce).is_err();
            let completed_on_worker = matches!(
                outcome,
                Some(PasteOutcome::Pasted | PasteOutcome::FallbackCopiedOnly { .. })
            ) || (outcome.is_none() && !ui_copy);
            let paste = if backend.profile() == OsProfile::Macos {
                "Cmd+V"
            } else {
                "Ctrl+V"
            };
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled() || brain.state.active_root_query().map(|(t, _)| t) != Some(ticket) {
                    if !brain.state.is_locked() && completed_on_worker {
                        brain
                            .state
                            .clear_saved_state_for_session(ticket.session_id());
                    }
                    return;
                }
                if matches!(outcome, Some(PasteOutcome::Pasted)) {
                    brain.state.hide_after_action(brain.now_monotonic());
                } else {
                    let mut message = format!("Esc, then {paste}");
                    if cursor_left > 0 {
                        message.push_str(&format!(", then ← × {cursor_left}"));
                    }
                    if ui_copy {
                        let sender = brain.sender.clone();
                        let check = brain.action_cancellation(true);
                        let submitted = move || {
                            let _ = sender.tx.try_send(Box::new(move |brain| {
                                if !cancelled()
                                    && brain.state.active_root_query().map(|(t, _)| t)
                                        == Some(ticket)
                                {
                                    brain.state.show_hud(format!("Copy requested — {message}"));
                                    brain.state.mark_action_completed();
                                    brain.publish_snapshot();
                                }
                            }));
                        };
                        if brain.mailbox.queue_activated_copy(
                            text,
                            brain.state.lock_epoch(),
                            check,
                            submitted,
                        ) {
                            return;
                        }
                        brain
                            .state
                            .show_toast(ToastStyle::Failure, "Clipboard unavailable", None);
                    } else {
                        brain.state.show_hud(format!("Copied — {message}"));
                        brain.state.mark_action_completed();
                    }
                }
                brain.publish_snapshot();
            }));
        });
    }
}
