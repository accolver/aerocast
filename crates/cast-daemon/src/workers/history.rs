//! Clipboard has a separate serial connection: a keychain prompt cannot block
//! frecency, config reload, session transitions, or the launcher input thread.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use cast_core::PrivateRow;
use cast_platform::{
    ClipboardCapture, ClipboardSensitivity, KeychainBackend, KeychainError,
    clipboard::{Policy, Watch},
};
use cast_plugins_builtin::clipboard::{ID, contextual_copy, history_row};
use cast_protocol::StableCommandKey;
use cast_storage::{ClipboardItemKind, ClipboardLimits, KeyStateKind, StorageError};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use zeroize::Zeroize;
mod pending;
#[cfg(test)]
use pending::QUEUE_BYTES;
use pending::Queue;
pub(super) use pending::Sensitive;

struct Keychain(bool);
// Both database connections can be the first to provision the same master key.
static KEY_INIT: Mutex<()> = Mutex::new(());

pub(crate) fn unlock_secrets(
    db: &mut Store,
    epoch: u64,
    sender: &BrainSender,
) -> Result<(), String> {
    let _guard = KEY_INIT.lock().unwrap();
    if epoch % 2 != 0 || sender.epoch() != epoch {
        return Err("session changed".into());
    }
    if db.key_state() != KeyStateKind::Unlocked {
        db.unlock_with_keychain(&Keychain(!cfg!(test)), wall());
    }
    if sender.epoch() != epoch {
        db.lock_and_zeroize(KeyStateKind::Locked);
        return Err("session changed".into());
    }
    if db.key_state() != KeyStateKind::Unlocked {
        return Err("extension keychain unavailable".into());
    }
    Ok(())
}
impl KeychainBackend for Keychain {
    fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
        if !self.0 {
            return Ok(None);
        }
        cast_storage::SystemKeychain.get_master_key()
    }
    fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError> {
        if !self.0 {
            return Ok(());
        }
        cast_storage::SystemKeychain.store_master_key(key)
    }
}

struct Session {
    epoch: u64,
    revision: u64,
    db: Store,
    limits: ClipboardLimits,
    copy_default: bool,
    recognize_types: bool,
    sequence: Arc<AtomicUsize>,
}

fn wall() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

