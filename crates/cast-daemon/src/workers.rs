//! Bounded queues. Only the Brain thread owns and mutates LauncherState.
#[cfg(test)]
mod emoji_test;
mod snippets;
use super::*;
mod search;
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
mod history;
use zeroize::Zeroizing;

type Job = Box<dyn FnOnce() + Send>;
type Update = Box<dyn FnOnce(&mut BrainHost) + Send>;

#[derive(Clone)]
pub(super) struct BrainSender {
    script_signal: scripts::Signal,
    tx: SyncSender<Update>,
    revision: Arc<AtomicU64>,
    observed_lock: Arc<AtomicU64>,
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
                epoch: Arc::new(AtomicU64::new(epoch)),
                sensitive: history::Sensitive::default(),
                monitored: Arc::default(),
            },
            rx,
        )
    }

    fn epoch(&self) -> u64 {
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
    fn session_event(&self, locked: bool, mailbox: &UiMailbox) {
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
    let (tx, rx) = sync_channel::<Job>(32);
    std::thread::spawn(move || {
        for job in rx {
            job();
        }
    });
    tx
}

pub(super) struct Workers {
    search: search::Lane,
    scripts: scripts::Scripts,
    history: history::History,
    actions: SyncSender<Job>,
    clipboard: SyncSender<Job>,
    storage: SyncSender<Job>,
    revision: Arc<AtomicU64>,
    activation: Arc<AtomicU64>,
    active_ticket: Option<cast_core::QueryTicket>,
}

impl Workers {
    pub fn new(sender: &BrainSender, store: Database) -> Self {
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
            search: search::Lane::new(),
            scripts: Default::default(),
            history: history::History::new(sender.clone()),
            actions: lane(),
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

    pub fn revoke_activation(&self) {
        self.activation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn sync_ticket(&mut self, ticket: Option<cast_core::QueryTicket>) {
        if self.active_ticket != ticket {
            self.revoke_activation();
            self.active_ticket = ticket;
        }
    }
}

impl BrainHost {
    fn change_lock(&mut self, locked: bool) {
        if locked {
            self.workers.history.lock();
            let effects = self.state.on_session_locked();
            self.sync_search();
            self.apply_effects(effects);
            // Wake an idle lane. A full queue already guarantees an epoch check.
            let _ = self.workers.storage.try_send(Box::new(|| {}));
        } else {
            self.state.on_session_unlocked();
            self.init_history();
            self.publish_snapshot();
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
                CoreEffect::System(action) => {
                    self.system_command(cast_plugins_builtin::system::Command::Perform(action))
                }
                CoreEffect::TerminateAllExternalPlugins => {
                    self.workers.invalidate();
                    self.reset_scripts();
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
                    payload,
                    fallback_text,
                } => {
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
                    if payload.is_empty()
                        && let Some(placeholder) = plugin.search_placeholder(&stable_key, &action_id.0)
                    {
                        self.state.push_search(plugin_id, placeholder.into());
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
                    let Some(ticket) = self.state.active_list_ticket() else {
                        continue;
                    };
                    if plugin_id.as_str() == cast_plugins_builtin::scripts::ID {
                        if action_id.0 == "run" {
                            self.open_script(stable_key, payload, ticket);
                        }
                        continue;
                    }
                    self.workers.sync_ticket(Some(ticket));
                    let cancelled = self.action_cancellation(true);
                    let stale = self.workers.search.cancellation();
                    let cancelled = move || cancelled() || stale();
                    let sender = self.sender.clone();
                    let backend = self.backend.clone();
                    Self::schedule(&mut self.state, &self.workers.actions, move || {
                        if cancelled() {
                            return;
                        }
                        let mut outcome = plugin.execute_cancellable(
                            &stable_key,
                            &action_id.0,
                            &payload,
                            fallback_text.as_deref(),
                            &cancelled,
                        );
                        if cancelled() {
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
                            if cancelled()
                                || brain.state.active_list_ticket() != Some(ticket)
                                || !brain.state.plugins().is_active(&plugin_id)
                            {
                                return;
                            }
                            brain.complete(plugin_id, outcome);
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

    fn complete(&mut self, plugin_id: PluginId, outcome: PluginActionOutcome) {
        let hide = match outcome {
            PluginActionOutcome::PushSearch { placeholder } => {
                self.state.push_search(plugin_id, placeholder);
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
                if let Some(hud) = hud {
                    self.state.show_hud(hud);
                }
                if let Some(toast) = toast {
                    self.state.show_toast(ToastStyle::Info, toast, None);
                }
                hide_overlay
            }
            PluginActionOutcome::CopyToClipboard {
                text,
                concealed,
                hud,
                hide_overlay,
            } => {
                self.clipboard(text, concealed, None);
                if let Some(hud) = hud {
                    self.state.show_hud(hud);
                }
                hide_overlay
            }
            PluginActionOutcome::PushDetail {
                title,
                markdown,
                metadata,
            } => {
                self.state.push_detail(plugin_id, title, markdown, metadata);
                false
            }
            PluginActionOutcome::Error(msg) => {
                self.state.show_toast(ToastStyle::Failure, msg, None);
                false
            }
            PluginActionOutcome::OpenTarget { .. } => unreachable!("resolved on worker"),
        };
        if hide {
            self.state.hide(false, self.now_monotonic());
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
}
