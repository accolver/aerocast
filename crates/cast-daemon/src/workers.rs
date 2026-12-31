//! Bounded queues. Only the Brain thread owns and mutates LauncherState.
#[cfg(test)]
mod emoji_test;
#[cfg(test)]
mod todoist_test;
mod snippets;
use super::*;
mod search;
mod connections;
mod diagnostics;
mod agenda;
mod desktop_services;
use cast_platform::FrontmostApp;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
#[path = "system.rs"]
mod system;
#[cfg(all(test, unix))]
#[path = "system_tests.rs"]
mod system_tests;

#[path = "scripts.rs"]
mod scripts;
pub(crate) mod history;
use zeroize::{Zeroize, Zeroizing};

type Job = Box<dyn FnOnce() + Send>;
pub(crate) type Update = Box<dyn FnOnce(&mut BrainHost) + Send>;

#[derive(Clone)]
pub(crate) struct BrainSender {
    script_signal: scripts::Signal,
    pub(crate) tx: SyncSender<Update>,
    revision: Arc<AtomicU64>,
    observed_lock: Arc<AtomicU64>,
    favorites_saved: Arc<AtomicU64>,
    favorites_pending: Arc<AtomicU64>,
    // Odd epochs are locked. The watcher invalidates work immediately, even
    // when the state owner has a backlog.
    epoch: Arc<AtomicU64>,
    sensitive: history::Sensitive,
    monitored: Arc<AtomicBool>,
}

impl BrainSender {
    pub fn channel(epoch: u64) -> (Self, std::sync::mpsc::Receiver<Update>) {
        let (tx, rx) = sync_channel(128);
        (
            Self {
                tx,
                script_signal:Default::default(),
                revision: Arc::default(),
                observed_lock: Arc::default(),
                favorites_saved: Arc::default(),
                favorites_pending: Arc::default(),
                epoch: Arc::new(AtomicU64::new(epoch)),
                sensitive: history::Sensitive::default(),
                monitored: Arc::default(),
            },
            rx,
        )
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    pub fn ui(&self, intent: UiIntent) {
        let epoch = self.epoch();
        if epoch % 2 == 0
            && self
                .tx
                .try_send(Box::new(move |brain| {
                    if brain.sender.epoch() == epoch && brain.state.lock_epoch() == epoch {
                        brain.handle_intent(intent);
                    }
                }))
                .is_err()
        {
            tracing::warn!("UI queue full");
        }
    }

    pub fn request(
        &self,
        f: impl FnOnce(&mut BrainHost) -> IpcResponse + Send + 'static,
    ) -> IpcResponse {
        self.request_with_timeout(std::time::Duration::from_secs(4), f)
    }

    fn request_with_timeout(
        &self,
        timeout: std::time::Duration,
        f: impl FnOnce(&mut BrainHost) -> IpcResponse + Send + 'static,
    ) -> IpcResponse {
        let (tx, rx) = sync_channel(1);
        let epoch = self.epoch();
        let deadline = Instant::now() + timeout;
        let queued = self.tx.try_send(Box::new(move |brain| {
            // A queued request must not mutate state after the client timed out.
            if Instant::now() >= deadline {
                return;
            }
            let response = if brain.sender.epoch() != epoch || brain.state.lock_epoch() != epoch {
                error("session_changed", "Session changed")
            } else {
                f(brain)
            };
            let _ = tx.send(response);
        }));
        if queued.is_ok() {
            if let Ok(reply) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                return reply;
            }
        }
        error("busy", "Brain unavailable")
    }

    pub fn watch(&self, backend: Arc<dyn PlatformBackend>, mailbox: UiMailbox) {
        use cast_platform::SleepEvent;
        enum Event {
            Session(Option<bool>),
            Power(SleepEvent, SyncSender<()>),
        }
        let sender = self.clone();
        let power = backend.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let suspend = tx.clone();
        std::thread::spawn(move || {
            let mut notify = |event| {
                let (done, wait) = sync_channel(1);
                if suspend.send(Event::Power(event, done)).is_ok()
                    && event == SleepEvent::Preparing
                    && wait
                        .recv_timeout(std::time::Duration::from_millis(1500))
                        .is_err()
                {
                    tracing::warn!("Sleep purge acknowledgement timed out");
                }
            };
            power.watch_sleep(&mut notify);
            notify(SleepEvent::Unavailable);
        });
        let session = backend.clone();
        std::thread::spawn(move || {
            session.watch_session_observations(&mut |locked| {
                let _ = tx.send(Event::Session(locked));
            })
        });
        std::thread::spawn(move || {
            let mut locked = sender.epoch() % 2 == 1;
            let mut asleep = false;
            for event in rx {
                match event {
                    Event::Session(value) => {
                        locked = value.unwrap_or(true);
                        sender.session_observation(if asleep { None } else { value }, &mailbox);
                    }
                    Event::Power(event, done) => {
                        if asleep && event != SleepEvent::Preparing {
                            locked = backend.is_session_locked();
                        }
                        asleep = event == SleepEvent::Preparing;
                        sender.power_event(event, locked, &mailbox, done);
                    }
                }
            }
        });
    }

    #[cfg(test)]
    pub(super) fn simulate_awake(&self) {
        self.monitored.store(true, Ordering::Release);
    }

