//! Apply accepted desktop preferences on startup and reload.
use super::{BrainHost, OsProfile, hotkeys, load_config};
use cast_backend_macos::{login, menu_bar};
use std::sync::{Mutex, OnceLock, mpsc};

static LOGIN: OnceLock<mpsc::Sender<bool>> = OnceLock::new();
static STATUS: Mutex<(String, &'static str)> = Mutex::new((String::new(), "pending"));

pub(super) fn status() -> serde_json::Value {
    let status = STATUS.lock().unwrap();
    serde_json::json!({
        "start_at_login": if status.0.is_empty() { "pending" } else { status.0.as_str() },
        "tray": status.1,
    })
}

pub(super) fn apply(brain: &BrainHost) {
    let general = &brain.state.config().general;
    brain.mailbox.set_launcher_display(general.display);
    if cfg!(test) {
        return;
    }
    menu_bar::set_visible(general.show_tray_icon, hotkeys::mac::toggle, |visible| {
        STATUS.lock().unwrap().1 = match visible {
            Some(true) => "enabled",
            Some(false) => "disabled",
            None => "unavailable",
        };
    });
    let tx = LOGIN.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for enabled in rx {
                // Never alter login items because startup fell back to defaults.
                let result = match load_config(OsProfile::Macos) {
                    Ok(config) if config.general.start_at_login == enabled => {
                        login::set_login(enabled).map_err(|e| e.to_string())
                    }
                    _ => Err("config invalid or changed; login item left untouched".into()),
                };
                STATUS.lock().unwrap().0 = match result {
                    Ok(()) if enabled => "LaunchAgent enabled".into(),
                    Ok(()) => "LaunchAgent disabled".into(),
                    Err(reason) => {
                        tracing::warn!("Start at login: {reason}");
                        reason
                    }
                };
            }
        });
        tx
    });
    if tx.send(general.start_at_login).is_err() {
        tracing::warn!("Login worker unavailable");
    }
}