impl Session {
    fn open(
        p: &Policy,
        mut limits: ClipboardLimits,
        copy_default: bool,
        recognize_types: bool,
        disk: bool,
        mode: &Mutex<String>,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Self> {
        let now = wall();
        let mut persistent = disk.then(|| Store::open(&store_path()).ok()).flatten();
        let state = persistent.as_mut().map(|db| {
            let _guard = KEY_INIT.lock().unwrap();
            db.unlock_with_keychain(&Keychain(true), now)
        });
        if cancelled() {
            return None;
        }
        let db = if state == Some(KeyStateKind::Unlocked) {
            *mode.lock().unwrap() = "encrypted".into();
            persistent?
        } else {
            limits.items = limits.items.min(64);
            limits.bytes = limits.bytes.min(32 * 1024 * 1024);
            let mut ram = Store::memory().ok()?;
            if ram.unlock_with_keychain(&Keychain(false), now) != KeyStateKind::Unlocked {
                return None;
            }
            *mode.lock().unwrap() =
                format!("memory only ({:?})", state.unwrap_or(KeyStateKind::IoError));
            ram
        };
        if cancelled() {
            return None;
        }
        db.prune(now, limits).ok()?;
        Some(Self {
            epoch: p.epoch,
            revision: p.revision,
            db,
            limits,
            copy_default,
            recognize_types,
            sequence: Arc::default(),
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.db.lock_and_zeroize(KeyStateKind::Locked);
        let _ = self.db.checkpoint_truncate();
    }
}

type Task = Box<dyn FnOnce(&mut Option<Session>) + Send>;
#[derive(Clone)]
pub(super) struct History {
    queue: Arc<Queue>,
    mutation_replies: SyncSender<std::sync::mpsc::Receiver<Update>>,
    sender: BrainSender,
    policy: Arc<Mutex<Option<Policy>>>,
    mode: Arc<Mutex<String>>,
    backend: Arc<Mutex<&'static str>>,
}

impl History {
    pub(super) fn lock(&self) {
        *self.policy.lock().unwrap() = None;
        self.sender.sensitive.reset(None);
        self.queue.replace(Box::new(|s| *s = None));
    }
    pub(super) fn purge_barrier(&self, done: SyncSender<()>) {
        self.queue.replace(Box::new(move |s| {
            *s = None;
            let _ = done.try_send(());
        }));
    }
    pub(super) fn new(sender: BrainSender) -> Self {
        // Reserve a one-shot reply *before* admitting a mutation. Only this
        // relay may wait on the Brain; the key-owning worker can always purge.
        // Waiting updates carry revocable tickets, never raw private rows.
        let (mutation_replies, reservations) = sync_channel::<std::sync::mpsc::Receiver<Update>>(1);
        let brain = sender.tx.clone();
        std::thread::spawn(move || {
            for reservation in reservations {
                if let Ok(update) = reservation.recv()
                    && brain.send(update).is_err()
                {
                    break;
                }
            }
        });
        let queue = Arc::new(Queue::default());
        let rx = Arc::downgrade(&queue);
        let epoch = sender.epoch.clone();
        let policy = Arc::new(Mutex::new(None::<Policy>));
        let latest = policy.clone();
        std::thread::spawn(move || {
            let mut session = None::<Session>;
            let mut last = Instant::now();
            while let Some(queue) = rx.upgrade() {
                let task = queue.next();
                if session.as_ref().is_some_and(|s| {
                    s.epoch != epoch.load(Ordering::Acquire)
                        || latest
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_none_or(|p| p.revision != s.revision)
                }) {
                    session = None;
                }
                if let Some(run) = task {
                    run(&mut session);
                }
                if last.elapsed() > Duration::from_secs(60) {
                    if let Some(s) = &session
                        && s.epoch == epoch.load(Ordering::Acquire)
                        && latest
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|p| p.revision == s.revision)
                    {
                        let _ = s.db.prune(wall(), s.limits);
                    }
                    last = Instant::now();
                }
            }
        });
        Self {
            queue,
            mutation_replies,
            sender,
            policy,
            mode: Arc::default(),
            backend: Arc::new(Mutex::new("not connected")),
        }
    }
}

impl Watch for History {
    fn status(&self, status: &'static str) {
        *self.backend.lock().unwrap() = status;
    }
    fn policy(&self) -> Option<Policy> {
        self.policy.lock().unwrap().clone().filter(|p| {
            p.epoch == self.sender.epoch() && self.sender.monitored.load(Ordering::Acquire)
        })
    }
    fn submit(&self, p: &Policy, source: Option<String>, text: Zeroizing<String>) {
        let (epoch, revision) = (p.epoch, p.revision);
        let bytes = text.capacity() + source.as_ref().map_or(0, String::capacity);
        let Some(data) =
            self.sender
                .sensitive
                .keep(epoch, revision, (text, Zeroizing::new(source)), bytes)
        else {
            return;
        };
        let _ = self.sender.tx.try_send(Box::new(move |brain| {
            if brain.sender.epoch() == epoch
                && brain.state.lock_epoch() == epoch
                && brain.workers.revision.load(Ordering::Acquire) == revision
            {
                let Some((mut text, mut source)) = data.take() else {
                    return;
                };
                brain.capture_history(ClipboardCapture {
                    text: std::mem::take(&mut *text),
                    source_app_id: source.take(),
                    sensitivity: ClipboardSensitivity::Normal,
                    echo_nonce: None,
                });
            }
        }));
    }
}

enum Reply {
    List(Vec<PrivateRow>),
    Copy(Zeroizing<String>),
    Paste(Zeroizing<String>),
    Next(Zeroizing<String>, Arc<AtomicUsize>),
    Reset,
    Empty,
}

pub(crate) fn clipboard_kind_from_filter(filter: Option<&str>) -> Option<ClipboardItemKind> {
    match filter.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("text") => Some(ClipboardItemKind::Text),
        Some("image" | "images") => Some(ClipboardItemKind::Image),
        Some("link" | "links") => Some(ClipboardItemKind::Link),
        Some("color" | "colors") => Some(ClipboardItemKind::Color),
        Some("file" | "files") => Some(ClipboardItemKind::File),
        _ => None,
    }
}

/// Decodes raw PNG bytes from a decrypted clipboard item.
/// Handles both the full `\0PNG W×H\n<thumb>\n[OCR:...]\n<base64>` envelope produced by
/// `cast-platform` and direct `\0PNG <base64>` payloads.
fn decode_clipboard_png(raw: &str) -> Option<Zeroizing<Vec<u8>>> {
    if let Some(bytes) = cast_platform::clipboard::png_bytes(raw) {
        return Some(bytes);
    }
    let rest = raw.strip_prefix("\0PNG ")?;
    let candidate = rest
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())?
        .trim();
    let decoded = BASE64_STANDARD.decode(candidate).ok()?;
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if decoded.len() >= PNG_MAGIC.len() && &decoded[..PNG_MAGIC.len()] == PNG_MAGIC {
        Some(Zeroizing::new(decoded))
    } else {
        None
    }
}