    fn power_event(
        &self,
        event: cast_platform::SleepEvent,
        locked: bool,
        mailbox: &UiMailbox,
        done: SyncSender<()>,
    ) {
        use cast_platform::SleepEvent::*;
        let was_ready = self.monitored.swap(event == Awake, Ordering::AcqRel);
        match event {
            Preparing => {
                self.session_observation(None, mailbox);
                // FIFO behind change_lock: state and mailbox are purged before
                // the worker acknowledges dropping its key and ephemeral store.
                let _ = self.tx.send(Box::new(move |brain| {
                    brain.workers.history.purge_barrier(done)
                }));
            }
            Unavailable => {
                if was_ready {
                    self.session_observation(None, mailbox);
                }
                self.session_observation((!locked).then_some(false), mailbox);
            }
            Awake => {
                let already_unlocked = self.epoch() % 2 == 0;
                self.session_observation((!locked).then_some(false), mailbox);
                if !locked && already_unlocked && !was_ready {
                    let _ = self.tx.send(Box::new(|brain| brain.init_history()));
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn session_event(&self, locked: bool, mailbox: &UiMailbox) {
        self.session_observation(Some(locked), mailbox);
    }

    fn session_observation(&self, observation: Option<bool>, mailbox: &UiMailbox) {
        let locked = observation.unwrap_or(true);
        if locked == (self.epoch() % 2 == 1) {
            return;
        }
        // Publish positive evidence before the epoch invalidates the worker.
        // The single watcher is the only writer. Unknown must purge, not attest.
        if observation == Some(true) {
            self.observed_lock.store(self.epoch() + 1, Ordering::Release);
        }
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        if locked {
            self.sensitive.reset(None);
            mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: epoch });
        }
        let _ = self
            .tx
            .send(Box::new(move |brain| brain.change_lock(locked)));
    }
}

fn lane() -> SyncSender<Job> {
    bounded_lane(32)
}

fn bounded_lane(capacity: usize) -> SyncSender<Job> {
    let (tx, rx) = sync_channel::<Job>(capacity);
    std::thread::spawn(move || {
        for job in rx {
            job();
        }
    });
    tx
}

pub(super) struct Workers {
    connections: connections::Lane,
    desktop: desktop_services::Services,
    search: search::Lane,
    agenda: agenda::Lane,
    scripts: scripts::Scripts,
    history: history::History,
    pub(crate) extensions: extensions::ExtensionManager,
    pub(super) extension_watch: Option<Arc<()>>,
    pub(crate) expander: expander::AutoExpander,
    actions: SyncSender<Job>,
    pending_submit: std::sync::Weak<(cast_protocol::SessionId, cast_protocol::FrameId)>,
    pending_app_command: std::sync::Weak<(cast_protocol::SessionId, cast_protocol::StableCommandKey)>,
    inline: search::Lane,
    clipboard: SyncSender<Job>,
    storage: SyncSender<Job>,
    revision: Arc<AtomicU64>,
    activation: Arc<AtomicU64>,
    active_ticket: Option<Arc<cast_core::QueryTicket>>,
}

impl Workers {
    pub fn new(sender: &BrainSender, store: Database) -> Self {
        let ext_store = store.clone();
        // A lock must not compete with ordinary writes for a queue slot.
        let (storage, rx) = sync_channel::<Job>(32);
        let epoch = sender.epoch.clone();
        let mut observed = sender.epoch();
        std::thread::spawn(move || {
            for job in rx {
                let current = epoch.load(Ordering::Acquire);
                if current != observed {
                    if let Some(db) = store.lock().unwrap().as_mut() {
                        db.lock_and_zeroize(cast_storage::KeyStateKind::Locked);
                    }
                    observed = current;
                }
                job();
            }
        });
        Self {
            connections: Default::default(),
            desktop: Default::default(),
            search: search::Lane::new(),
            agenda: Default::default(),
            scripts: Default::default(),
            history: history::History::new(sender.clone()),
            extensions: extensions::ExtensionManager::new(sender.clone(), ext_store),
            extension_watch: None,
            expander: expander::AutoExpander::disabled(),
            actions: lane(),
            pending_submit: Default::default(),
            pending_app_command: Default::default(),
            inline: search::Lane::new(),
            clipboard: lane(),
            storage,
            revision: sender.revision.clone(),
            activation: Arc::default(),
            active_ticket: None,
        }
    }

    pub fn invalidate(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    pub fn repeats_submit(&self, intent: &UiIntent) -> bool {
        matches!(intent, UiIntent::FormSubmit { session_id, frame_id }
            if self.pending_submit.upgrade().is_some_and(|pending| *pending == (*session_id, *frame_id)))
    }

    pub fn revoke_activation(&self) {
        self.activation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn sync_ticket(&mut self, ticket: Option<cast_core::QueryTicket>) -> bool {
        if self.active_ticket.as_deref() == ticket.as_ref() {
            return false;
        }
        self.revoke_activation();
        // Only the Brain owns a strong reference. Even popping back to the
        // same root ticket cannot revive a job from before navigation.
        self.active_ticket = ticket.map(Arc::new);
        self.inline.replace(None);
        true
    }
}

impl BrainHost {
    pub(crate) fn inline_with_budget<T: Send + 'static>(
        &self,
        evaluate: impl FnOnce(&dyn Fn() -> bool) -> Option<T> + Send + 'static,
        complete: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        let Some(active) = &self.workers.active_ticket else {
            return;
        };
        let current = Arc::downgrade(active);
        let budget = std::time::Duration::from_millis(
            self.state.config().plugins_runtime.inline_timeout_ms,
        );
        let invalid = self.cancellation();
        let cancelled = move || current.strong_count() == 0 || invalid();
        let sender = self.sender.clone();
        // One running call and one replaceable pending query. A slow old
        // provider must not use up the newest query's evaluation budget.
        self.workers.inline.replace(Some(Box::new(move || {
            let deadline = Instant::now() + budget;
            let stop = || cancelled() || Instant::now() >= deadline;
            if !stop()
                && let Some(results) = evaluate(&stop)
                && !stop()
            {
                let _ = sender.tx.send(Box::new(move |brain| {
                    if !cancelled() {
                        complete(brain, results);
                    }
                }));
            }
        })));
    }

    fn change_lock(&mut self, locked: bool) {
        if locked {
            self.workers.sync_ticket(None);
            self.workers.connections.purge();
            self.workers.agenda.clear();
            self.workers.desktop.stop();
            self.workers.history.lock();
            self.workers.expander.clear();
            self.workers.extensions.terminate_all();
            for plugin in self.plugins.values() {
                plugin.clear_session();
            }
            let effects = self.state.on_session_locked();
            self.sync_search();
            self.sync_theme_preview();
            self.apply_effects(effects);
            // Wake an idle lane. A full queue already guarantees an epoch check.
            let _ = self.workers.storage.try_send(Box::new(|| {}));
        } else {
            self.state.on_session_unlocked();
            self.init_history();
            self.publish_snapshot();
            self.configure_desktop_services();
        }
    }

    fn cancellation(&self) -> impl Fn() -> bool + Send + 'static {
        let sender = self.sender.clone();
        let epoch = self.state.lock_epoch();
        let revision = self.workers.revision.clone();
        let expected = revision.load(Ordering::Acquire);
        move || {
            epoch % 2 == 1
                || sender.epoch() != epoch
                || revision.load(Ordering::Acquire) != expected
        }
    }

    fn schedule(
        state: &mut LauncherState,
        lane: &SyncSender<Job>,
        job: impl FnOnce() + Send + 'static,
    ) {
        if lane.try_send(Box::new(job)).is_err() {
            state.show_toast(ToastStyle::Failure, "Worker busy, try again", None);
        }
    }

    fn clipboard(&mut self, text: String, concealed: bool, origin: Option<FrontmostApp>) {
        let mut nonce = [0; 16];
        if getrandom::fill(&mut nonce).is_err() {
            self.state
                .show_toast(ToastStyle::Failure, "Clipboard unavailable", None);
            return;
        }
        // Explicit Copy actions (like "Copy App Name" or "Copy App Path") are
        // tagged with `io.aerocast.self-echo` on macOS so the pasteboard watcher
        // ignores them; record them directly into Clipboard History before
        // arming the echo guard so they appear once with source "AeroCast".
        if !concealed && origin.is_none() {
            self.capture_history(cast_platform::ClipboardCapture {
                text: text.clone(),
                source_app_id: Some("AeroCast".into()),
                sensitivity: cast_platform::ClipboardSensitivity::Normal,
                echo_nonce: None,
            });
        }
        self.state
            .arm_paste_echo(nonce, &text, self.now_monotonic());
        let backend = self.backend.clone();
        let mailbox = self.mailbox.clone();
        let lock_epoch = self.state.lock_epoch();
        let cancelled = self.cancellation();
        let mut text = Zeroizing::new(text);
        Self::schedule(&mut self.state, &self.workers.clipboard, move || {
            if cancelled() {
                return;
            }
            if let Some(app) = origin {
                if backend.paste_to_origin_app(&app, &text, nonce).is_ok() {
                    return;
                }
            }
            if !cancelled()
                && backend.write_clipboard(&text, concealed, nonce).is_err()
                && !concealed
                && !cancelled()
            {
                if !text.starts_with("\0PNG ") {
                    mailbox.publish(BrainToUi::WriteClipboard {
                        text: std::mem::take(&mut *text),
                        lock_epoch,
                    });
                }
            }
        });
    }

    pub(super) fn apply_effects(&mut self, effects: Vec<CoreEffect>) {
        for effect in effects {
            match effect {
                CoreEffect::RecordCalculation { expression, value } => {
                    if let Some(history) = self.plugins.get(&PluginId::new("builtin.calc-history")) {
                        history.record_calculation(&expression, &value);
                    }
                }
                CoreEffect::SaveFavorites(keys) => {
                    let store = self.store.clone();
                    let sender = self.sender.clone();
                    sender.favorites_pending.fetch_add(1, Ordering::AcqRel);
                    let save = move || {
                        let saved = store.lock().unwrap().as_mut()
                            .is_some_and(|db| db.save_favorites(&keys).is_ok());
                        if saved {
                            sender.favorites_saved.fetch_add(1, Ordering::Release);
                        }
                        sender.favorites_pending.fetch_sub(1, Ordering::Release);
                        if !saved {
                            let _ = sender.tx.send(Box::new(|brain| {
                                if !brain.state.is_locked() {
                                    brain.state.show_toast(
                                        ToastStyle::Failure,
                                        "Favorites could not be saved",
                                        None,
                                    );
                                    brain.publish_snapshot();
                                }
                            }));
                        }
                    };
                    if self.workers.storage.try_send(Box::new(save)).is_err() {
                        self.sender.favorites_pending.fetch_sub(1, Ordering::Release);
                        self.state.show_toast(ToastStyle::Failure, "Favorites could not be saved", None);
                    }
                }
                CoreEffect::System(action) => {
                    self.system_command(cast_plugins_builtin::system::Command::Perform(action))
                }
                CoreEffect::TriggerConfetti => {
                    if !self.state.is_locked() {
                        self.mailbox.publish(BrainToUi::Confetti {
                            lock_epoch: self.state.lock_epoch(),
                        });
                    }
                }
                CoreEffect::TerminateAllExternalPlugins => {
                    self.workers.invalidate();
                    self.workers.extensions.terminate_all();
                    self.workers.expander.clear();
                    self.reset_scripts();
                }
                CoreEffect::SubmitPluginForm {
                    plugin_id,
                    stable_key,
                    action_id,
                    frame_id,
                    values,
                } => {
                    struct ZeroizingFormValues(std::collections::BTreeMap<String, String>);
                    impl Drop for ZeroizingFormValues {
                        fn drop(&mut self) {
                            for v in self.0.values_mut() {
                                v.zeroize();
                            }
                        }
                    }
                    let values = ZeroizingFormValues(values);
                    let Some(plugin) = self.plugins.get(&plugin_id).cloned() else {
                        continue;
                    };
                    if !self.state.plugins().is_active(&plugin_id) {
                        continue;
                    }
                    let Some(ticket) = self.state.current_ticket() else {
                        continue;
                    };
                    let Some(session_id) = self.state.snapshot().session_id else {
                        continue;
                    };
                    // The queued job owns this guard through result delivery.
                    // Cancellation and queue rejection release it on drop.
                    let calendar = plugin_id.as_str() == "builtin.calendar"
                        && matches!(
                            stable_key.as_str(),
                            "builtin.calendar:create" | "builtin.calendar:search"
                        );
                    let connected = calendar && values.0.get("destination").is_some_and(|v| v.starts_with("connected:"));
                    let active = self.state.plugins().is_active(&PluginId::new(cast_plugins_builtin::connections::ID));
                    if connected && !active {
                        self.state.show_toast(ToastStyle::Failure, "Connections disabled", None);
                        continue;
                    }
                    let pending = Arc::new((session_id, frame_id));
                    self.workers.pending_submit = Arc::downgrade(&pending);
                    let cancelled = self.action_cancellation(true);
                    let sender = self.sender.clone();
                    let backend = self.backend.clone();
                    let store = self.store.clone();
                    let reload = sender.reload_ticket();
                    let writer = connected.then(|| self.workers.connections.calendar_writer());
                    let queue = if connected { self.workers.connections.queue() } else { &self.workers.actions };
                    Self::schedule(&mut self.state, queue, move || {
                        if cancelled() {
                            return;
                        }
                        let mut outcome = if let Some(write) = writer {
                            write(&sender, &values.0, &|| cancelled() || backend.is_session_locked())
                        } else {
                            plugin.submit_action_form(
                                &stable_key,
                                action_id.as_ref().map_or("", |id| id.0.as_str()),
                                &values.0,
                                &cancelled,
                            )
                        };
                        drop(values);
                        if matches!(outcome, PluginActionOutcome::ReloadConfig) {
                            match sender.reload(&backend, &store, reload) {
                                IpcResponse::Ok { .. } => return,
                                IpcResponse::Error { message, .. } => {
                                    outcome = PluginActionOutcome::Error(format!(
                                        "Saved, but reload failed: {message}"
                                    ));
                                }
                            }
                        }
                        if cancelled() {
                            if matches!(outcome, PluginActionOutcome::Done { .. }) {
                                let _ = sender.tx.send(Box::new(move |brain| {
                                    if !brain.state.is_locked() {
                                        brain.state.clear_saved_state_for_session(session_id);
                                    }
                                }));
                            }
                            return;
                        }
                        if let PluginActionOutcome::OpenTarget {
                            target,
                            hide_overlay,
                        } = outcome
                        {
                            outcome = match backend.open_url_or_path(&target) {
                                Ok(()) => PluginActionOutcome::Done {
                                    hide_overlay,
                                    hud: None,
                                    toast: None,
                                },
                                Err(e) => PluginActionOutcome::Error(e.to_string()),
                            };
                        }
                        let _ = sender.tx.send(Box::new(move |brain| {
                            let _pending = pending;
                            // The launcher keeps its own copy of the connected agenda.
                            if connected && matches!(outcome, PluginActionOutcome::Done { .. }) {
                                brain.workers.agenda.clear();
                            }
                            if cancelled()
                                || !brain.state.same_frame(ticket)
                                || !brain.state.plugins().is_active(&plugin_id)
                            {
                                if !brain.state.is_locked()
                                    && matches!(outcome, PluginActionOutcome::Done { .. })
                                {
                                    brain.state.clear_saved_state_for_session(session_id);
                                }
                                return;
                            }
                            brain.complete_outcome(
                                plugin_id,
                                Some(stable_key),
                                action_id,
                                outcome,
                                false,
                                Some((session_id, frame_id)),
                                None,
                            );
                        }));
                    });
                }
                CoreEffect::ExtensionAlertConfirmed => {
                    self.workers.extensions.finish_alert(true);
                }
                CoreEffect::ExtensionSelectionChanged { plugin_id, frame_id, view_gen, index } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.select_index(
                            &plugin_id, session_id, frame_id, view_gen, index,
                        );
                    }
                }
                CoreEffect::ExtensionQueryChanged {
                    plugin_id,
                    frame_id,
                    query_gen,
                    query,
                } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.query_changed(
                            &plugin_id,
                            session_id,
                            frame_id,
                            query_gen,
                            query,
                        );
                    }
                }
                CoreEffect::ExtensionFilterChanged {
                    plugin_id,
                    frame_id,
                    filter_id,
                } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.filter_changed(
                            &plugin_id,
                            session_id,
                            frame_id,
                            filter_id,
                        );
                    }
                }
                CoreEffect::ExtensionActivate {
                    plugin_id,
                    frame_id,
                    target_item_id,
                    action_id,
                } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.execute_action(
                            &plugin_id,
                            session_id,
                            frame_id,
                            target_item_id,
                            action_id,
                        );
                    }
                }
                CoreEffect::ExtensionFormSubmit {
                    plugin_id,
                    frame_id,
                    values,
                } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.submit_form(
                            &plugin_id,
                            session_id,
                            frame_id,
                            values,
                        );
                    }
                }
                CoreEffect::ExtensionPopView {
                    plugin_id,
                    frame_id,
                } => {
                    if let Some(session_id) = self.state.visible_session() {
                        self.workers.extensions.pop_view(
                            &plugin_id,
                            session_id,
                            frame_id,
                        );
                    }
                }
                CoreEffect::CopyToClipboard { text, concealed } => {
                    if !concealed
                        && self.state.private_detail()
                        && let Some(ticket) = self.state.current_ticket()
                    {
                        self.write_history(Zeroizing::new(text), false, ticket);
                    } else {
                        self.clipboard(text, concealed, None)
                    }
                }
                CoreEffect::PasteToOriginApp { origin_app, text } => {
                    self.clipboard(text, false, Some(origin_app))
                }
                CoreEffect::ExecutePluginAction {
                    plugin_id,
                    stable_key,
                    action_id,
                    mut payload,
                    fallback_text,
                } => {
                    if !plugin_id.is_builtin() {
                        if !self.state.plugins().is_active(&plugin_id) {
                            continue;
                        }
                        let Some(session_id) = self.state.visible_session() else {
                            continue;
                        };
                        if action_id.0 != "run" {
                            self.extension_catalog_action(&plugin_id, &stable_key, &action_id.0);
                            continue;
                        }
                        let command_id = stable_key.command_id().unwrap_or("default").to_string();
                        let launch_context = payload
                            .remove("__launch_context__")
                            .and_then(|raw| serde_json::from_str(&raw).ok());
                        let Some(granted_capabilities) = self
                            .state
                            .plugins()
                            .get(&plugin_id)
                            .filter(|p| p.is_authorized())
                            .map(|p| p.manifest.capabilities.clone())
                        else { continue };
                        if let Err(msg) = self.workers.extensions.invoke_command(
                            &self.backend,
                            self.state.config(),
                            &plugin_id,
                            session_id,
                            command_id,
                            payload,
                            fallback_text,
                            launch_context,
                            &self.workers.actions,
                            granted_capabilities,
                        ) {
                            self.state.show_toast(ToastStyle::Failure, msg, None);
                        }
                        continue;
                    }
                    if plugin_id.as_str() == cast_plugins_builtin::connections::ID
                        || (plugin_id.as_str() == "builtin.settings" && action_id.0 == "connections")
                    {
                        self.connection_action(stable_key, &action_id.0);
                        continue;
                    }
                    if plugin_id.as_str() == cast_plugins_builtin::clipboard::ID {
                        self.history_action(stable_key, action_id.0);
                        continue;
                    }
                    let Some(plugin) = self.plugins.get(&plugin_id).cloned() else {
                        continue;
                    };
                    if !self.state.plugins().is_active(&plugin_id) {
                        continue;
                    }
                    if plugin_id.as_str() == "builtin.widgets"
                        && stable_key.as_str() == "builtin.widgets:preview"
                        && action_id.0 == "refresh-desktop"
                    {
                        if !self.workers.desktop.request_refresh() {
                            self.state.show_toast(ToastStyle::Warning, "Enable desktop widgets in Settings", None);
                        }
                        continue;
                    }
                    if payload.is_empty()
                        && stable_key.as_str() == "builtin.todoist:quick-add"
                        && plugin_id.as_str() == "builtin.todoist"
                        && action_id.0 == "open"
                    {
                        // Pure form metadata: publish the input in the first snapshot,
                        // even when the action worker is busy with another request.
                        let (title, label, fields) = cast_plugins_builtin::todoist_quick_add_form();
                        self.state.push_form_view(plugin_id, stable_key, title, label, fields);
                        continue;
                    }
                    if payload.is_empty()
                        && let Some(placeholder) = plugin.search_placeholder(&stable_key, &action_id.0)
                    {
                        self.state.push_search_view(plugin_id, placeholder.into(), plugin.search_on_empty());
                        continue;
                    }
                    if plugin_id.as_str() == "builtin.system"
                        && stable_key.as_str() == "builtin.system:plugins"
                        && action_id.0 == "run"
                    {
                        let registry = self.state.plugins();
                        let mut rows = registry.iter().map(|p| {
                            let id = &p.manifest.id;
                            let status = if registry.is_active(id) { "Active" } else if !p.enabled {
                                "Disabled"
                            } else if !p.is_authorized() {
                                "Permission required"
                            } else {
                                "Replaced"
                            };
                            format!("- {} · `{}` · {status}", p.manifest.name, id.as_str())
                        }).collect::<Vec<_>>();
                        rows.sort();
                        self.state.push_detail(plugin_id, "Installed Plugins".into(), rows.join("\n"), vec![]);
                        continue;
                    }
                    if plugin_id.as_str() == "builtin.system"
                        && stable_key.plugin_id() == Some("builtin.system")
                        && action_id.0 == "run"
                        && let Some(command) = stable_key.command_id().and_then(cast_plugins_builtin::system::command)
                    {
                        self.system_command(command);
                        continue;
                    }
                    let detail_target = self.state.active_detail_target();
                    // Shortcut edits originate in any action panel, including
                    // private and extension frames without a built-in query.
                    let active = self.state.active_action_ticket();
                    let recorder = plugin_id.as_str() == "builtin.shortcuts" && active.is_none();
                    let Some(ticket) = (if recorder { self.state.current_ticket() } else { active }) else {
                        continue;
                    };
                    if plugin_id.as_str() == cast_plugins_builtin::scripts::ID
                        && matches!(action_id.0.as_str(), "run" | "run-output")
                    {
                        let mut payload = payload;
                        if action_id.0 == "run-output" {
                            payload.insert("show_output".into(), "true".into());
                        }
                        self.open_script(stable_key, payload, ticket);
                        continue;
                    }
                    let action_session = ticket.session_id();
                    // Home and the app panel resolve to the same command. Keep
                    // key repeat from creating a second note or draft while
                    // the first launch is still waiting for the worker.
                    let app_guard = if plugin_id.as_str() == "builtin.apps"
                        && payload.contains_key("app_command")
                    {
                        if self.workers.pending_app_command.upgrade().is_some_and(|pending| {
                            pending.0 == action_session && pending.1 == stable_key
                        }) {
                            continue;
                        }
                        let guard = Arc::new((action_session, stable_key.clone()));
                        self.workers.pending_app_command = Arc::downgrade(&guard);
                        Some(guard)
                    } else {
                        None
                    };
                    let dismissed = plugin.dismiss_before_execute(&stable_key, &action_id.0, &payload);
                    let ticket = if dismissed {
                        self.state.hide_after_action(self.now_monotonic());
                        self.publish_snapshot();
                        None
                    } else {
                        Some(ticket)
                    };
                    self.workers.sync_ticket(if recorder { active } else { ticket });
                    let cancelled = self.action_cancellation(ticket.is_some());
                    let stale = (!dismissed).then(|| self.workers.search.cancellation());
                    let add_calendars = plugin_id.as_str() == "builtin.calendar"
                        && (stable_key.as_str() == "builtin.calendar:create"
                            || (stable_key.as_str() == "builtin.calendar:search"
                                && action_id.0 == "duplicate"))
                        && self.state.plugins().is_active(&PluginId::new(cast_plugins_builtin::connections::ID));
                    let checks = (plugin_id.as_str() == "builtin.settings" && action_id.0 == "diagnostics")
                        .then(|| diagnostics::prepare(self, &mut payload));
                    let cancelled = move || cancelled() || stale.as_ref().is_some_and(|f| f());
                    let sender = self.sender.clone();
                    let backend = self.backend.clone();
                    let store = self.store.clone();
                    let reload = sender.reload_ticket();
                    Self::schedule(&mut self.state, &self.workers.actions, move || {
                        if cancelled() {
                            return;
                        }
                        if let Some(check) = checks {
                            check(&mut payload);
                        }
                        let mut outcome = plugin.execute_cancellable(
                            &stable_key,
                            &action_id.0,
                            &payload,
                            fallback_text.as_deref(),
                            &cancelled,
                        );
                        if add_calendars && !cancelled() {
                            connections::add_calendars(&sender, &mut outcome);
                        }
                        // The edit may already be durable even if the view has closed.
                        // Epoch and revision checks still guard the staged catalog.
                        if matches!(outcome, PluginActionOutcome::ReloadConfig) {
                            match sender.reload(&backend, &store, reload) {
                                IpcResponse::Ok { .. } => return,
                                IpcResponse::Error { message, .. } => {
                                    outcome = PluginActionOutcome::Error(format!("Saved, but reload failed: {message}"));
                                }
                            }
                        }
                        if cancelled() {
                            if matches!(outcome, PluginActionOutcome::Done { .. }) {
                                let _ = sender.tx.send(Box::new(move |brain| {
                                    if !brain.state.is_locked() {
                                        brain.state.clear_saved_state_for_session(action_session);
                                    }
                                }));
                            }
                            return;
                        }
                        if let PluginActionOutcome::OpenTarget {
                            target,
                            hide_overlay,
                        } = outcome
                        {
                            outcome = match backend.open_url_or_path(&target) {
                                Ok(()) => PluginActionOutcome::Done {
                                    hide_overlay,
                                    hud: None,
                                    toast: None,
                                },
                                Err(e) => PluginActionOutcome::Error(e.to_string()),
                            };
                        }
                        let _ = sender.tx.send(Box::new(move |brain| {
                            let _app_guard = app_guard;
                            let current = if recorder {
                                brain.state.current_ticket()
                            } else {
                                brain.state.active_action_ticket()
                            };
                            if cancelled()
                                || (ticket.is_some() && current != ticket)
                                || !brain.state.plugins().is_active(&plugin_id)
                            {
                                if !brain.state.is_locked()
                                    && matches!(outcome, PluginActionOutcome::Done { .. })
                                {
                                    brain.state.clear_saved_state_for_session(action_session);
                                }
                                return;
                            }
                            brain.complete_outcome(
                                plugin_id,
                                Some(stable_key),
                                Some(action_id),
                                outcome,
                                dismissed,
                                None,
                                detail_target,
                            );
                        }));
                    });
                }
                CoreEffect::PersistClipboard {
                    text,
                    source_app_id,
                    ..
                } => {
                    self.capture_history(cast_platform::ClipboardCapture {
                        text,
                        source_app_id,
                        sensitivity: cast_platform::ClipboardSensitivity::Normal,
                        echo_nonce: None,
                    });
                }
                CoreEffect::PersistFrecency {
                    stable_key,
                    score,
                    last_used_epoch_secs,
                } => {
                    let store = self.store.clone();
                    let cancelled = self.cancellation();
                    Self::schedule(&mut self.state, &self.workers.storage, move || {
                        let mut guard = store.lock().unwrap();
                        let Some(db) = guard.as_mut() else { return };
                        if cancelled() {
                            return;
                        }
                        let _ = db.upsert_frecency(&stable_key, score, last_used_epoch_secs);
                    });
                }
            }
        }
    }

    fn complete(&mut self, plugin_id: PluginId, outcome: PluginActionOutcome, dismissed: bool) {
        self.complete_with_key(plugin_id, None, outcome, dismissed);
    }

    fn complete_with_key(
        &mut self,
        plugin_id: PluginId,
        stable_key: Option<cast_protocol::StableCommandKey>,
        outcome: PluginActionOutcome,
        dismissed: bool,
    ) {
        self.complete_outcome(plugin_id, stable_key, None, outcome, dismissed, None, None);
    }

    fn complete_outcome(
        &mut self,
        plugin_id: PluginId,
        stable_key: Option<cast_protocol::StableCommandKey>,
        action_id: Option<cast_protocol::ActionId>,
        outcome: PluginActionOutcome,
        dismissed: bool,
        form_target: Option<(cast_protocol::SessionId, cast_protocol::FrameId)>,
        detail_target: Option<(cast_protocol::SessionId, cast_protocol::FrameId)>,
    ) {
        let needs_overlay = matches!(
            outcome,
            PluginActionOutcome::Error(_)
                | PluginActionOutcome::FormValidationErrors(_)
                | PluginActionOutcome::PushDetail { .. }
                | PluginActionOutcome::PushDetailWithActions { .. }
                | PluginActionOutcome::PushSearch { .. }
                | PluginActionOutcome::PushGrid { .. }
                | PluginActionOutcome::PushForm { .. }
                | PluginActionOutcome::Done {
                    hide_overlay: false,
                    ..
                }
                | PluginActionOutcome::CopyToClipboard {
                    hide_overlay: false,
                    ..
                }
                | PluginActionOutcome::PasteToOrigin {
                    hide_overlay: false,
                    ..
                }
        );
        if dismissed && !self.state.is_visible() && needs_overlay {
            self.state.clear_stashed_form();
            let _ = self.state.show(None, self.now_monotonic(), self.now_wall());
        }
        let hidden = !self.state.is_visible();
        let completed = matches!(
            outcome,
            PluginActionOutcome::Done { .. }
                | PluginActionOutcome::CopyToClipboard { .. }
                | PluginActionOutcome::PasteToOrigin { .. }
                | PluginActionOutcome::Confetti { .. }
        );
        let hide = match outcome {
            PluginActionOutcome::ReloadConfig => unreachable!("reload handled on the action worker"),
            PluginActionOutcome::PushSearch { placeholder } => {
                let initial = self.plugins.get(&plugin_id).is_some_and(|p| p.search_on_empty());
                self.state.push_search_view(plugin_id, placeholder, initial);
                false
            }
            PluginActionOutcome::PushGrid {
                placeholder,
                columns,
            } => {
                let filter = self.plugins.get(&plugin_id).and_then(|p| p.search_filter());
                if let Some(frame_id) = self.state.push_grid_view(
                    plugin_id,
                    placeholder,
                    columns,
                    String::new(),
                    filter,
                ) {
                    self.state.set_grid_sections(frame_id, Vec::new(), true);
                }
                false
            }
            PluginActionOutcome::PushForm {
                title,
                submit_label,
                fields,
            } => {
                let key = stable_key
                    .unwrap_or_else(|| cast_protocol::StableCommandKey::new(plugin_id.as_str(), "form"));
                self.state
                    .push_action_form(plugin_id, key, action_id, title, submit_label, fields);
                false
            }
            PluginActionOutcome::InsertTemplate { template } => {
                if plugin_id.as_str() == "builtin.snippets" {
                    self.expand_template(template);
                }
                return;
            }
            PluginActionOutcome::Done {
                hide_overlay,
                hud,
                toast,
            } => {
                if let Some((sid, fid)) = form_target {
                    self.state.pop_form_frame(sid, fid);
                }
                if let Some((sid, fid)) = detail_target {
                    if self.state.pop_detail_frame(sid, fid) {
                        self.state.refresh_active_search();
                    }
                } else if plugin_id.as_str() == "builtin.uninstaller" {
                    self.state.refresh_active_search();
                }
                if hidden {
                    self.state.queue_hidden_feedback(
                        hud,
                        toast.map(|t| (ToastStyle::Info, t)),
                    );
                } else {
                    if let Some(hud) = hud {
                        self.state.show_hud(hud);
                    }
                    if let Some(toast) = toast {
                        self.state.show_toast(ToastStyle::Info, toast, None);
                    }
                }
                hide_overlay
            }
            PluginActionOutcome::CopyToClipboard {
                text,
                concealed,
                hud,
                hide_overlay,
            } => {
                if let Some((sid, fid)) = form_target {
                    self.state.pop_form_frame(sid, fid);
                }
                self.clipboard(text, concealed, None);
                if hidden {
                    self.state.queue_hidden_feedback(hud, None);
                } else if let Some(hud) = hud {
                    self.state.show_hud(hud);
                }
                hide_overlay
            }
            PluginActionOutcome::PasteToOrigin {
                text,
                hud,
                hide_overlay,
            } => {
                let origin = self.state.paste_origin();
                if let Some((sid, fid)) = form_target {
                    self.state.pop_form_frame(sid, fid);
                }
                self.clipboard(text, false, origin);
                if hidden {
                    self.state.queue_hidden_feedback(hud, None);
                } else if let Some(hud) = hud {
                    self.state.show_hud(hud);
                }
                hide_overlay
            }
            PluginActionOutcome::Confetti { hud } => {
                if let Some((sid, fid)) = form_target {
                    self.state.pop_form_frame(sid, fid);
                }
                if !self.state.is_locked() {
                    self.mailbox.publish(BrainToUi::Confetti {
                        lock_epoch: self.state.lock_epoch(),
                    });
                }
                if hidden {
                    self.state.queue_hidden_feedback(hud, None);
                } else if let Some(hud) = hud {
                    self.state.show_hud(hud);
                }
                false
            }
            PluginActionOutcome::PushDetail {
                title,
                markdown,
                metadata,
            } => {
                self.state.push_detail(plugin_id, title, markdown, metadata);
                false
            }
            PluginActionOutcome::PushDetailWithActions {
                title,
                markdown,
                metadata,
                actions,
                payload,
            } => {
                self.state.push_detail_with_actions(
                    plugin_id,
                    stable_key,
                    title,
                    markdown,
                    metadata,
                    actions,
                    payload,
                );
                false
            }
            PluginActionOutcome::FormValidationErrors(errors) => {
                let fallback_msg = errors.values().next().cloned();
                let applied = form_target.is_some_and(|(sid, fid)| {
                    self.state.set_form_validation_errors(sid, fid, errors)
                });
                if !applied {
                    let msg = fallback_msg.unwrap_or_else(|| "Validation failed".into());
                    self.state.show_toast(ToastStyle::Failure, msg, None);
                }
                false
            }
            PluginActionOutcome::Error(msg) => {
                self.state.show_toast(ToastStyle::Failure, msg, None);
                false
            }
            PluginActionOutcome::OpenTarget { .. } => unreachable!("resolved on worker"),
        };
        if hide {
            self.state.hide_after_action(self.now_monotonic());
        } else if completed {
            self.state.mark_action_completed();
        }
        self.publish_snapshot();
    }
}

