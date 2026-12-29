//! Linux login and tray integration. Called after accepting startup/reload settings.
use super::{BrainHost, IpcRequest, IpcResponse};
use cast_backend_linux::desktop::{Tray, set_login};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

enum Event {
    Settings { login: bool, tray: bool },
    Activate,
}

static EVENTS: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
static STATUS: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

pub(super) fn status() -> serde_json::Value {
    let status = STATUS.lock().unwrap();
    serde_json::json!({
        "start_at_login": if status.0.is_empty() { "pending" } else { &status.0 },
        "tray": if status.1.is_empty() { "pending" } else { &status.1 },
    })
}

pub(super) fn apply(brain: &BrainHost) {
    // Tests can exercise reload against an in-memory brain. Never touch their host session.
    if cfg!(test) {
        return;
    }
    let tx = EVENTS.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let sender = brain.sender.clone();
        let backend = brain.backend.clone();
        let profile = backend.profile();
        let click = tx.clone();
        let pending = Arc::new(AtomicBool::new(false));
        let queued = pending.clone();
        let activate = Arc::new(move || {
            if !queued.swap(true, Ordering::AcqRel) {
                let _ = click.send(Event::Activate);
            }
        });
        std::thread::spawn(move || {
            let mut tray = None::<Tray>;
            let mut enabled = false;
            loop {
                match rx.recv_timeout(Duration::from_secs(30)) {
                    Ok(Event::Settings { login, tray: show }) => {
                        enabled = show;
                        let result = match super::load_config(profile) {
                            Ok(config) if config.general.start_at_login == login => {
                                set_login(login).map_err(|e| e.to_string())
                            }
                            _ => {
                                Err("config invalid or changed; login entry left untouched".into())
                            }
                        };
                        STATUS.lock().unwrap().0 = match result {
                            Ok(()) if login => "XDG autostart enabled".into(),
                            Ok(()) => "XDG autostart disabled".into(),
                            Err(reason) => {
                                tracing::warn!("Start at login: {reason}");
                                reason
                            }
                        };
                    }
                    Ok(Event::Activate) => {
                        pending.store(false, Ordering::Release);
                        if tray.is_some() {
                            let origin = backend.frontmost_app();
                            if let IpcResponse::Error { message, .. } =
                                sender.request(move |brain| {
                                    brain.handle_ipc(IpcRequest::Toggle, origin, profile)
                                })
                            {
                                tracing::warn!("Tray toggle: {message}");
                            }
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) if !enabled => continue,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if !enabled {
                    tray = None;
                    STATUS.lock().unwrap().1 = "disabled".into();
                    continue;
                }
                if tray
                    .as_ref()
                    .is_some_and(|item| item.registered().unwrap_or(false))
                {
                    continue;
                }
                tray = None;
                match Tray::new(activate.clone()) {
                    Ok(item) => {
                        tray = Some(item);
                        STATUS.lock().unwrap().1 = "registered with StatusNotifierWatcher".into();
                    }
                    Err(e) => {
                        let reason =
                            format!("tray unavailable; requires a StatusNotifier host: {e}");
                        let mut status = STATUS.lock().unwrap();
                        if status.1 != reason {
                            tracing::warn!("{reason}");
                            status.1 = reason;
                        }
                    }
                }
            }
        });
        tx
    });
    let general = &brain.state.config().general;
    if tx
        .send(Event::Settings {
            login: general.start_at_login,
            tray: general.show_tray_icon,
        })
        .is_err()
    {
        tracing::warn!("Linux desktop worker unavailable");
    }
}
