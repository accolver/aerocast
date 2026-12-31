//! Apply the core's incremental plan on the thread that owns the grabs.
use super::*;
use cast_platform::hotkey::Registrar;
use std::collections::BTreeMap;

pub(super) fn apply(
    plan: &Plan,
    held: &Registration,
    native: &mut dyn Registrar,
    name: &str,
) -> Status {
    let failed: BTreeMap<_, _> = plan
        .additions(held)
        .filter_map(|chord| native.register(chord).err().map(|error| (chord, error)))
        .collect();
    let registration = plan.resolve(held, |chord| !failed.contains_key(chord));
    let mut errors = Vec::new();
    for chord in &registration.failed {
        let mut reason = format!("{chord}: {}", failed[chord.as_str()]);
        if let Some(old) = registration.fallback(chord) {
            reason.push_str(&format!(" (kept {old})"));
        }
        errors.push(reason);
    }
    for chord in held.active.keys() {
        if !registration.active.contains_key(chord)
            && let Err(e) = native.unregister(chord)
        {
            errors.push(format!("{chord}: unregister failed: {e}"));
        }
    }
    Status {
        phase: Phase::Registered,
        summary: format!("{name}: {} registered", registration.active.len()),
        errors,
        registration,
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn update(
    plan: Plan,
    sender: BrainSender,
    name: &'static str,
) -> impl Fn(&mut dyn Registrar) + Send + Sync {
    move |native| {
        let previous = status::current();
        let empty = Registration::default();
        let held = previous.as_ref().map_or(&empty, |s| &s.registration);
        let next = apply(&plan, held, native, name);
        report(&sender, next);
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn report(sender: &BrainSender, next: Status) {
    let notify =
        !next.errors.is_empty() && status::current().is_none_or(|old| old.errors != next.errors);
    let report = status::publish(next);
    if notify {
        tracing::warn!("Hotkeys: {}", report.errors.join("; "));
        let _ = sender.tx.try_send(Box::new(move |brain| {
            if status::current().is_some_and(|s| Arc::ptr_eq(&report, &s)) {
                registration_failure(brain);
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Desktop(Vec<String>);
    impl Registrar for Desktop {
        fn register(&mut self, chord: &str) -> Result<(), String> {
            self.0.push(format!("+{chord}"));
            if chord == "ctrl-p" {
                Err("busy".into())
            } else {
                Ok(())
            }
        }
        fn unregister(&mut self, chord: &str) -> Result<(), String> {
            self.0.push(format!("-{chord}"));
            Ok(())
        }
    }

    #[test]
    fn reuse_swapped_handles_and_acquire_before_releasing() {
        let mut desktop = Desktop::default();
        let plan = |launcher: &str, command: &str| {
            let mut cfg = AeroCastConfig::default_for_profile(OsProfile::Windows);
            cfg.general.hotkey = launcher.into();
            cfg.hotkeys = BTreeMap::from([("context:copy".into(), command.into())]);
            LauncherState::new(cfg, cast_platform::BackendCapabilities::all()).hotkey_plan()
        };
        let initial = apply(
            &plan("alt-space", "ctrl-e"),
            &Registration::default(),
            &mut desktop,
            "test",
        );
        desktop.0.clear();
        let swapped = apply(
            &plan("ctrl-e", "alt-space"),
            &initial.registration,
            &mut desktop,
            "test",
        );
        assert!(desktop.0.is_empty());
        let changed = apply(
            &plan("ctrl-b", "ctrl-p"),
            &swapped.registration,
            &mut desktop,
            "test",
        );
        assert_eq!(desktop.0, ["+ctrl-b", "+ctrl-p", "-ctrl-e"]);
        assert_eq!(changed.errors, ["ctrl-p: busy (kept alt-space)"]);
        assert_eq!(changed.registration.launcher(), Some("ctrl-b"));
    }
}