fn action(
    s: &mut Session,
    key: &StableCommandKey,
    action: &str,
    filter_kind: Option<ClipboardItemKind>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Reply, StorageError> {
    if cancelled() {
        return Err(StorageError::Cancelled);
    }
    s.db.prune(wall(), s.limits)?;
    if action == "reset-sequence" {
        s.sequence = Arc::default();
        return Ok(Reply::Reset);
    }
    if action == "paste-next" {
        let offset = s.sequence.load(Ordering::Acquire);
        return Ok(match s.db.clipboard_at_offset(offset)? {
            Some(text) => Reply::Next(text, s.sequence.clone()),
            None => Reply::Empty,
        });
    }
    if action != "open" && !action.starts_with("filter:") {
        let id = u128::from_str_radix(key.command_id().unwrap_or(""), 16)
            .map_err(|_| StorageError::Crypto)?
            .to_be_bytes();
        if cancelled() {
            return Err(StorageError::Cancelled);
        }
        match action {
            "paste" | "plain" | "copy" | "preview" | "ocr" => {
                let text =
                    s.db.decrypt_clipboard_item(&id)?
                        .ok_or(StorageError::Crypto)?;
                return Ok(if matches!(action, "paste" | "plain") {
                    Reply::Paste(text)
                } else {
                    Reply::Copy(text)
                });
            }
            "copy-host" | "copy-filename" | "copy-hex" | "copy-trimmed" if s.recognize_types => {
                let text =
                    s.db.decrypt_clipboard_item(&id)?
                        .ok_or(StorageError::Crypto)?;
                let value = contextual_copy(action, &text).ok_or(StorageError::Crypto)?;
                return Ok(Reply::Copy(Zeroizing::new(value)));
            }
            "pin" | "unpin" => {
                if !s.db.pin(&id, action == "pin", s.limits)? {
                    return Err(StorageError::Quota);
                }
            }
            "delete" => s.db.delete_clipboard_item(&id)?,
            "clear" => s.db.clear_clipboard(false)?,
            _ => return Err(StorageError::Crypto),
        }
        if matches!(action, "delete" | "clear") {
            s.sequence = Arc::default();
        }
    }
    let today = jiff::Zoned::now().date();
    let rows =
        s.db.list_previews_by_kind_until(filter_kind, s.limits.items, cancelled)?
            .into_iter()
            .map(|mut r| {
                if cancelled() {
                    return Err(StorageError::Cancelled);
                }
                let item = history_row(
                    r.item_uid,
                    &r.preview,
                    r.source_app_id.as_deref(),
                    r.created_epoch_secs,
                    r.pinned,
                    s.copy_default,
                    s.recognize_types,
                );
                let group = if r.pinned {
                    "Pinned".to_owned()
                } else if let Ok(ts) = jiff::Timestamp::from_second(r.created_epoch_secs) {
                    let date = ts.to_zoned(jiff::tz::TimeZone::system()).date();
                    if date == today {
                        "Today".to_owned()
                    } else if date.tomorrow().ok() == Some(today) {
                        "Yesterday".to_owned()
                    } else {
                        date.to_string()
                    }
                } else {
                    "Earlier".to_owned()
                };
                Ok(PrivateRow {
                    group: Some(group),
                    image_request: None,
                    image_detail: None,
                    image_bytes: r.image_bytes,
                    item,
                    preview: std::mem::take(&mut r.preview),
                    characters: r.characters,
                    words: r.words,
                    pinned: r.pinned,
                    checked: None,
                })
            })
            .collect::<Result<Vec<_>, StorageError>>()?;
    Ok(Reply::List(rows))
}

impl BrainHost {
    pub(crate) fn sync_clipboard_image(&mut self) {
        let Some((uid, token)) = self.state.request_clipboard_image() else {
            return;
        };
        let Some(policy) = self.workers.history.policy() else {
            return;
        };
        let sender = self.sender.clone();
        self.workers.history.queue.preview(Box::new(move |session| {
            if token.strong_count() == 0 {
                return;
            }
            let Some(session) = session else { return };
            let Ok(Some(raw)) = session.db.decrypt_clipboard_item(&uid) else {
                return;
            };
            if token.strong_count() == 0 {
                return;
            }
            let Some(detail) = cast_platform::clipboard::image_detail(&raw) else {
                return;
            };
            let bytes = detail.0.capacity();
            let Some(held) = sender
                .sensitive
                .keep(policy.epoch, policy.revision, detail, bytes)
            else {
                return;
            };
            let _ = sender.tx.try_send(Box::new(move |brain| {
                if token.strong_count() > 0
                    && let Some(detail) = held.take()
                {
                    brain.state.apply_clipboard_image(token, detail);
                    brain.publish_snapshot();
                }
            }));
        }));
    }

    // Public IPC must not be able to read history into the system clipboard,
    // including through command-action bindings or chord aliases.
    pub(crate) fn private_history_command(&self, input: &str) -> bool {
        let Ok(key) = crate::hotkeys::resolve(self.state.config(), input) else {
            return false;
        };
        matches!(
            key.as_str().split('#').next(),
            Some("builtin.clipboard:paste-next" | "builtin.clipboard:reset-sequence")
        ) || AeroCastConfig::context_hotkey(key.as_str()).is_some_and(|(_, action)| {
            matches!(action, "paste-next" | "reset-sequence")
                || self.state.private_owner().is_some()
        })
    }

    /// History never hands plaintext to the unacknowledged GPUI fallback.
    pub(super) fn write_history(
        &mut self,
        text: Zeroizing<String>,
        paste: bool,
        ticket: cast_core::QueryTicket,
    ) {
        self.write_history_step(text, paste, ticket, None);
    }

    fn write_history_step(
        &mut self,
        text: Zeroizing<String>,
        paste: bool,
        ticket: cast_core::QueryTicket,
        sequence: Option<Arc<AtomicUsize>>,
    ) {
        let mut nonce = [0; 16];
        if getrandom::fill(&mut nonce).is_err() {
            self.state
                .show_toast(ToastStyle::Failure, "Clipboard unavailable", None);
            return;
        }
        let Some(p) = self.workers.history.policy() else {
            return;
        };
        self.state
            .arm_paste_echo(nonce, &text, self.now_monotonic());
        let bytes = text.capacity();
        let Some(held) = self.sender.sensitive.keep(p.epoch, p.revision, text, bytes) else {
            self.state
                .show_toast(ToastStyle::Warning, "Clipboard buffer full", None);
            return;
        };
        let backend = self.backend.clone();
        let sender = self.sender.clone();
        let origin = paste.then(|| self.state.paste_origin()).flatten();
        let cancelled = self.action_cancellation(true);
        let job = Box::new(move || {
            if cancelled() {
                return;
            }
            let Some(text) = held.take() else { return };
            if cancelled() {
                return;
            }
            let result = match origin {
                Some(app) => backend
                    .paste_to_origin_app(&app, &text, nonce)
                    .map(|outcome| matches!(outcome, cast_platform::PasteOutcome::Pasted)),
                None => backend.write_clipboard(&text, false, nonce).map(|_| false),
            };
            drop(text);
            if result.is_ok()
                && let Some(sequence) = sequence
            {
                sequence.fetch_add(1, Ordering::Release);
            }
            if cancelled() {
                if result.is_ok() {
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
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled() || !brain.state.same_frame(ticket) {
                    if !brain.state.is_locked() && result.is_ok() {
                        brain
                            .state
                            .clear_saved_state_for_session(ticket.session_id());
                    }
                    return;
                }
                match result {
                    Ok(pasted) => {
                        brain.state.show_hud(if pasted {
                            "Pasted"
                        } else if paste {
                            "Copied — press Cmd+V / Ctrl+V"
                        } else {
                            "Copied"
                        });
                        if brain.state.current_ticket() == Some(ticket) {
                            brain.state.hide_after_action(brain.now_monotonic());
                        }
                    }
                    Err(_) => {
                        brain
                            .state
                            .show_toast(ToastStyle::Failure, "Clipboard write failed", None)
                    }
                }
                brain.publish_snapshot();
            }));
        });
        if self.workers.clipboard.try_send(job).is_err() {
            self.state
                .show_toast(ToastStyle::Warning, "Clipboard busy", None);
        }
    }
    pub(crate) fn history_status(&self) -> serde_json::Value {
        let h = &self.workers.history;
        let capture = if !self.state.config().clipboard.enabled {
            "disabled; set clipboard.enabled = true to opt in"
        } else if !self.sender.monitored.load(Ordering::Acquire) {
            "disabled: sleep monitoring unavailable or suspended"
        } else if h.policy().is_none() {
            "disabled or locked"
        } else {
            *h.backend.lock().unwrap()
        };
        serde_json::json!({
            "capture":capture,
            "storage":if h.policy().is_none(){"disabled or locked".into()}else{h.mode.lock().unwrap().clone()},
            "allow_unknown_source":self.state.config().clipboard.allow_unknown_source,
            "sleep_monitor_ready":self.sender.monitored.load(Ordering::Acquire)
        })
    }
    pub(crate) fn start_history(&mut self) {
        let backend = self.backend.clone();
        let watch = self.workers.history.clone();
        self.init_history();
        std::thread::spawn(move || backend.watch_clipboard(&watch));
    }
    pub(crate) fn init_history(&mut self) {
        let h = &self.workers.history;
        h.lock();
        let cfg = &self.state.config().clipboard;
        if !cfg.enabled
            || self.state.is_locked()
            || self.sender.epoch() != self.state.lock_epoch()
            || !self.plugins.contains_key(&PluginId::new(ID))
            || !self.sender.monitored.load(Ordering::Acquire)
        {
            return;
        }
        let mut key = Zeroizing::new([0; 32]);
        if getrandom::fill(&mut *key).is_err() {
            return;
        }
        let p = Policy {
            auto_ocr: cfg.auto_ocr,
            epoch: self.state.lock_epoch(),
            revision: self.workers.revision.load(Ordering::Acquire),
            cap: cfg.max_item_mb * 1024 * 1024,
            unknown: cfg.allow_unknown_source,
            excluded: cfg.excluded_apps.clone(),
        };
        let limits = ClipboardLimits {
            items: cfg.max_items,
            bytes: cfg.max_total_mb * 1024 * 1024,
            ttl: i64::from(cfg.retention_days) * 86400,
        };
        let copy_default = cfg.default_action == "copy";
        let recognize_types = cfg.recognize_types;
        self.state.reset_clipboard_session(key);
        let mode = h.mode.clone();
        *mode.lock().unwrap() = "initializing".into();
        let store = self.store.clone();
        let cancelled = self.cancellation();
        let policy = p.clone();
        self.sender.sensitive.reset(Some((p.epoch, p.revision)));
        *h.policy.lock().unwrap() = Some(p);
        h.queue.replace(Box::new(move |s| {
            if cancelled() {
                return;
            }
            *s = None;
            let disk = store.lock().unwrap().is_some();
            if cancelled() {
                return;
            }
            let db = Session::open(
                &policy,
                limits,
                copy_default,
                recognize_types,
                disk,
                &mode,
                &cancelled,
            );
            if !cancelled() {
                *s = db;
            }
        }));
    }
    pub(super) fn capture_history(&mut self, mut capture: ClipboardCapture) {
        if self.workers.history.policy().is_none()
            || self
                .state
                .accept_capture(&capture, self.now_monotonic())
                .is_none()
        {
            capture.text.zeroize();
            capture.source_app_id.zeroize();
            return;
        }
        let text = Zeroizing::new(capture.text);
        let source = Zeroizing::new(capture.source_app_id);
        let cancelled = self.cancellation();
        let bytes = text.capacity() + source.as_ref().map_or(0, String::capacity);
        let Some(data) = self.sender.sensitive.keep(
            self.state.lock_epoch(),
            self.workers.revision.load(Ordering::Acquire),
            (text, source),
            bytes,
        ) else {
            return;
        };
        self.workers.history.queue.push(Box::new(move |session| {
            if !cancelled()
                && let Some(s) = session
                && let Some((text, source)) = data.take()
            {
                if s.db
                    .capture_until(&text, source.as_deref(), wall(), s.limits, &cancelled)
                    .is_ok()
                {
                    // Retire the cursor so an older in-flight write cannot advance it.
                    s.sequence = Arc::default();
                }
            }
        }));
    }
    pub(super) fn history_action(&mut self, key: StableCommandKey, op: String) {
        let Some(policy) = self.workers.history.policy() else {
            self.state.show_toast(
                ToastStyle::Warning,
                "Clipboard unavailable: check sleep monitoring",
                None,
            );
            return;
        };
        let sequence = matches!(op.as_str(), "paste-next" | "reset-sequence");
        if sequence && key != StableCommandKey::new(ID, &op) {
            return;
        }
        if !sequence && op != "open" && self.state.private_owner() != Some(PluginId::new(ID)) {
            return;
        }
        // Publish the filter immediately, then fill this exact frame even if
        // the user typed before the encrypted history finished loading.
        let opening = op == "open";
        if opening && self.state.private_owner() != Some(PluginId::new(ID)) {
            self.state.show_private_list(PluginId::new(ID), vec![]);
        }
        let Some(ticket) = self.state.current_ticket() else {
            return;
        };
        let mutation = matches!(op.as_str(), "delete" | "clear" | "pin" | "unpin");
        let reserved = if mutation {
            let (reply, receive) = sync_channel(1);
            if self
                .workers
                .history
                .mutation_replies
                .try_send(receive)
                .is_err()
            {
                self.state
                    .show_toast(ToastStyle::Warning, "Clipboard busy", None);
                return;
            }
            Some(reply)
        } else {
            None
        };
        let sender = self.sender.clone();
        // Committed mutations must reconcile even after a subsequent edit.
        let cancelled = self.action_cancellation(!mutation && !opening);
        let mode = self.workers.history.mode.clone();
        let filter_kind = op
            .strip_prefix("filter:")
            .and_then(|f| clipboard_kind_from_filter(Some(f)));
        if !self.workers.history.queue.push(Box::new(move |session| {
            if cancelled() {
                return;
            }
            let reply = session
                .as_mut()
                .ok_or(StorageError::NotUnlocked(KeyStateKind::Locked))
                .and_then(|s| action(s, &key, &op, filter_kind, &cancelled));
            if cancelled() {
                return;
            }
            let bytes = match &reply {
                Ok(Reply::List(rows)) => rows
                    .iter()
                    .map(|r| {
                        r.preview.capacity()
                            + r.item.title.capacity()
                            + r.item.subtitle.as_ref().map_or(0, String::capacity)
                    })
                    .sum(),
                Ok(Reply::Copy(text) | Reply::Paste(text) | Reply::Next(text, _)) => {
                    text.capacity()
                }
                Ok(Reply::Reset | Reply::Empty) => 0,
                Err(_) => 0,
            };
            let result = sender
                .sensitive
                .keep(policy.epoch, policy.revision, reply, bytes);
            let update: Update = Box::new(move |brain| {
                if cancelled()
                    || (!mutation
                        && !opening
                        && (brain.script_modal() || brain.state.current_ticket() != Some(ticket)))
                {
                    return;
                }
                let reply = result
                    .and_then(|held| held.take())
                    .unwrap_or(Err(StorageError::Cancelled));
                // A post-commit read or buffer reservation can also fail. In
                // that case retire the old rows instead of displaying a lie.
                if matches!(op.as_str(), "delete" | "clear")
                    && reply.is_err()
                    && !brain
                        .state
                        .reconcile_private_list(ticket, &PluginId::new(ID), vec![])
                {
                    return;
                }
                match reply {
                    Ok(Reply::List(mut rows)) => {
                        if let Some(origin) = brain.state.paste_origin() {
                            let name = cast_core::sanitize_bidi_and_controls(origin.name.trim());
                            if !name.is_empty() {
                                let title = format!(
                                    "Paste to {}",
                                    name.chars().take(32).collect::<String>()
                                );
                                for row in &mut rows {
                                    if let Some(action) =
                                        row.item.actions.iter_mut().find(|a| a.id.0 == "paste")
                                    {
                                        action.title.clone_from(&title);
                                    }
                                }
                            }
                        }
                        if mutation || opening {
                            if !brain
                                .state
                                .reconcile_private_list(ticket, &PluginId::new(ID), rows)
                            {
                                return;
                            }
                        } else {
                            brain.state.show_private_list(PluginId::new(ID), rows);
                        }
                        if mode.lock().unwrap().starts_with("memory") {
                            brain.state.show_toast(
                                ToastStyle::Warning,
                                "Memory only · cleared on lock",
                                None,
                            );
                        }
                    }
                    Ok(Reply::Next(text, cursor)) => {
                        brain.write_history_step(text, true, ticket, Some(cursor));
                    }
                    Ok(Reply::Reset) => {
                        brain.state.show_hud("Clipboard sequence reset");
                        brain.state.hide(false, brain.now_monotonic());
                    }
                    Ok(Reply::Empty) => {
                        brain.state.show_toast(
                            ToastStyle::Warning,
                            "Clipboard history is empty",
                            None,
                        );
                    }
                    Ok(Reply::Copy(mut text)) if op == "preview" => {
                        brain.state.push_detail(
                            PluginId::new(ID),
                            "Clipboard Text".into(),
                            std::mem::take(&mut *text),
                            vec![],
                        );
                    }
                    Ok(Reply::Copy(text)) if op == "ocr" => {
                        brain.ocr_history_item(text, ticket);
                        return;
                    }
                    Ok(Reply::Copy(text)) => brain.write_history(text, false, ticket),
                    Ok(Reply::Paste(text)) => brain.write_history(text, true, ticket),
                    Err(StorageError::Quota) => brain.state.show_toast(
                        ToastStyle::Warning,
                        "Pinned clipboard quota reached",
                        None,
                    ),
                    Err(_) => brain.state.show_toast(
                        ToastStyle::Failure,
                        "Clipboard item unavailable",
                        None,
                    ),
                }
                brain.publish_snapshot();
            });
            if let Some(reply) = reserved {
                // Single producer, exactly one message, one reserved slot.
                let _ = reply.try_send(update);
            } else {
                let _ = sender.tx.try_send(update);
            }
        })) {
            self.state
                .show_toast(ToastStyle::Warning, "Clipboard busy", None);
        }
    }

    fn ocr_history_item(&mut self, raw: Zeroizing<String>, ticket: cast_core::QueryTicket) {
        let png = decode_clipboard_png(&raw);
        drop(raw);
        let Some(png_bytes) = png else {
            self.state.show_toast(
                ToastStyle::Failure,
                "Clipboard item is not a PNG image",
                None,
            );
            self.publish_snapshot();
            return;
        };
        let backend = self.backend.clone();
        let sender = self.sender.clone();
        let cancelled = self.action_cancellation(true);
        Self::schedule(&mut self.state, &self.workers.actions, move || {
            if cancelled() || backend.is_session_locked() {
                return;
            }
            let result = cast_plugins_builtin::screenshots::ocr_png_bytes(
                backend.as_ref(),
                &png_bytes,
                &cancelled,
            );
            drop(png_bytes);
            if cancelled() {
                return;
            }
            let _ = sender.tx.send(Box::new(move |brain| {
                if cancelled() || !brain.state.same_frame(ticket) {
                    return;
                }
                match result {
                    Ok(text) if !text.trim().is_empty() => {
                        brain.clipboard(text, false, None);
                        brain.state.show_hud("Recognized text copied");
                        brain.state.mark_action_completed();
                        brain.history_action(StableCommandKey::new(ID, "history"), "open".into());
                    }
                    Ok(_) => {
                        brain.state.show_toast(
                            ToastStyle::Failure,
                            "No text recognized in image",
                            None,
                        );
                    }
                    Err(msg) => {
                        brain.state.show_toast(ToastStyle::Failure, msg, None);
                    }
                }
                brain.publish_snapshot();
            }));
        });
    }
}

