//! Local-only forms, progress and visible-only timers. Script input is never a query.
use super::*;
use cast_core::QueryTicket;
use cast_plugins_builtin::scripts::{ID, metadata, run};
use cast_protocol::{
    FormField, FormFieldKind, FrameId, SessionId, StableCommandKey, UiSnapshot, ViewGen, ViewNode,
};
use cast_script::{Edit, ScriptMetadata, ScriptMode, SecretString};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::time::Duration;

#[cfg(test)]
#[path = "scripts/tests.rs"]
mod tests;

type Payload = BTreeMap<String, String>;
#[test]
fn script_dropdown_snapshot_uses_option_ids() {
    let meta = cast_script::parse_script_header(r#"# @raycast.schemaVersion 1
# @raycast.title Test
# @raycast.mode silent
# @raycast.argument1 {"type":"dropdown","data":[{"title":"East","value":"e"}]}"#).unwrap();
    let ViewNode::Form { fields, .. } = Form::new(meta).view(1) else { panic!() };
    assert_eq!(fields[0].value, "e");
    assert_eq!(fields[0].kind, FormFieldKind::Dropdown { options: vec![("e".into(), "East".into())] });
}
struct Form {
    meta: ScriptMetadata,
    values: Vec<SecretString>,
    focus: usize,
    error: Option<&'static str>,
    oversized: BTreeMap<usize, &'static str>,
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
            oversized: Default::default(),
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
            Edit::Insert(s) if arg.data.is_empty() && !self.oversized.contains_key(&i) => {
                if let Err(message) = value.append(s.expose()) {
                    self.oversized.insert(i, message);
                }
            }
            Edit::Backspace if arg.data.is_empty() => {
                self.oversized.remove(&i);
                value.backspace();
            }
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
                                .map(|c| (c.value.clone(), c.title.clone()))
                                .collect(),
                        },
                        s.to_owned(),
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
            focused_index: self.focus,
            validation_errors: self
                .error
                .map(|e| (self.focus.to_string(), e.into()))
                .into_iter()
                .chain(
                    self.oversized
                        .iter()
                        .map(|(i, e)| (i.to_string(), (*e).into())),
                )
                .collect(),
        }
    }
}

#[derive(Default)]
struct Refresh {
    intervals: BTreeMap<String, u64>,
    // Only a worker acknowledgement can release a lease. Survives hide,
    // reload and lock even when the old output is no longer eligible.
    running: BTreeSet<String>,
    deadlines: BTreeMap<String, u64>,
}
impl Refresh {
    fn add(&mut self, id: String, secs: u64) -> bool {
        if self.intervals.len() >= 10 {
            return false;
        }
        self.intervals.insert(id, secs.max(10).saturating_mul(1000));
        true
    }
    fn claim(&mut self, id: &str, now: u64) -> bool {
        // Leases follow the path across reloads; deadlines only apply to
        // commands in the current auto-refresh schedule.
        if self.running.contains(id) {
            return false;
        }
        if self.intervals.contains_key(id) {
            if self.running.len() >= 10 || self.deadlines.get(id).is_some_and(|&t| t > now) {
                return false;
            }
            self.running.insert(id.into());
        }
        true
    }
    fn due(&mut self, now: u64, visible: bool) -> Vec<String> {
        if !visible {
            return vec![];
        }
        let keys: Vec<_> = self.intervals.keys().cloned().collect();
        keys.into_iter().filter(|id| self.claim(id, now)).collect()
    }
    fn next(&self) -> Option<u64> {
        if self.running.len() >= 10 {
            return None;
        }
        self.intervals
            .keys()
            .filter(|id| !self.running.contains(*id))
            .filter_map(|id| self.deadlines.get(id).copied())
            .min()
    }
    fn finished(&mut self, id: &str, now: u64) {
        if !self.running.remove(id) {
            return;
        }
        if let Some(&interval) = self.intervals.get(id) {
            self.deadlines
                .insert(id.into(), now.saturating_add(interval));
        } else {
            self.deadlines.remove(id);
        }
    }
}

