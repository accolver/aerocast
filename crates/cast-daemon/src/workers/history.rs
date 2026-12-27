//! Clipboard has a separate serial connection: a keychain prompt cannot block
//! frecency, config reload, session transitions, or the launcher input thread.
use super::*;
use cast_core::PrivateRow;
use cast_platform::{
    ClipboardCapture, ClipboardSensitivity, KeychainBackend, KeychainError,
    clipboard::{Policy, Watch},
};
use cast_plugins_builtin::clipboard::{ID, row};
use cast_protocol::StableCommandKey;
use cast_storage::{ClipboardLimits, KeyStateKind, StorageError};
use std::time::Duration;
use zeroize::Zeroize;

struct Keychain(bool);
impl KeychainBackend for Keychain {
    fn get_master_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, KeychainError> {
        if !self.0 {
            return Ok(None);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            match entry()?.get_secret() {
                Ok(key) => {
                    let key = Zeroizing::new(key);
                    let mut out = Zeroizing::new([0; 32]);
                    if key.len() != 32 {
                        return Err(KeychainError::AccessDenied);
                    }
                    out.copy_from_slice(&key);
                    Ok(Some(out))
                }
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(keyring::Error::NoStorageAccess(_)) => Err(KeychainError::AccessDenied),
                Err(_) => Err(KeychainError::Unavailable),
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Err(KeychainError::Unavailable)
    }
    fn store_master_key(&self, key: &Zeroizing<[u8; 32]>) -> Result<(), KeychainError> {
        if !self.0 {
            return Ok(());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            entry()?
                .set_secret(&key[..])
                .map_err(|_| KeychainError::AccessDenied)?;
            if self.get_master_key()?.as_ref() == Some(key) {
                return Ok(());
            }
        }
        Err(KeychainError::AccessDenied)
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn entry() -> Result<keyring::Entry, KeychainError> {
    keyring::Entry::new("io.aerocast.master.v1", "store").map_err(|_| KeychainError::Unavailable)
}

struct Session {
    epoch: u64,
    revision: u64,
    db: Store,
    limits: ClipboardLimits,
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
        disk: bool,
        mode: &Mutex<String>,
    ) -> Option<Self> {
        let now = wall();
        let mut persistent = disk.then(|| Store::open(&store_path()).ok()).flatten();
        let state = persistent
            .as_mut()
            .map(|db| db.unlock_with_keychain(&Keychain(true), now));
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
        db.prune(now, limits).ok()?;
        Some(Self {
            epoch: p.epoch,
            revision: p.revision,
            db,
            limits,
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
    tx: SyncSender<Task>,
    sender: BrainSender,
    policy: Arc<Mutex<Option<Policy>>>,
    mode: Arc<Mutex<String>>,
    backend: Arc<Mutex<&'static str>>,
}

impl History {
    pub(super) fn lock(&self) {
        *self.policy.lock().unwrap() = None;
        let _ = self.tx.try_send(Box::new(|s| *s = None));
    }
    pub(super) fn new(sender: BrainSender) -> Self {
        let (tx, rx) = sync_channel::<Task>(4);
        let epoch = sender.epoch.clone();
        let policy = Arc::new(Mutex::new(None::<Policy>));
        let latest = policy.clone();
        std::thread::spawn(move || {
            let mut session = None::<Session>;
            let mut last = Instant::now();
            loop {
                let task = rx.recv_timeout(Duration::from_millis(50));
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
                match task {
                    Ok(run) => run(&mut session),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => {}
                }
                if last.elapsed() > Duration::from_secs(60) {
                    if let Some(s) = &session {
                        let _ = s.db.prune(wall(), s.limits);
                    }
                    last = Instant::now();
                }
            }
        });
        Self {
            tx,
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
        self.policy
            .lock()
            .unwrap()
            .clone()
            .filter(|p| p.epoch == self.sender.epoch())
    }
    fn submit(&self, p: &Policy, source: Option<String>, mut text: Zeroizing<String>) {
        let (epoch, revision) = (p.epoch, p.revision);
        let _ = self.sender.tx.try_send(Box::new(move |brain| {
            if brain.sender.epoch() == epoch
                && brain.state.lock_epoch() == epoch
                && brain.workers.revision.load(Ordering::Acquire) == revision
            {
                brain.capture_history(ClipboardCapture {
                    text: std::mem::take(&mut *text),
                    source_app_id: source,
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
}
fn action(s: &Session, key: &StableCommandKey, action: &str) -> Result<Reply, StorageError> {
    s.db.prune(wall(), s.limits)?;
    if action != "open" {
        let id = u128::from_str_radix(key.command_id().unwrap_or(""), 16)
            .map_err(|_| StorageError::Crypto)?
            .to_be_bytes();
        match action {
            "paste" | "plain" | "copy" | "preview" => {
                return Ok(Reply::Copy(
                    s.db.decrypt_clipboard_item(&id)?
                        .ok_or(StorageError::Crypto)?,
                ));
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
    }
    let rows =
        s.db.list_clipboard_previews(s.limits.items)?
            .into_iter()
            .map(|mut r| {
                let item = row(
                    r.item_uid,
                    &r.preview,
                    r.source_app_id.as_deref(),
                    r.last_used_epoch_secs,
                    r.pinned,
                );
                PrivateRow {
                    item,
                    preview: std::mem::take(&mut r.preview),
                    characters: r.characters,
                    words: r.words,
                }
            })
            .collect();
    Ok(Reply::List(rows))
}

impl BrainHost {
    pub(crate) fn history_status(&self) -> serde_json::Value {
        let h = &self.workers.history;
        serde_json::json!({"capture":*h.backend.lock().unwrap(),"storage":if h.policy().is_none(){"disabled or locked".into()}else{h.mode.lock().unwrap().clone()},"allow_unknown_source":self.state.config().clipboard.allow_unknown_source})
    }
    pub(crate) fn start_history(&mut self) {
        let backend = self.backend.clone();
        let watch = self.workers.history.clone();
        self.init_history();
        std::thread::spawn(move || backend.watch_clipboard(&watch));
    }
    pub(crate) fn init_history(&mut self) {
        let h = &self.workers.history;
        *h.policy.lock().unwrap() = None;
        let cfg = &self.state.config().clipboard;
        if !cfg.enabled || self.state.is_locked() || !self.plugins.contains_key(&PluginId::new(ID))
        {
            return;
        }
        let mut key = Zeroizing::new([0; 32]);
        if getrandom::fill(&mut *key).is_err() {
            return;
        }
        let p = Policy {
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
        self.state.reset_clipboard_session(key);
        let mode = h.mode.clone();
        *mode.lock().unwrap() = "initializing".into();
        let store = self.store.clone();
        let cancelled = self.cancellation();
        let policy = p.clone();
        if h.tx
            .try_send(Box::new(move |s| {
                if cancelled() {
                    return;
                }
                *s = None;
                let disk = store.lock().unwrap().is_some();
                if cancelled() {
                    return;
                }
                let db = Session::open(&policy, limits, disk, &mode);
                if !cancelled() {
                    *s = db;
                }
            }))
            .is_ok()
        {
            *h.policy.lock().unwrap() = Some(p);
        }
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
        let _ = self.workers.history.tx.try_send(Box::new(move |session| {
            if !cancelled()
                && let Some(s) = session
            {
                let _ = s.db.capture(&text, source.as_deref(), wall(), s.limits);
            }
        }));
    }
    pub(super) fn history_action(&mut self, key: StableCommandKey, op: String) {
        let Some(ticket) = self.state.current_ticket() else {
            return;
        };
        if self.workers.history.policy().is_none()
            || (op != "open" && self.state.private_owner() != Some(PluginId::new(ID)))
        {
            return;
        }
        let sender = self.sender.clone();
        let cancelled = self.cancellation();
        let mode = self.workers.history.mode.clone();
        if self
            .workers
            .history
            .tx
            .try_send(Box::new(move |session| {
                if cancelled() {
                    return;
                }
                let reply = session
                    .as_ref()
                    .ok_or(StorageError::NotUnlocked(KeyStateKind::Locked))
                    .and_then(|s| action(s, &key, &op));
                if cancelled() {
                    return;
                }
                let _ = sender.tx.try_send(Box::new(move |brain| {
                    if cancelled() || brain.state.current_ticket() != Some(ticket) {
                        return;
                    }
                    match reply {
                        Ok(Reply::List(rows)) => {
                            brain.state.show_private_list(PluginId::new(ID), rows);
                            if mode.lock().unwrap().starts_with("memory") {
                                brain.state.show_toast(
                                    ToastStyle::Warning,
                                    "Memory only · cleared on lock",
                                    None,
                                );
                            }
                        }
                        Ok(Reply::Copy(mut text)) if op == "preview" => {
                            brain.state.push_detail(
                                PluginId::new(ID),
                                "Clipboard Text".into(),
                                std::mem::take(&mut *text),
                                vec![],
                            );
                        }
                        Ok(Reply::Copy(mut text)) => {
                            let origin = if op == "copy" {
                                None
                            } else {
                                brain.state.paste_origin()
                            };
                            let fallback = origin.is_none() && op != "copy";
                            brain.clipboard(std::mem::take(&mut *text), false, origin);
                            brain.state.show_hud(if fallback {
                                "Copied — press Cmd+V / Ctrl+V"
                            } else {
                                "Copied"
                            });
                            brain.state.hide(false, brain.now_monotonic());
                        }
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
                }));
            }))
            .is_err()
        {
            self.state
                .show_toast(ToastStyle::Warning, "Clipboard busy", None);
        }
    }
}