#[test]
fn history_transforms_copy_full_items_without_pasting_or_changing_originals() {
    let policy = Policy {
        auto_ocr: false,
        epoch: 0,
        revision: 0,
        cap: 1024 * 1024,
        unknown: true,
        excluded: vec![],
    };
    let limits = ClipboardLimits {
        items: 16,
        bytes: policy.cap,
        ttl: 3600,
    };
    let mut session = Session::open(
        &policy,
        limits,
        false,
        true,
        false,
        &Mutex::new(String::new()),
        &|| false,
    )
    .unwrap();
    let long_path = format!("/{}report.txt", "folder/".repeat(2048));
    for (original, op, expected) in [
        (
            "https://example.org/private?x=1",
            "copy-host",
            "example.org",
        ),
        (long_path.as_str(), "copy-filename", "report.txt"),
        ("#a3c8", "copy-hex", "#AA33CC88"),
        ("  first\nsecond  ", "copy-trimmed", "first\nsecond"),
    ] {
        let uid = session.db.capture(original, None, wall(), limits).unwrap();
        let key = StableCommandKey::new(ID, &format!("{:032x}", u128::from_be_bytes(uid)));
        let Reply::List(rows) = action(&mut session, &key, "open", None, &|| false).unwrap() else {
            panic!("missing clipboard list")
        };
        let row = rows.iter().find(|r| r.item.stable_key == key).unwrap();
        assert!(row.item.actions.iter().any(|a| a.id.0 == op));
        let run = |s: &mut Session, op: &str| action(s, &key, op, None, &|| false);
        assert!(matches!(run(&mut session, op), Ok(Reply::Copy(text)) if *text == expected));
        assert!(matches!(run(&mut session, "copy"), Ok(Reply::Copy(text)) if *text == original));
        assert!(matches!(run(&mut session, "plain"), Ok(Reply::Paste(text)) if *text == original));
        assert!(matches!(
            action(&mut session, &key, op, None, &|| true),
            Err(StorageError::Cancelled)
        ));
        session.recognize_types = false;
        assert!(run(&mut session, op).is_err());
        session.recognize_types = true;
    }
    let misleading = format!("https://example.org/{}\nsecond line", "x".repeat(16384));
    let uid = session
        .db
        .capture(&misleading, None, wall(), limits)
        .unwrap();
    let key = StableCommandKey::new(ID, &format!("{:032x}", u128::from_be_bytes(uid)));
    assert!(action(&mut session, &key, "copy-host", None, &|| false).is_err());
}

