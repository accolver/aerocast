//! Local-only forms, progress and visible-only timers. Script input is never a query.
use super::*;
use cast_core::QueryTicket;
use cast_plugins_builtin::scripts::{ID, metadata, run};
use cast_protocol::{
    FormField, FormFieldKind, FrameId, SessionId, StableCommandKey, UiSnapshot, ViewGen, ViewNode,
};
use cast_script::{Edit, ScriptMetadata, ScriptMode, SecretString};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[cfg(test)]
#[path = "scripts/tests.rs"]
mod tests;

type Payload = BTreeMap<String, String>;
struct Form {
    meta: ScriptMetadata,
    values: Vec<SecretString>,
    focus: usize,
    error: Option<&'static str>,
}

impl Form {
    fn new(meta: ScriptMetadata) -> Self {
        let values = meta
            .arguments
            .iter()
            .map(|arg| {
                SecretString::new(
                    arg.data
                        .first()
                        .filter(|_| !arg.optional)
                        .map(|c| c.value.clone())
                        .unwrap_or_default(),
                )
            })
            .collect();
        Self {
            meta,
            values,
            focus: 0,
            error: None,
        }
    }
    fn edit(&mut self, edit: Edit) {
        let len = self.values.len();
        let i = self.focus;
        let arg = &self.meta.arguments[i];
        let value = &mut self.values[i];
        self.error = None;
        match edit {
            Edit::Next => self.focus = (i + 1) % len,
            Edit::Previous => self.focus = (i + len - 1) % len,
            Edit::Insert(s) if arg.data.is_empty() => value.append(s.expose()),
            Edit::Backspace if arg.data.is_empty() => value.backspace(),
            Edit::Left | Edit::Right if !arg.data.is_empty() => {
                let count = arg.data.len() + usize::from(arg.optional);
                let pos = arg
                    .data
                    .iter()
                    .position(|c| c.value == value.expose())
                    .unwrap_or(count - 1);
                let next =
                    (pos + if matches!(edit, Edit::Right) {
                        1
                    } else {
                        count - 1
                    }) % count;
                *value = SecretString::new(
                    arg.data
                        .get(next)
                        .map(|c| c.value.clone())
                        .unwrap_or_default(),
                );
            }
            _ => {}
        }
    }
    fn view(&self, token: u64) -> ViewNode {
        let fields = self
            .meta
            .arguments
            .iter()
            .enumerate()
            .map(|(i, arg)| {
                let s = self.values[i].expose();
                let (kind, value) = match arg.arg_type.as_str() {
                    "password" => (FormFieldKind::Password, "•".repeat(s.chars().count())),
                    "dropdown" => (
                        FormFieldKind::Dropdown {
                            options: arg
                                .data
                                .iter()
                                .map(|c| (c.title.clone(), c.value.clone()))
                                .collect(),
                        },
                        arg.data
                            .iter()
                            .find(|c| c.value == s)
                            .map(|c| c.title.clone())
                            .unwrap_or_default(),
                    ),
                    _ => (FormFieldKind::Text, s.into()),
                };
                FormField {
                    id: i.to_string(),
                    kind,
                    value,
                    required: !arg.optional,
                    placeholder: arg.placeholder.clone(),
                    label: format!(
                        "{} {} · {} {} {}",
                        if i == self.focus { "▶" } else { " " },
                        arg.placeholder,
                        arg.arg_type,
                        if arg.optional { "(optional)" } else { "*" },
                        if arg.arg_type == "password" {
                            "Visible in OS process lists during execution"
                        } else {
                            ""
                        }
                    ),
                }
            })
            .collect();
        ViewNode::Form {
            frame_id: FrameId(token),
            view_gen: ViewGen(token),
            title: self.meta.title.clone(),
            submit_label: "Run".into(),
            fields,
            validation_errors: self
                .error
                .map(|e| (self.focus.to_string(), e.into()))
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Default)]
struct Refresh(BTreeMap<String, (u64, Option<u64>)>);
impl Refresh {
    fn add(&mut self, id: String, secs: u64) -> bool {
        if self.0.len() >= 10 {
            return false;
        }
        self.0
            .insert(id, (secs.max(10).saturating_mul(1000), Some(0)));
        true
    }
    fn due(&mut self, now: u64, visible: bool) -> Vec<String> {
        self.0
            .iter_mut()
            .filter_map(|(id, (_, next))| {
                if visible && next.is_some_and(|t| t <= now) {
                    *next = None;
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect()
    }
    fn finished(&mut self, id: &str, now: u64) {
        if let Some((interval, next)) = self.0.get_mut(id) {
            *next = Some(now.saturating_add(*interval));
        }
    }
}

struct Modal {
    ticket: QueryTicket,
    token: u64,
    key: StableCommandKey,
    payload: Payload,
    form: Option<Form>,
    stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Vec<u8>>>,
    shown: usize,
}
impl Drop for Modal {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(super) struct Scripts {
    modal: Option<Modal>,
    serial: u64,
    refresh: Refresh,
    auto: BTreeMap<String, Payload>,
    subtitles: HashMap<String, String>,
    pause: Arc<AtomicBool>,
    indexed: bool,
}

impl BrainSender {
    pub(crate) fn script_edit(&self, session: SessionId, token: u64, edit: Edit) {
        let epoch = self.epoch();
        let _ = self.tx.try_send(Box::new(move |brain| {
            if epoch != brain.sender.epoch()
                || brain.state.lock_epoch() != epoch
                || brain.state.snapshot().session_id != Some(session)
            {
                return;
            }
            let Some(m) = brain
                .workers
                .scripts
                .modal
                .as_mut()
                .filter(|m| m.token == token)
            else {
                return;
            };
            if matches!(edit, Edit::Cancel) {
                brain.close_script();
                brain.state.show_toast(ToastStyle::Info, "Cancelled", None);
            } else if let Some(form) = &mut m.form {
                if matches!(edit, Edit::Submit) {
                    match form.meta.argv(&form.values) {
                        Err(e) => form.error = Some(e),
                        Ok(_) => brain.start_script(),
                    }
                } else {
                    form.edit(edit);
                }
            }
            brain.publish_snapshot();
        }));
    }
}

fn subtitle(outcome: PluginActionOutcome) -> String {
    match outcome {
        PluginActionOutcome::Done {
            toast: Some(text), ..
        }
        | PluginActionOutcome::Error(text) => text,
        _ => "Done".into(),
    }
}

impl BrainHost {
    fn close_script(&mut self) {
        let now = self.now_monotonic().0;
        let scripts = &mut self.workers.scripts;
        if let Some(m) = scripts.modal.take() {
            scripts.refresh.finished(&m.key.0, now);
        }
    }
    pub(crate) fn reset_scripts(&mut self) {
        let old = &mut self.workers.scripts;
        old.pause.store(true, Ordering::Release);
        *old = Scripts {
            serial: old.serial,
            ..Default::default()
        };
    }
    pub(crate) fn script_modal(&self) -> bool {
        self.workers.scripts.modal.is_some()
    }
    pub(super) fn open_script(
        &mut self,
        key: StableCommandKey,
        payload: Payload,
        ticket: QueryTicket,
    ) {
        let Some(meta) = metadata(&payload) else {
            return;
        };
        let ready = meta.arguments.is_empty();
        let scripts = &mut self.workers.scripts;
        if let Some((_, next)) = scripts.refresh.0.get_mut(&key.0) {
            if next.take().is_none() {
                self.state
                    .show_toast(ToastStyle::Info, "Already refreshing", None);
                return;
            }
        }
        scripts.serial += 1;
        scripts.modal = Some(Modal {
            ticket,
            token: (1 << 63) | scripts.serial,
            key,
            payload,
            form: Some(Form::new(meta)),
            stop: Arc::default(),
            progress: Arc::default(),
            shown: 0,
        });
        if ready {
            self.start_script();
        }
    }
    fn start_script(&mut self) {
        let cancelled = self.cancellation();
        let config = self.state.config().scripts.clone();
        let m = self.workers.scripts.modal.as_mut().unwrap();
        let form = m.form.take().unwrap();
        let token = m.token;
        let (key, payload, stop, progress) = (
            m.key.clone(),
            m.payload.clone(),
            m.stop.clone(),
            m.progress.clone(),
        );
        let tx = self.sender.tx.clone();
        let job = move || {
            let cancel = || cancelled() || stop.load(Ordering::Acquire);
            if cancel() {
                return;
            }
            let outcome = run(
                &config,
                &key,
                &payload,
                &form.values,
                &cancel,
                &|_, bytes| {
                    if form.meta.mode == ScriptMode::FullOutput {
                        progress.lock().unwrap().extend_from_slice(bytes);
                    }
                },
            );
            if cancel() {
                return;
            }
            let _ = tx.send(Box::new(move |brain| {
                if cancelled()
                    || brain
                        .workers
                        .scripts
                        .modal
                        .as_ref()
                        .is_none_or(|m| m.token != token)
                {
                    return;
                }
                brain.close_script();
                if form.meta.mode == ScriptMode::Inline {
                    brain
                        .workers
                        .scripts
                        .subtitles
                        .insert(key.0, subtitle(outcome));
                } else {
                    brain.complete(PluginId::new(ID), outcome);
                }
                brain.publish_snapshot();
            }));
        };
        if self.workers.actions.try_send(Box::new(job)).is_err() {
            self.close_script();
            self.state
                .show_toast(ToastStyle::Failure, "Worker busy, try again", None);
        }
    }
    pub(crate) fn script_snapshot(&mut self, snap: &mut UiSnapshot) {
        if self.state.is_locked() {
            self.reset_scripts();
            return;
        }
        if self.workers.scripts.modal.as_ref().is_some_and(|m| {
            snap.confirmation.is_some()
                || self.state.active_root_query().map(|(t, _)| t) != Some(m.ticket)
        }) {
            self.close_script();
        }
        let scripts = &mut self.workers.scripts;
        if !snap.visible {
            if !scripts.pause.swap(true, Ordering::AcqRel) {
                for (_, next) in scripts.refresh.0.values_mut() {
                    if next.is_none() {
                        *next = Some(0);
                    }
                }
            }
            return;
        }
        if let Some(m) = &mut scripts.modal {
            snap.toast = None;
            snap.hud = None;
            snap.action_panel = None;
            snap.active_view = Some(if let Some(form) = &m.form {
                form.view(m.token)
            } else {
                let bytes = m.progress.lock().unwrap();
                m.shown = bytes.len();
                ViewNode::Detail {
                    frame_id: FrameId(m.token),
                    view_gen: ViewGen(m.token),
                    title: "Running script · Ctrl+C to cancel".into(),
                    markdown: String::from_utf8_lossy(&bytes).into_owned(),
                    metadata: vec![],
                    is_loading: true,
                    actions: vec![],
                }
            });
        } else if let Some(ViewNode::List { sections, .. }) = &mut snap.active_view {
            for item in sections.iter_mut().flat_map(|s| &mut s.items) {
                if let Some(text) = scripts.subtitles.get(item.stable_key.as_str()) {
                    item.subtitle = Some(text.clone());
                }
            }
        }
    }
    pub(crate) fn script_tick(&mut self) -> Option<Duration> {
        if !self.state.is_visible() {
            return None;
        }
        let now = self.now_monotonic().0;
        let scripts = &mut self.workers.scripts;
        if !scripts.indexed {
            scripts.indexed = true;
            let entries: BTreeMap<_, _> = self
                .state
                .catalog_entries()
                .filter(|e| e.plugin_id.as_str() == ID)
                .map(|e| (&e.stable_key.0, &e.payload))
                .collect();
            for (key, payload) in entries {
                if let Some(secs) = metadata(payload).and_then(|m| m.refresh_time_secs) {
                    if !scripts.refresh.add(key.clone(), secs) {
                        break;
                    }
                    scripts.auto.insert(key.clone(), payload.clone());
                }
            }
        }
        if scripts.pause.load(Ordering::Acquire) {
            scripts.pause = Arc::default();
        }
        let due = scripts.refresh.due(now, true);
        let running = scripts.modal.as_ref().filter(|m| m.form.is_none());
        let changed = running.is_some_and(|m| m.shown != m.progress.lock().unwrap().len());
        let wait = if running.is_some() {
            Some(Duration::from_millis(100))
        } else {
            scripts
                .refresh
                .0
                .values()
                .filter_map(|(_, t)| *t)
                .min()
                .map(|t| Duration::from_millis(t.saturating_sub(now).min(86400000)))
        };
        if changed {
            self.publish_snapshot();
        }
        for key in due {
            let payload = self.workers.scripts.auto[&key].clone();
            let config = self.state.config().scripts.clone();
            let pause = self.workers.scripts.pause.clone();
            let cancelled = self.cancellation();
            let tx = self.sender.tx.clone();
            std::thread::spawn(move || {
                let cancel = || pause.load(Ordering::Acquire) || cancelled();
                if cancel() {
                    return;
                }
                let result = run(
                    &config,
                    &StableCommandKey(key.clone()),
                    &payload,
                    &[],
                    &cancel,
                    &|_, _| {},
                );
                let _ = tx.send(Box::new(move |brain| {
                    if pause.load(Ordering::Acquire) || cancelled() {
                        return;
                    }
                    let now = brain.now_monotonic().0;
                    let scripts = &mut brain.workers.scripts;
                    scripts.refresh.finished(&key, now);
                    scripts.subtitles.insert(key, subtitle(result));
                    brain.publish_snapshot();
                }));
            });
        }
        wait
    }
}