// Out-of-band signal for the current UI generation. Queue congestion must
// never lose a cancel, or let later keystrokes land in the wrong field.
pub(super) type Signal = Arc<Mutex<Option<(SessionId, u64, Arc<AtomicU8>)>>>;
const OVERFLOW: u8 = 1;
const CANCEL: u8 = 2;
struct Modal {
    ticket: QueryTicket,
    token: u64,
    key: StableCommandKey,
    payload: Payload,
    form: Option<Form>,
    stop: Arc<AtomicU8>,
    progress: Arc<Mutex<Vec<u8>>>,
    shown: usize,
}
impl Drop for Modal {
    fn drop(&mut self) {
        self.stop.store(CANCEL, Ordering::Release);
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
        let signal = self
            .script_signal
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(s, t, _)| (*s, *t) == (session, token))
            .map(|(_, _, stop)| stop.clone());
        let Some(signal) = signal else { return };
        if matches!(edit, Edit::Cancel) {
            signal.store(CANCEL, Ordering::Release);
        }
        if self
            .tx
            .try_send(Box::new(move |brain| {
                if epoch != brain.sender.epoch()
                    || brain.state.lock_epoch() != epoch
                    || brain.state.snapshot().session_id != Some(session)
                {
                    return;
                }
                if brain.consume_script_signal() {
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
                if m.stop.load(Ordering::Acquire) != 0 {
                    return;
                }
                if let Some(form) = &mut m.form {
                    if matches!(edit, Edit::Submit) {
                        match form
                            .oversized
                            .first_key_value()
                            .map(|(&i, &e)| Err((i, e)))
                            .unwrap_or_else(|| form.meta.argv(&form.values))
                        {
                            Err((index, e)) => {
                                form.focus = index;
                                form.error = Some(e);
                            }
                            Ok(_) => brain.start_script(),
                        }
                    } else {
                        form.edit(edit);
                    }
                }
                brain.publish_snapshot();
            }))
            .is_err()
        {
            signal.fetch_max(OVERFLOW, Ordering::AcqRel);
            // The owner may have drained the queue between try_send and
            // setting the flag. Wake it, or it already has work to process.
            let _ = self.tx.try_send(Box::new(|brain| {
                brain.consume_script_signal();
            }));
        }
    }
}

fn subtitle(outcome: PluginActionOutcome) -> String {
    match outcome {
        PluginActionOutcome::Done {
            toast: Some(text), ..
        }
        | PluginActionOutcome::Error(text) => text,
        PluginActionOutcome::FormValidationErrors(errors) => errors
            .into_values()
            .next()
            .unwrap_or_else(|| "Validation failed".into()),
        _ => "Done".into(),
    }
}