#[test]
fn clipboard_filter_and_png_decoder_handle_envelopes_and_types() {
    let filter_opts = cast_plugins_builtin::clipboard::filter_options();
    assert_eq!(filter_opts.selected, "all");
    assert_eq!(clipboard_kind_from_filter(Some("all")), None);
    assert_eq!(
        clipboard_kind_from_filter(Some("text")),
        Some(ClipboardItemKind::Text)
    );
    assert_eq!(
        clipboard_kind_from_filter(Some("image")),
        Some(ClipboardItemKind::Image)
    );
    assert_eq!(
        clipboard_kind_from_filter(Some("link")),
        Some(ClipboardItemKind::Link)
    );
    assert_eq!(
        clipboard_kind_from_filter(Some("color")),
        Some(ClipboardItemKind::Color)
    );
    assert_eq!(
        clipboard_kind_from_filter(Some("file")),
        Some(ClipboardItemKind::File)
    );

    let fake_png = b"\x89PNG\r\n\x1a\nhello";
    let b64 = BASE64_STANDARD.encode(fake_png);
    let envelope = format!("\0PNG 2×2\nJ:2:2:AAAA\n{b64}");
    assert_eq!(
        decode_clipboard_png(&envelope)
            .as_deref()
            .map(Vec::as_slice),
        Some(fake_png.as_slice())
    );
    let direct = format!("\0PNG {b64}");
    assert_eq!(
        decode_clipboard_png(&direct).as_deref().map(Vec::as_slice),
        Some(fake_png.as_slice())
    );
    assert!(decode_clipboard_png("plain text").is_none());
}
#[cfg(test)]
mod reconciliation;