#[cfg(test)]
mod snippet_tests;

#[cfg(test)]
mod tests {
    use super::*;
    include!("clipboard_tests.rs");
    use cast_platform::{BackendCapabilities, MockPlatformBackend};
    use cast_protocol::UiSnapshot;
    use std::time::Duration;

    #[test]
    fn blocked_workers_cannot_delay_escape_or_revive_a_locked_session() {
        let (sender, updates) = BrainSender::channel(0);
        let mut state = LauncherState::new(
            AeroCastConfig::default_for_profile(OsProfile::Macos),
            BackendCapabilities::all(),
        );
        state.show(None, SimInstant(0), SimWallTime(0));
        let session_id = state.snapshot().session_id.unwrap();
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            state,
            boot_instant: Instant::now(),
            backend: Arc::new(MockPlatformBackend::default()),
            workers: Workers::new(&sender, store.clone()),
            store,
            plugins: Providers::new(),
            mailbox: mailbox.clone(),
            sender: sender.clone(),
        };
        let (release, wait) = sync_channel(1);
        let (started, ready) = sync_channel(1);
        let cancelled = brain.cancellation();
        let (finish, finished) = sync_channel(1);
        brain
            .workers
            .actions
            .send(Box::new(move || {
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(3)).unwrap();
                finish.send(cancelled()).unwrap();
            }))
            .unwrap();
        ready.recv_timeout(Duration::from_secs(1)).unwrap();
        let db = brain.store.clone();
        let guard = db.lock().unwrap();
        brain.apply_effects(vec![CoreEffect::PersistFrecency {
            stable_key: cast_protocol::StableCommandKey::new("builtin.test", "item"),
            score: 1.0,
            last_used_epoch_secs: 0,
        }]);
        sender.ui(UiIntent::Escape { session_id });
        updates.recv().unwrap()(&mut brain);
        assert!(!brain.state.is_visible());
        brain.state.show(None, SimInstant(1), SimWallTime(0));
        brain.publish_snapshot();
        sender.session_event(true, &mailbox);
        assert_eq!(mailbox.read_latest().1, UiSnapshot::hidden(1));
        updates.recv().unwrap()(&mut brain);
        assert!(brain.state.is_locked());
        sender.session_event(false, &mailbox);
        updates.recv().unwrap()(&mut brain);
        assert_eq!(mailbox.read_latest().1, UiSnapshot::hidden(2));
        drop(guard);
        release.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn uninstaller_detail_view_executes_uninstall_and_pops_back_to_search() {
        use cast_protocol::ViewNode;

        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("AeroSpace.app");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::write(app_dir.join("bin"), vec![0u8; 1024]).unwrap();

        let (sender, updates) = BrainSender::channel(0);
        let cfg = AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos)
            .unwrap();
        let mock = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            apps: std::sync::Mutex::new(vec![cast_platform::InstalledApp {
                app_id: "bobko.aerospace".into(),
                name: "AeroSpace".into(),
                path: app_dir.clone(),
                keywords: vec![],
            }]),
            ..Default::default()
        });
        let backend: Arc<dyn PlatformBackend> = mock.clone();
        let (mut state, plugins) =
            index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        let session_id = state.snapshot().session_id.unwrap();
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            state,
            boot_instant: Instant::now(),
            backend,
            workers: Workers::new(&sender, store.clone()),
            store,
            plugins,
            mailbox,
            sender,
        };

        // Open Uninstall Applications search view.
        brain.state.push_search_view(
            PluginId::new("builtin.uninstaller"),
            "Choose an application to uninstall…".into(),
            true,
        );
        brain.publish_snapshot();
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);

        // Select AeroSpace -> preview opens actionable Detail view.
        let (list_frame_id, item_id, preview_action_id) = match brain.state.snapshot().active_view {
            Some(ViewNode::List {
                frame_id, sections, ..
            }) => {
                let item = &sections[0].items[0];
                (frame_id, item.id.clone(), item.actions[0].id.clone())
            }
            other => panic!("expected search List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::Activate {
            session_id,
            frame_id: list_frame_id,
            target_item_id: item_id,
            action_id: preview_action_id,
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);

        let detail_frame_id = match brain.state.snapshot().active_view {
            Some(ViewNode::Detail {
                frame_id,
                title,
                actions,
                ..
            }) => {
                assert_eq!(title, "Uninstall AeroSpace");
                assert_eq!(actions[0].id.0, "uninstall");
                assert!(actions[0].destructive);
                frame_id
            }
            other => panic!("expected Detail view, got {other:?}"),
        };

        // Trigger uninstall from the Detail view -> confirmation dialog appears.
        brain.handle_intent(UiIntent::Activate {
            session_id,
            frame_id: detail_frame_id,
            target_item_id: cast_protocol::ItemId("detail".into()),
            action_id: cast_protocol::ActionId("uninstall".into()),
        });
        let confirm = brain
            .state
            .snapshot()
            .confirmation
            .expect("expected confirmation dialog");
        assert_eq!(confirm.confirm_label, "Move to Trash");

        // Confirm after dwell time -> executes uninstall, trashes app, pops detail view, shows HUD.
        let confirm_time = SimInstant(brain.now_monotonic().0 + 600);
        let toggle = brain.state.handle_intent(
            UiIntent::ConfirmationToggleFocus {
                session_id,
                confirm_gen: confirm.confirm_gen,
            },
            confirm_time,
            brain.now_wall(),
        );
        brain.apply_effects(toggle);
        let effects = brain.state.handle_intent(
            UiIntent::ConfirmationConfirm {
                session_id,
                confirm_gen: confirm.confirm_gen,
            },
            confirm_time,
            brain.now_wall(),
        );
        brain.apply_effects(effects);
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);

        assert_eq!(*mock.trashed_paths.lock().unwrap(), vec![app_dir]);
        assert!(matches!(
            brain.state.snapshot().active_view,
            Some(ViewNode::List { .. })
        ));
        assert!(
            brain
                .state
                .snapshot()
                .hud
                .is_some_and(|h| h.message.contains("AeroSpace"))
        );
    }

    #[test]
    fn enter_on_app_reopens_at_home_even_when_blur_races_launch() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("Safari.app");
        std::fs::create_dir_all(&app_dir).unwrap();

        let (sender, updates) = BrainSender::channel(0);
        let cfg = AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos)
            .unwrap();
        let mock = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            apps: std::sync::Mutex::new(vec![cast_platform::InstalledApp {
                app_id: "com.apple.Safari".into(),
                name: "Safari".into(),
                path: app_dir.clone(),
                keywords: vec![],
            }]),
            ..Default::default()
        });
        let backend: Arc<dyn PlatformBackend> = mock.clone();
        let (mut state, plugins) =
            index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            state,
            boot_instant: Instant::now(),
            backend,
            workers: Workers::new(&sender, store.clone()),
            store,
            plugins,
            mailbox,
            sender,
        };

        let root_frame = |brain: &BrainHost| match brain.state.snapshot().active_view {
            Some(cast_protocol::ViewNode::List { frame_id, .. }) => frame_id,
            other => panic!("expected root List, got {other:?}"),
        };

        // 1. Normal Enter on Safari: completes and hides; reopening lands back at home.
        let (ticket, _) = brain.state.active_root_query().unwrap();
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: ticket.session_id(),
            frame_id: root_frame(&brain),
            query: "Safari".into(),
        });
        let (frame_id, item_id, action_id) = match brain.state.snapshot().active_view {
            Some(cast_protocol::ViewNode::List {
                frame_id, sections, ..
            }) => {
                let item = &sections[0].items[0];
                (frame_id, item.id.clone(), item.actions[0].id.clone())
            }
            other => panic!("expected root List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::Activate {
            session_id: ticket.session_id(),
            frame_id,
            target_item_id: item_id,
            action_id,
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        assert!(!brain.state.is_visible());
        assert!(brain.state.show(None, SimInstant(100), SimWallTime(0)));
        assert_eq!(brain.state.active_root_query().unwrap().1, "");

        // 2. BlurHide racing before worker completion still clears the saved query.
        let (ticket2, _) = brain.state.active_root_query().unwrap();
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: ticket2.session_id(),
            frame_id: root_frame(&brain),
            query: "Safari".into(),
        });
        let (frame_id2, item_id2, action_id2) = match brain.state.snapshot().active_view {
            Some(cast_protocol::ViewNode::List {
                frame_id, sections, ..
            }) => {
                let item = &sections[0].items[0];
                (frame_id, item.id.clone(), item.actions[0].id.clone())
            }
            other => panic!("expected root List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::Activate {
            session_id: ticket2.session_id(),
            frame_id: frame_id2,
            target_item_id: item_id2,
            action_id: action_id2,
        });
        // Simulate open_url_or_path completing on the worker while BlurHide arrives on
        // Brain before the completion callback is drained.
        let completion = updates.recv_timeout(Duration::from_secs(2)).unwrap();
        brain.handle_intent(UiIntent::BlurHide);
        assert!(!brain.state.is_visible());
        completion(&mut brain);
        let reopen_at = SimInstant(brain.now_monotonic().0 + 1_000);
        assert!(brain.state.show(None, reopen_at, SimWallTime(0)));
        assert_eq!(brain.state.active_root_query().unwrap().1, "");

        // 3. Clicking away without pressing Enter still returns to where the user left off.
        let (ticket3, _) = brain.state.active_root_query().unwrap();
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: ticket3.session_id(),
            frame_id: root_frame(&brain),
            query: "Saf".into(),
        });
        brain.handle_intent(UiIntent::BlurHide);
        assert!(!brain.state.is_visible());
        let reopen_at2 = SimInstant(brain.now_monotonic().0 + 1_000);
        assert!(brain.state.show(None, reopen_at2, SimWallTime(0)));
        assert_eq!(brain.state.active_root_query().unwrap().1, "Saf");
    }

    #[test]
    fn inflight_blur_during_done_action_and_extension_command_complete_reopen_at_home() {
        use cast_plugin_api::{
            BuiltinPlugin, CapabilitySet, CatalogEntry, PluginActionOutcome, PluginManifest,
            PluginRuntimeKind,
        };
        use cast_protocol::{ActionId, ActionNode, IconSpec, StableCommandKey};
        use std::sync::mpsc::sync_channel;

        struct BlockingDonePlugin {
            entered: std::sync::mpsc::SyncSender<()>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl BuiltinPlugin for BlockingDonePlugin {
            fn manifest(&self) -> PluginManifest {
                PluginManifest {
                    id: PluginId::new("builtin.test_focus"),
                    name: "Test Focus".into(),
                    version: "0.1.0".into(),
                    api_version: 1,
                    description: String::new(),
                    runtime: PluginRuntimeKind::Builtin,
                    platforms: vec![],
                    capabilities: CapabilitySet::default(),
                    replaces: None,
                    commands: vec![],
                    tools: vec![],
                    preferences: vec![],
                }
            }
            fn execute(
                &self,
                _key: &StableCommandKey,
                _action_id: &str,
                _payload: &std::collections::BTreeMap<String, String>,
                _fallback_text: Option<&str>,
            ) -> PluginActionOutcome {
                let _ = self.entered.send(());
                let _ = self
                    .release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2));
                PluginActionOutcome::Done {
                    hide_overlay: true,
                    hud: None,
                    toast: None,
                }
            }
        }

        let (entered_tx, entered_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        let plugin: Arc<dyn BuiltinPlugin> = Arc::new(BlockingDonePlugin {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        });
        let pid = PluginId::new("builtin.test_focus");
        let entry = CatalogEntry {
            plugin_id: pid.clone(),
            stable_key: StableCommandKey::new("builtin.test_focus", "focus"),
            title: "Focus Window".into(),
            subtitle: None,
            keywords: vec![],
            icon: IconSpec::Emoji("W".into()),
            category: "Windows".into(),
            priority: 0,
            actions: vec![ActionNode {
                id: ActionId("run".into()),
                title: "Focus".into(),
                shortcut: Some("Enter".into()),
                destructive: false,
                section: None,
            }],
            payload: std::collections::BTreeMap::new(),
        };

        let (sender, updates) = BrainSender::channel(0);
        let cfg = AeroCastConfig::parse_for_profile("[scripts]\ndirectories=[]", OsProfile::Macos)
            .unwrap();
        let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        });
        let mut state = LauncherState::new(cfg, BackendCapabilities::all());
        state
            .configure_plugins([plugin.manifest()], &HashMap::new())
            .unwrap();
        state
            .set_plugin_entries(&pid, vec![entry], SimWallTime(0))
            .unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let store = Arc::new(Mutex::new(None));
        let mut plugins = HashMap::new();
        plugins.insert(pid, plugin);
        let mut brain = BrainHost {
            state,
            boot_instant: Instant::now(),
            backend,
            workers: Workers::new(&sender, store.clone()),
            store,
            plugins,
            mailbox,
            sender,
        };

        let root_frame = |brain: &BrainHost| match brain.state.snapshot().active_view {
            Some(cast_protocol::ViewNode::List { frame_id, .. }) => frame_id,
            other => panic!("expected root List, got {other:?}"),
        };

        // 1. BlurHide fires WHILE execute_cancellable is still in-flight, before returning Done.
        let (ticket, _) = brain.state.active_root_query().unwrap();
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: ticket.session_id(),
            frame_id: root_frame(&brain),
            query: "Focus".into(),
        });
        let (frame_id, item_id, action_id) = match brain.state.snapshot().active_view {
            Some(cast_protocol::ViewNode::List {
                frame_id, sections, ..
            }) => {
                let item = &sections[0].items[0];
                (frame_id, item.id.clone(), item.actions[0].id.clone())
            }
            other => panic!("expected root List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::Activate {
            session_id: ticket.session_id(),
            frame_id,
            target_item_id: item_id,
            action_id,
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // BlurHide arrives while the worker is mid-execution (flips cancelled() == true).
        brain.handle_intent(UiIntent::BlurHide);
        assert!(!brain.state.is_visible());
        // Now the worker finishes with Done and posts clear_saved_state_for_session.
        release_tx.send(()).unwrap();
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        let reopen_at = SimInstant(brain.now_monotonic().0 + 1_000);
        assert!(brain.state.show(None, reopen_at, SimWallTime(0)));
        assert_eq!(brain.state.active_root_query().unwrap().1, "");

        // 2. Extension CommandComplete after BlurHide still clears the saved query even though
        //    sync_extension_frames cleared awaiting_view on hide.
        let (ticket2, _) = brain.state.active_root_query().unwrap();
        let ext_pid = PluginId::new("ext.demo");
        brain.handle_intent(UiIntent::QueryChanged {
            session_id: ticket2.session_id(),
            frame_id: root_frame(&brain),
            query: "demo".into(),
        });
        brain
            .workers
            .extensions
            .record_pending_command_for_test(ext_pid.clone(), ticket2.session_id());
        brain.handle_intent(UiIntent::BlurHide);
        assert!(!brain.state.is_visible());
        brain.handle_extension_event(cast_ext_host::ExtensionEvent::CommandComplete {
            plugin_id: ext_pid,
        });
        let reopen_at2 = SimInstant(brain.now_monotonic().0 + 2_000);
        assert!(brain.state.show(None, reopen_at2, SimWallTime(0)));
        assert_eq!(brain.state.active_root_query().unwrap().1, "");
    }

    #[test]
    fn theme_editor_previews_on_navigation_and_reverts_on_escape_or_blur() {
        use cast_protocol::{ViewNode, appearance};

        let (sender, updates) = BrainSender::channel(0);
        let cfg = AeroCastConfig::parse_for_profile(
            "[general]\ntheme = \"rust\"\n[scripts]\ndirectories=[]",
            OsProfile::Macos,
        )
        .unwrap();
        let backend: Arc<dyn PlatformBackend> = Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        });
        let (mut state, plugins) =
            index_catalog(cfg, &backend, vec![], &HashMap::new(), CatalogLoad::Startup).unwrap();
        state.show(None, SimInstant(0), SimWallTime(0));
        let session_id = state.snapshot().session_id.unwrap();
        let mailbox = UiMailbox::new(state.snapshot(), |_| {});
        let store = Arc::new(Mutex::new(None));
        let mut brain = BrainHost {
            state,
            boot_instant: Instant::now(),
            backend,
            workers: Workers::new(&sender, store.clone()),
            store,
            plugins,
            mailbox: mailbox.clone(),
            sender,
        };
        brain.apply_theme();

        let rust_colors = appearance::lookup("rust").colors;
        let dark_colors = appearance::lookup("dark").colors;
        let forest_colors = appearance::lookup("forest").colors;
        let gruvbox_colors = appearance::lookup("gruvbox-dark").colors;
        assert_eq!(mailbox.theme_colors(), rust_colors);

        // Open Theme Editor
        brain.state.push_search_view(
            PluginId::new("builtin.themes"),
            "Choose a theme…".into(),
            true,
        );
        brain.publish_snapshot();
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);

        let snap = brain.state.snapshot();
        assert_eq!(snap.breadcrumbs, ["core.root", "builtin.themes"]);
        assert_eq!(snap.breadcrumb_labels, ["", "Themes"]);

        let (frame_id, view_gen, selected_index) = match snap.active_view {
            Some(ViewNode::List {
                frame_id,
                view_gen,
                selected_index,
                ..
            }) => (frame_id, view_gen, selected_index),
            other => panic!("expected Theme Editor List, got {other:?}"),
        };
        // Pre-selects current preset (Rust, index 1) without flashing away from Rust.
        assert_eq!(selected_index, Some(1));
        assert_eq!(mailbox.theme_colors(), rust_colors);

        // Arrow down -> Forest live preview
        brain.handle_intent(UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: 1,
        });
        assert_eq!(mailbox.theme_colors(), forest_colors);

        // PageDown (+8 from index 2 -> index 10 Gruvbox Dark) -> Gruvbox Dark live preview
        brain.handle_intent(UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: 8,
        });
        assert_eq!(mailbox.theme_colors(), gruvbox_colors);

        // PageUp (-8 back to index 2 Forest) -> Forest live preview
        brain.handle_intent(UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: -8,
        });
        assert_eq!(mailbox.theme_colors(), forest_colors);

        // SelectIndex (index 0 AeroCast Dark) -> Dark live preview
        brain.handle_intent(UiIntent::SelectIndex {
            session_id,
            frame_id,
            view_gen,
            index: 0,
        });
        assert_eq!(mailbox.theme_colors(), dark_colors);

        // Typing a custom color previews it immediately
        brain.handle_intent(UiIntent::QueryChanged {
            session_id,
            frame_id,
            query: "accent #147D75".into(),
        });
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        assert_eq!(mailbox.theme_colors()[6], 0x147D75);

        // First Escape clears the query and restores the saved theme
        brain.handle_intent(UiIntent::Escape { session_id });
        assert_eq!(mailbox.theme_colors(), rust_colors);
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        assert_eq!(mailbox.theme_colors(), rust_colors);

        // Move to Forest again, then Escape exits Theme Editor and reverts to Rust
        let (frame_id, view_gen) = match brain.state.snapshot().active_view {
            Some(ViewNode::List {
                frame_id, view_gen, ..
            }) => (frame_id, view_gen),
            other => panic!("expected Theme Editor List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: 1,
        });
        assert_eq!(mailbox.theme_colors(), forest_colors);
        brain.handle_intent(UiIntent::Escape { session_id });
        assert_eq!(brain.state.snapshot().breadcrumbs, ["core.root"]);
        assert_eq!(mailbox.theme_colors(), rust_colors);

        // Re-open, preview Forest, then BlurHide -> also reverts to Rust
        brain.state.push_search_view(
            PluginId::new("builtin.themes"),
            "Choose a theme…".into(),
            true,
        );
        brain.publish_snapshot();
        updates.recv_timeout(Duration::from_secs(2)).unwrap()(&mut brain);
        let (frame_id, view_gen) = match brain.state.snapshot().active_view {
            Some(ViewNode::List {
                frame_id, view_gen, ..
            }) => (frame_id, view_gen),
            other => panic!("expected Theme Editor List, got {other:?}"),
        };
        brain.handle_intent(UiIntent::MoveSelection {
            session_id,
            frame_id,
            view_gen,
            delta: 1,
        });
        assert_eq!(mailbox.theme_colors(), forest_colors);
        brain.handle_intent(UiIntent::BlurHide);
        assert_eq!(mailbox.theme_colors(), rust_colors);
    }
}
