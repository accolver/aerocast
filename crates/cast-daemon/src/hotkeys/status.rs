//! Keep native error text in CLI diagnostics. Settings gets only structured
//! registration facts, never portal descriptions or messages from the OS.
use super::*;
use std::collections::BTreeMap;

static CURRENT: Mutex<Option<Arc<Status>>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Pending,
    #[cfg(target_os = "linux")]
    Approval,
    Unavailable,
    Registered,
    #[cfg(target_os = "linux")]
    Portal,
}

pub(super) struct Status {
    pub phase: Phase,
    pub registration: Registration,
    pub summary: String,
    pub errors: Vec<String>,
}

impl Status {
    pub fn empty(phase: Phase, summary: String) -> Self {
        let errors = if phase == Phase::Unavailable {
            vec![summary.clone()]
        } else {
            vec![]
        };
        Self {
            phase,
            summary,
            registration: Registration::default(),
            errors,
        }
    }

    fn launcher(&self) -> Option<&str> {
        // A compositor may have approved a different trigger from the request.
        (self.phase == Phase::Registered)
            .then(|| self.registration.launcher())
            .flatten()
    }

    fn setup(&self, payload: &mut BTreeMap<String, String>) {
        let state = match self.phase {
            Phase::Pending => "pending",
            #[cfg(target_os = "linux")]
            Phase::Approval => "approval",
            Phase::Unavailable => "unavailable",
            _ => "registered",
        };
        payload.insert("hotkeys".into(), state.into());
        if let Some(chord) = self.launcher() {
            payload.insert("active-launcher".into(), chord.into());
        } else if self.phase == Phase::Unavailable
            || (state == "registered" && self.registration.launcher().is_none())
        {
            payload.insert("launcher-failed".into(), "true".into());
        }
        let registration = &self.registration;
        if !registration.failed.is_empty() {
            let failed = registration
                .failed
                .iter()
                .take(5)
                .map(|s| s.as_str())
                .collect::<Vec<_>>();
            payload.insert("failed-hotkeys".into(), failed.join(", "));
        }
        if state == "registered" {
            payload.insert("hotkeys-total".into(), registration.requested.to_string());
            payload.insert(
                "hotkeys-active".into(),
                registration.active.len().to_string(),
            );
        }
    }
}

pub(super) fn current() -> Option<Arc<Status>> {
    CURRENT.lock().unwrap().clone()
}

pub(super) fn publish(status: Status) -> Arc<Status> {
    let status = Arc::new(status);
    *CURRENT.lock().unwrap() = Some(status.clone());
    status
}

pub(crate) fn setup(payload: &mut BTreeMap<String, String>) {
    if let Some(status) = current() {
        status.setup(payload);
    } else {
        Status::empty(Phase::Pending, String::new()).setup(payload);
    }
}

pub(crate) fn desktop_status() -> serde_json::Value {
    let mut result = desktop::status();
    let status = current();
    result["hotkeys"] = status
        .as_ref()
        .map_or("Not started", |s| s.summary.as_str())
        .into();
    result["hotkeys_active"] = status
        .as_ref()
        .is_some_and(|s| !s.registration.active.is_empty())
        .into();
    if let Some(status) = status {
        result["launcher_hotkey"] = serde_json::json!(status.launcher());
        result["hotkey_errors"] = serde_json::json!(status.errors);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_never_parse_or_display_os_messages() {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Windows);
        config.general.hotkey = "alt-space".into();
        let state = |cfg| LauncherState::new(cfg, cast_platform::BackendCapabilities::all());
        let held = state(config.clone())
            .hotkey_plan()
            .resolve(&Registration::default(), |_| true);
        config.general.hotkey = "ctrl-shift-x".into();
        let status = Status {
            phase: Phase::Registered,
            registration: state(config).hotkey_plan().resolve(&held, |_| false),
            summary: "private portal description".into(),
            errors: vec!["private OS message".into()],
        };
        let mut payload = BTreeMap::new();
        status.setup(&mut payload);
        assert_eq!(payload["active-launcher"], "alt-space");
        assert_eq!(payload["failed-hotkeys"], "ctrl-shift-x");
        assert!(!payload.contains_key("launcher-failed"));
        assert!(!payload.values().any(|s| s.contains("private")));
    }
}
