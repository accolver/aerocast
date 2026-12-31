//! The Win32 message thread owns all hotkey handles until the overlay exits.
use super::*;
use cast_backend_windows::hotkeys::Hotkeys;
use std::sync::{OnceLock, Weak};

static HOTKEYS: OnceLock<Weak<Hotkeys>> = OnceLock::new();

fn failed(sender: &BrainSender, e: std::io::Error) {
    let message = format!("Windows hotkey service unavailable: {e}");
    registration::report(sender, Status::empty(Phase::Unavailable, message));
}

pub(super) fn refresh(plan: Plan, sender: &BrainSender) {
    let Some(worker) = HOTKEYS.get().and_then(Weak::upgrade) else {
        return;
    };
    if let Err(e) = worker.replace(registration::update(plan, sender.clone(), "Win32")) {
        failed(sender, e);
    }
}

pub(crate) fn start(brain: &BrainHost) -> Option<Arc<Hotkeys>> {
    let sender = brain.sender.clone();
    let backend = brain.backend.clone();
    let errors = brain.sender.clone();
    let worker = match Hotkeys::start(
        move |chord| {
            if let Some(press) = Press::capture(&sender, chord) {
                press.dispatch(&sender, backend.as_ref());
            }
        },
        move |e| failed(&errors, e),
    ) {
        Ok(worker) => Arc::new(worker),
        Err(e) => {
            failed(&brain.sender, e);
            return None;
        }
    };
    HOTKEYS.set(Arc::downgrade(&worker)).ok()?;
    super::refresh(brain);
    Some(worker)
}
