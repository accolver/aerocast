//! Keep Win32's message loop independent of the Brain, including during reloads.
use super::*;
use cast_backend_windows::hotkeys::{Binding, Hotkeys, Plan, Report};
use std::sync::{OnceLock, Weak};

// Main holds the strong reference until the overlay exits.
static HOTKEYS: OnceLock<Weak<Hotkeys>> = OnceLock::new();
static STATUS: Mutex<Option<Report>> = Mutex::new(None);

pub(crate) fn status() -> serde_json::Value {
    let status = STATUS.lock().unwrap();
    let Some(report) = status.as_ref() else {
        return serde_json::json!({"hotkeys": "Not started", "hotkeys_active": false});
    };
    let mut summary = format!("Win32: {} registered", report.registered);
    if !report.errors.is_empty() {
        summary.push_str(&format!("; unavailable: {}", report.errors.join("; ")));
    }
    serde_json::json!({
        "hotkeys": summary,
        "hotkeys_active": report.registered > 0,
        "launcher_hotkey": report.launcher,
        "hotkey_errors": report.errors,
    })
}

fn report(sender: &BrainSender, result: Report) {
    let mut status = STATUS.lock().unwrap();
    if !result.errors.is_empty()
        && status
            .as_ref()
            .is_none_or(|old| old.errors != result.errors)
    {
        let reason = result.errors.join("; ");
        tracing::warn!("Windows hotkeys: {reason}");
        let _ = sender.tx.try_send(Box::new(move |brain| {
            registration_failure(brain, reason);
        }));
    }
    *status = Some(result);
}

fn failed(sender: &BrainSender, e: std::io::Error) {
    report(
        sender,
        Report {
            errors: vec![format!("Windows hotkey service unavailable: {e}")],
            ..Report::default()
        },
    );
}

pub(crate) fn refresh(state: &LauncherState, sender: &BrainSender) {
    let Some(worker) = HOTKEYS.get().and_then(Weak::upgrade) else {
        return;
    };
    let config = state.config();
    let plan = Plan {
        launcher: config.general.hotkey.clone(),
        commands: config.hotkeys.clone(),
        available: config
            .hotkeys
            .keys()
            .filter(|k| state.hotkey_available(k))
            .cloned()
            .collect(),
    };
    if let Err(e) = worker.replace(plan) {
        failed(sender, e);
    }
}

fn dispatch(sender: &BrainSender, backend: &dyn PlatformBackend, binding: Binding) {
    let epoch = sender.epoch();
    if epoch % 2 != 0 || backend.is_session_locked() {
        return;
    }
    let origin = backend.frontmost_app();
    let queued = sender.tx.try_send(Box::new(move |brain| {
        let config = brain.state.config();
        if brain.sender.epoch() != epoch
            || brain.state.lock_epoch() != epoch
            || !binding.matches(&config.general.hotkey, &config.hotkeys)
            || binding
                .command
                .as_ref()
                .is_some_and(|key| !brain.state.hotkey_available(key))
        {
            return;
        }
        if brain.state.capture_registered_shortcut(&binding.chord) {
            brain.publish_snapshot();
            return;
        }
        let request = match binding.command {
            Some(stable_key) => IpcRequest::RunCommand {
                stable_key,
                args: vec![],
            },
            None => IpcRequest::Toggle,
        };
        if let IpcResponse::Error { message, .. } =
            brain.handle_ipc(request, origin, OsProfile::Windows)
        {
            tracing::warn!("Hotkey: {message}");
        }
    }));
    if queued.is_err() {
        tracing::warn!("Windows hotkey queue full");
    }
}

pub(crate) fn start(brain: &BrainHost) -> Option<Arc<Hotkeys>> {
    let presses = brain.sender.clone();
    let backend = brain.backend.clone();
    let reports = brain.sender.clone();
    let worker = match Hotkeys::start(
        move |binding| dispatch(&presses, backend.as_ref(), binding),
        move |result| report(&reports, result),
    ) {
        Ok(worker) => Arc::new(worker),
        Err(e) => {
            failed(&brain.sender, e);
            return None;
        }
    };
    HOTKEYS.set(Arc::downgrade(&worker)).ok()?;
    refresh(&brain.state, &brain.sender);
    Some(worker)
}