#[test]
fn saturation_purges_without_waiting_and_only_latest_init_runs() {
    let (sender, _) = BrainSender::channel(0);
    let history = History::new(sender.clone());
    let (entered, ready) = sync_channel(1);
    let (release, blocked) = sync_channel(1);
    assert!(history.queue.push(Box::new(move |_| {
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(3)).unwrap();
    })));
    ready.recv_timeout(Duration::from_secs(1)).unwrap();
    let pool = &sender.sensitive;
    pool.reset(Some((0, 0)));
    let held = pool
        .keep(0, 0, Zeroizing::new("secret".to_owned()), QUEUE_BYTES)
        .unwrap();
    assert!(pool.keep(0, 0, (), 1).is_none());
    for _ in 0..4 {
        assert!(
            history
                .queue
                .push(Box::new(|_| panic!("obsolete capture executed")))
        );
    }
    assert!(!history.queue.push(Box::new(|_| {})));
    history.lock();
    assert!(held.take().is_none());
    let (sent, got) = sync_channel(1);
    history
        .queue
        .replace(Box::new(|_| panic!("superseded unlock executed")));
    history
        .queue
        .replace(Box::new(move |_| sent.send("reload").unwrap()));
    release.send(()).unwrap();
    assert_eq!(got.recv_timeout(Duration::from_secs(1)).unwrap(), "reload");
}

