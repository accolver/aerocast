//! Slow widget providers must not delay meetings or block the launcher.
use super::*;
use cast_plugins_builtin::{AutoJoin, DesktopWidgets, JoinedMeetings};
use cast_ui::{DesktopAction, DesktopPanel};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Services {
    lifetime: Option<Arc<()>>,
    refresh: Option<SyncSender<()>>,
    timer: Option<SyncSender<()>>,
    joined: JoinedMeetings,
}

impl Services {
    pub(super) fn request_refresh(&self) -> bool {
        self.refresh.as_ref().is_some_and(|tx| {
            !matches!(
                tx.try_send(()),
                Err(std::sync::mpsc::TrySendError::Disconnected(_))
            )
        })
    }

    pub(super) fn stop(&mut self) {
        self.lifetime = None;
        self.refresh = None;
        self.timer = None;
    }
}

impl BrainHost {
    pub(crate) fn configure_desktop_services(&mut self) {
        self.workers.desktop.stop();
        let epoch = self.state.lock_epoch();
        self.mailbox.set_desktop_panel(epoch, None);
        if self.state.is_locked() || self.sender.epoch() != epoch {
            return;
        }
        let active = |id: &str| self.state.plugins().is_active(&PluginId::new(id));
        let config = self.state.config();
        let meetings = active("builtin.calendar")
            .then(|| AutoJoin::new(config, self.backend.clone()))
            .flatten();
        let widgets = if active("builtin.widgets") {
            let mut config = config.clone();
            // Also honor runtime replacement or revocation of dependencies.
            for (id, key) in [
                ("builtin.calendar", "search"),
                ("builtin.todoist", "my-tasks"),
                ("builtin.system", "media-play-pause"),
            ] {
                if !active(id) {
                    config
                        .search
                        .disabled_commands
                        .insert(format!("{id}:{key}"));
                }
            }
            DesktopWidgets::new(&config, self.backend.clone())
        } else {
            None
        };
        if meetings.is_none() && widgets.is_none() {
            return;
        }
        let lifetime = Arc::new(());
        self.workers.desktop.lifetime = Some(lifetime.clone());
        let live = Arc::downgrade(&lifetime);
        let generation = self.sender.epoch.clone();
        let stopped =
            move || live.strong_count() == 0 || generation.load(Ordering::Acquire) != epoch;
        if let Some(meetings) = meetings {
            let joined = self.workers.desktop.joined.clone();
            let stopped = stopped.clone();
            let (tx, rx) = sync_channel(1);
            self.workers.desktop.timer = Some(tx);
            std::thread::spawn(move || {
                let mut failed = false;
                while !stopped() {
                    match meetings.tick(&joined, &stopped) {
                        Err(reason) if !failed => {
                            tracing::warn!("Calendar auto-join: {reason}");
                            failed = true;
                        }
                        Ok(_) => failed = false,
                        _ => {}
                    }
                    if rx.recv_timeout(Duration::from_secs(15)) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
            });
        }
        let Some(widgets) = widgets else { return };
        let (tx, rx) = sync_channel(1);
        self.workers.desktop.refresh = Some(tx);
        let sender = self.sender.tx.clone();
        let invalid = stopped.clone();
        let mut panel = DesktopPanel::new(move |action| {
            let invalid = invalid.clone();
            let _ = sender.try_send(Box::new(move |brain| {
                if invalid() || brain.state.is_locked() {
                    return;
                }
                match action {
                    DesktopAction::Refresh => {
                        brain.workers.desktop.request_refresh();
                    }
                    DesktopAction::Open => {
                        brain.run_command("builtin.widgets:preview", None);
                    }
                }
            }));
        });
        self.mailbox.set_desktop_panel(epoch, Some(panel.clone()));
        let updates = self.sender.tx.clone();
        std::thread::spawn(move || {
            while !stopped() {
                if panel.closed() {
                    if rx.recv().is_err() {
                        break;
                    }
                    panel.resume();
                }
                let rows = widgets.refresh(&|| stopped() || panel.closed());
                if stopped() {
                    break;
                }
                if panel.closed() {
                    continue;
                }
                panel.sections = rows;
                panel.updated = Some(jiff::Zoned::now().strftime("%H:%M").to_string());
                let next = (!panel.sections.is_empty()).then(|| panel.clone());
                let invalid = stopped.clone();
                if updates
                    .send(Box::new(move |brain| {
                        if !invalid() {
                            brain.mailbox.set_desktop_panel(epoch, next);
                        }
                    }))
                    .is_err()
                {
                    break;
                }
                match rx.recv_timeout(widgets.interval()) {
                    Err(RecvTimeoutError::Disconnected) => break,
                    Ok(()) => panel.resume(),
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        });
    }
}