impl BrainHost {
    fn consume_script_signal(&mut self) -> bool {
        let Some(m) = &mut self.workers.scripts.modal else {
            return false;
        };
        match m.stop.load(Ordering::Acquire) {
            0 => return false,
            OVERFLOW if m.form.is_some() => {
                let form = m.form.as_mut().unwrap();
                const ERROR: &str = "Input interrupted. Press Esc and reopen the script.";
                if form.error == Some(ERROR) {
                    return true;
                }
                *form = Form::new(form.meta.clone());
                form.error = Some(ERROR);
            }
            _ => {
                self.close_script();
                self.state.show_toast(ToastStyle::Info, "Cancelled", None);
            }
        }
        self.publish_snapshot();
        true
    }
    fn close_script(&mut self) {
        *self.sender.script_signal.lock().unwrap() = None;
        self.workers.scripts.modal = None;
    }
    pub(crate) fn reset_scripts(&mut self) {
        *self.sender.script_signal.lock().unwrap() = None;
        let old = &mut self.workers.scripts;
        old.pause.store(true, Ordering::Release);
        let mut refresh = std::mem::take(&mut old.refresh);
        refresh.intervals.clear();
        *old = Scripts {
            refresh,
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
        let Some(mut meta) = metadata(&payload) else {
            return;
        };
        if payload.get("show_output").is_some_and(|v| v == "true") {
            meta.mode = ScriptMode::FullOutput;
        }
        let ready = meta.arguments.is_empty();
        let Some(session) = self.state.snapshot().session_id else {
            return;
        };
        let now = self.now_monotonic().0;
        let scripts = &mut self.workers.scripts;
        if !scripts.refresh.claim(&key.0, now) {
            self.state.show_toast(
                ToastStyle::Info,
                "Refresh already running or not yet due",
                None,
            );
            return;
        }
        scripts.serial += 1;
        let token = (1 << 63) | scripts.serial;
        let stop = Arc::new(AtomicU8::new(0));
        *self.sender.script_signal.lock().unwrap() = Some((session, token, stop.clone()));
        scripts.modal = Some(Modal {
            ticket,
            token,
            key,
            payload,
            form: Some(Form::new(meta)),
            stop,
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
        let ticket = m.ticket;
        let token = m.token;
        let (key, payload, stop, progress) = (
            m.key.clone(),
            m.payload.clone(),
            m.stop.clone(),
            m.progress.clone(),
        );
        let tx = self.sender.tx.clone();
        let leased = self.workers.scripts.refresh.running.contains(&key.0);
        let failed_key = key.clone();
        let job = move || {
            let cancel = || cancelled() || stop.load(Ordering::Acquire) != 0;
            let outcome = (!cancel()).then(|| {
                run(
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
                )
            });
            let completed_outcome = outcome.as_ref().is_some_and(|o| {
                !matches!(
                    o,
                    PluginActionOutcome::Error(_) | PluginActionOutcome::FormValidationErrors(_)
                )
            });
            if cancel() && !leased {
                if completed_outcome {
                    let _ = tx.send(Box::new(move |brain| {
                        if !brain.state.is_locked() {
                            brain
                                .state
                                .clear_saved_state_for_session(ticket.session_id());
                        }
                    }));
                }
                return;
            }
            let _ = tx.send(Box::new(move |brain| {
                if leased {
                    let now = brain.now_monotonic().0;
                    brain.workers.scripts.refresh.finished(&key.0, now);
                }
                let Some(outcome) = outcome else { return };
                if cancelled()
                    || stop.load(Ordering::Acquire) != 0
                    || brain
                        .workers
                        .scripts
                        .modal
                        .as_ref()
                        .is_none_or(|m| m.token != token)
                {
                    if !brain.state.is_locked() && completed_outcome {
                        brain
                            .state
                            .clear_saved_state_for_session(ticket.session_id());
                    }
                    return;
                }
                brain.close_script();
                if form.meta.mode == ScriptMode::Inline {
                    let completed = !matches!(
                        outcome,
                        PluginActionOutcome::Error(_)
                            | PluginActionOutcome::FormValidationErrors(_)
                    );
                    brain
                        .workers
                        .scripts
                        .subtitles
                        .insert(key.0, subtitle(outcome));
                    if completed {
                        brain.state.mark_action_completed();
                    }
                } else {
                    brain.complete(PluginId::new(ID), outcome, false);
                }
                brain.publish_snapshot();
            }));
        };
        if self.workers.actions.try_send(Box::new(job)).is_err() {
            self.workers.scripts.refresh.running.remove(&failed_key.0);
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
            scripts.pause.store(true, Ordering::Release);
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
        self.consume_script_signal();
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
            scripts
                .refresh
                .deadlines
                .retain(|id, _| scripts.auto.contains_key(id));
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
                .next()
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
                let result = (!cancel()).then(|| {
                    run(
                        &config,
                        &StableCommandKey(key.clone()),
                        &payload,
                        &[],
                        &cancel,
                        &|_, _| {},
                    )
                });
                let _ = tx.send(Box::new(move |brain| {
                    let now = brain.now_monotonic().0;
                    let scripts = &mut brain.workers.scripts;
                    scripts.refresh.finished(&key, now);
                    let Some(result) = result else { return };
                    if pause.load(Ordering::Acquire) || cancelled() {
                        return;
                    }
                    scripts.subtitles.insert(key, subtitle(result));
                    brain.publish_snapshot();
                }));
            });
        }
        wait
    }
}