#[test]
fn blocked_worker_recovers_after_lock_unlock_and_reload_with_a_full_queue() {
    let (sender, updates) = BrainSender::channel(0);
    sender.monitored.store(true, Ordering::Release);
    let backend: Arc<dyn PlatformBackend> = Arc::new(cast_platform::MockPlatformBackend::default());
    let (state, plugins) = index_catalog(
        AeroCastConfig::parse_for_profile("[clipboard]\nenabled=true", OsProfile::LinuxX11)
            .unwrap(),
        &backend,
        vec![],
        &HashMap::new(),
        CatalogLoad::Startup,
    )
    .unwrap();
    let mailbox = UiMailbox::new(state.snapshot(), |_| {});
    let store = Arc::new(Mutex::new(None));
    let mut brain = BrainHost {
        state,
        plugins,
        mailbox: mailbox.clone(),
        backend,
        boot_instant: Instant::now(),
        workers: Workers::new(&sender, store.clone()),
        store,
        sender: sender.clone(),
    };
    brain.init_history();
    let history = brain.workers.history.clone();
    let (entered, ready) = sync_channel(1);
    let (release, blocked) = sync_channel(1);
    assert!(history.queue.push(Box::new(move |session| {
        assert!(session.is_some());
        entered.send(()).unwrap();
        blocked.recv_timeout(Duration::from_secs(3)).unwrap();
    })));
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    let capture = |text: &str| ClipboardCapture {
        text: text.into(),
        source_app_id: None,
        sensitivity: ClipboardSensitivity::Normal,
        echo_nonce: None,
    };
    for i in 0..4 {
        brain.capture_history(capture(&format!("stale-{i}")));
    }
    assert!(!history.queue.push(Box::new(|_| {})));
    let old = sender
        .sensitive
        .keep(0, 0, Zeroizing::new("queued".to_owned()), 6)
        .unwrap();
    let next = |brain: &mut BrainHost| updates.recv_timeout(Duration::from_secs(1)).unwrap()(brain);
    sender.session_event(true, &mailbox);
    assert!(
        old.take().is_none(),
        "purge must not wait on the brain or worker"
    );
    next(&mut brain);
    sender.session_event(false, &mailbox);
    next(&mut brain);
    brain.workers.invalidate();
    brain.init_history();
    let expected = history.policy().unwrap();
    assert_eq!(expected.epoch, 2);
    brain.capture_history(capture("after"));
    let (sent, got) = sync_channel(1);
    assert!(history.queue.push(Box::new(move |session| {
        let s = session.as_ref().unwrap();
        let rows = s.db.list_clipboard_previews(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].preview.as_str(), "after");
        sent.send((s.epoch, s.revision)).unwrap();
    })));
    release.send(()).unwrap();
    assert_eq!(
        got.recv_timeout(Duration::from_secs(2)).unwrap(),
        (expected.epoch, expected.revision)
    );
}
