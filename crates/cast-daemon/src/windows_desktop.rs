//! Apply the accepted Windows startup and notification-area preferences.
use super::{BrainHost, IpcRequest, IpcResponse, OsProfile, hotkeys, load_config};
use cast_backend_windows::integration::{Tray, set_login};
use std::sync::{Mutex, OnceLock, mpsc};

static SETTINGS: OnceLock<mpsc::Sender<(bool, bool)>> = OnceLock::new();
static STATUS: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

pub(super) fn status() -> serde_json::Value {
    let mut result = hotkeys::windows::status();
    let status = STATUS.lock().unwrap();
    result["start_at_login"] = status.0.as_str().into();
    result["tray"] = status.1.as_str().into();
    result
}

pub(super) fn apply(brain: &BrainHost) {
    if cfg!(test) {
        return;
    }
    let general = &brain.state.config().general;
    let tx = SETTINGS.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        let sender = brain.sender.clone();
        let backend = brain.backend.clone();
        let activate = move || {
            let epoch = sender.epoch();
            if epoch % 2 != 0 || backend.is_session_locked() {
                return;
            }
            let origin = backend.frontmost_app();
            let _ = sender.tx.try_send(Box::new(move |brain| {
                if brain.state.lock_epoch() != epoch
                    || brain.sender.epoch() != epoch
                    || !brain.state.config().general.show_tray_icon
                {
                    return;
                }
                if let IpcResponse::Error { message, .. } =
                    brain.handle_ipc(IpcRequest::Toggle, origin, OsProfile::Windows)
                {
                    tracing::warn!("Tray toggle: {message}");
                }
            }));
        };
        std::thread::spawn(move || {
            let mut tray = None;
            for (login, visible) in rx {
                let result = if visible {
                    if tray.is_none() {
                        match Tray::start(activate.clone(), |s| STATUS.lock().unwrap().1 = s.into())
                        {
                            Ok(item) => tray = Some(item),
                            Err(e) => STATUS.lock().unwrap().1 = format!("unavailable: {e}"),
                        }
                    }
                    tray.as_ref().map(|t| t.set_visible(true))
                } else {
                    STATUS.lock().unwrap().1 = "disabled".into();
                    tray.as_ref().map(|t| t.set_visible(false))
                };
                if let Some(Err(e)) = result {
                    STATUS.lock().unwrap().1 = format!("unavailable: {e}");
                    tray = None;
                }
                // Never remove a login item because startup fell back to defaults.
                let result = match load_config(OsProfile::Windows) {
                    Ok(config) if config.general.start_at_login == login => {
                        set_login(login).map_err(|e| e.to_string())
                    }
                    _ => Err("config invalid or changed; login entry left untouched".into()),
                };
                STATUS.lock().unwrap().0 = match result {
                    Ok(()) if login => "Run entry enabled".into(),
                    Ok(()) => "Run entry disabled".into(),
                    Err(reason) => {
                        tracing::warn!("Start at login: {reason}");
                        reason
                    }
                };
            }
        });
        tx
    });
    if tx
        .send((general.start_at_login, general.show_tray_icon))
        .is_err()
    {
        tracing::warn!("Windows desktop worker unavailable");
    }
}
