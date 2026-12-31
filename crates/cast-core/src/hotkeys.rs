//! Global shortcut policy. Native adapters only see canonical chords.
use super::*;
use cast_platform::hotkey::{canonical, is_double_tap};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub chord: String,
    /// None is the launcher, never a user-defined stable key.
    pub command: Option<String>,
    requested: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    // Launcher first, then commands in stable key order.
    bindings: Vec<Binding>,
    // An inactive command still owns its configured chord.
    reserved: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub struct Registration {
    pub active: BTreeMap<String, Binding>,
    pub failed: Vec<String>,
    pub requested: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Activation {
    Recorded,
    Toggle,
    Command(String),
}

impl LauncherState {
    pub fn hotkey_plan(&self) -> Plan {
        Plan::new(&self.config, |key| self.hotkey_available(key))
    }

    /// Desktop shortcuts invoked by IPC follow the current binding, including
    /// after a reassignment. Use the same resolution for privacy checks.
    pub fn resolve_command(&self, input: &str) -> Result<StableCommandKey, String> {
        let Some(spec) = input.strip_prefix("hotkey:") else {
            return Ok(StableCommandKey(input.to_owned()));
        };
        let chord = canonical(spec)?;
        self.config
            .hotkeys
            .iter()
            .find(|(_, binding)| canonical(binding).as_ref() == Ok(&chord))
            .map(|(key, _)| StableCommandKey(key.clone()))
            .ok_or_else(|| format!("No command bound to {chord}"))
    }

    /// Recheck queued presses against the live config, catalog and session
    /// before letting them reach either the shortcut recorder or a command.
    pub fn activate_hotkey(&mut self, epoch: u64, binding: &Binding) -> Option<Activation> {
        if self.session_locked || self.lock_epoch != epoch {
            return None;
        }
        let requested = match &binding.command {
            None => &self.config.general.hotkey,
            Some(key) if self.hotkey_available(key) => self.config.hotkeys.get(key)?,
            Some(_) => return None,
        };
        if canonical(requested).ok()? != binding.requested {
            return None;
        }
        // An old fallback stops working as soon as its chord is reassigned,
        // even while the native thread is still applying the new plan.
        if binding.chord != binding.requested
            && std::iter::once(&self.config.general.hotkey)
                .chain(self.config.hotkeys.values())
                .any(|s| canonical(s).as_ref() == Ok(&binding.chord))
        {
            return None;
        }
        Some(if self.capture_registered_shortcut(&binding.chord) {
            Activation::Recorded
        } else if let Some(key) = &binding.command {
            Activation::Command(key.clone())
        } else {
            Activation::Toggle
        })
    }
}

impl Plan {
    fn new(config: &AeroCastConfig, available: impl Fn(&str) -> bool) -> Self {
        let mut bindings = Vec::new();
        let mut reserved = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let targets = std::iter::once((None, &config.general.hotkey))
            .chain(config.hotkeys.iter().map(|(key, spec)| (Some(key), spec)));
        for (command, spec) in targets {
            let Ok(chord) = canonical(spec) else { continue };
            reserved.insert(chord.clone());
            if !is_double_tap(&chord)
                && command.is_none_or(|key| available(key))
                && seen.insert(chord.clone())
            {
                bindings.push(Binding {
                    requested: chord.clone(),
                    chord,
                    command: command.cloned(),
                });
            }
        }
        Self { bindings, reserved }
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// Reuse existing grabs, including launcher/command swaps.
    pub fn additions<'a>(&'a self, held: &'a Registration) -> impl Iterator<Item = &'a str> {
        self.bindings
            .iter()
            .map(|b| b.chord.as_str())
            .filter(|chord| !held.active.contains_key(*chord))
    }

    /// Resolve actual OS results without performing I/O. Session-based APIs
    /// pass an empty `held`: no grabs survive closing their old session.
    pub fn resolve(&self, held: &Registration, acquired: impl Fn(&str) -> bool) -> Registration {
        let mut next = Registration {
            requested: self.bindings.len(),
            ..Registration::default()
        };
        for mut binding in self.bindings.iter().cloned() {
            if !held.active.contains_key(&binding.chord) && !acquired(&binding.chord) {
                next.failed.push(binding.chord.clone());
                let Some(old) = held.active.values().find(|old| {
                    old.command == binding.command && !self.reserved.contains(&old.chord)
                }) else {
                    continue;
                };
                binding.chord.clone_from(&old.chord);
            }
            next.active.insert(binding.chord.clone(), binding);
        }
        next
    }
}

impl Registration {
    pub fn launcher(&self) -> Option<&str> {
        self.active
            .values()
            .find(|b| b.command.is_none())
            .map(|b| b.chord.as_str())
    }

    pub fn fallback(&self, requested: &str) -> Option<&str> {
        self.active
            .values()
            .find(|b| b.requested == requested && b.chord != requested)
            .map(|b| b.chord.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_platform::OsProfile;

    fn state() -> LauncherState {
        let mut config = AeroCastConfig::default_for_profile(OsProfile::Windows);
        config.general.hotkey = "Alt+Space".into();
        config.hotkeys = BTreeMap::from([
            ("context:copy".into(), "Meh+8".into()),
            ("missing".into(), "ctrl-p".into()),
            ("conflict".into(), "Space+Option".into()),
            ("context:unsupported".into(), "double-alt".into()),
        ]);
        LauncherState::new(config, BackendCapabilities::all())
    }

    #[test]
    fn one_live_plan_and_press_gate_for_all_desktops() {
        let mut state = state();
        let plan = state.hotkey_plan();
        let held = Registration::default();
        assert_eq!(
            plan.additions(&held).collect::<Vec<_>>(),
            ["alt-space", "ctrl-alt-shift-8"]
        );
        let initial = plan.resolve(&held, |_| true);
        let launcher = &initial.active["alt-space"];
        let command = &initial.active["ctrl-alt-shift-8"];
        assert_eq!(state.activate_hotkey(0, launcher), Some(Activation::Toggle));
        assert_eq!(
            state.activate_hotkey(0, command),
            Some(Activation::Command("context:copy".into()))
        );
        state.config.general.hotkey = "meh-8".into();
        state
            .config
            .hotkeys
            .insert("context:copy".into(), "alt-space".into());
        let swapped = state.hotkey_plan();
        assert_eq!(swapped.additions(&initial).count(), 0);
        let next = swapped.resolve(&initial, |_| panic!("already held"));
        assert_eq!(next.launcher(), Some("ctrl-alt-shift-8"));
        assert_eq!(
            next.active["alt-space"].command.as_deref(),
            Some("context:copy")
        );
        assert_eq!(state.activate_hotkey(0, launcher), None);
        assert_eq!(state.activate_hotkey(0, command), None);
        state.on_session_locked();
        state.on_session_unlocked();
        assert_eq!(state.activate_hotkey(0, &next.active["alt-space"]), None);
    }

    #[test]
    fn failed_edits_keep_only_unclaimed_old_chords_until_retry() {
        let mut state = state();
        state.config.hotkeys.remove("conflict");
        let held = state
            .hotkey_plan()
            .resolve(&Registration::default(), |_| true);
        state.config.general.hotkey = "ctrl-space".into();
        state
            .config
            .hotkeys
            .insert("context:copy".into(), "ctrl-k".into());
        let plan = state.hotkey_plan();
        let kept = plan.resolve(&held, |_| false);
        assert_eq!(kept.failed, ["ctrl-space", "ctrl-k"]);
        assert_eq!(kept.launcher(), Some("alt-space"));
        assert_eq!(kept.fallback("ctrl-k"), Some("ctrl-alt-shift-8"));
        let press = &kept.active["ctrl-alt-shift-8"];
        assert_eq!(
            state.activate_hotkey(0, press),
            Some(Activation::Command("context:copy".into()))
        );
        let retry = plan.resolve(&kept, |_| true);
        assert!(retry.failed.is_empty());
        assert!(!retry.active.contains_key(&press.chord));
        assert_eq!(retry.launcher(), Some("ctrl-space"));
        state
            .config
            .hotkeys
            .insert("missing".into(), "Meh+8".into());
        assert_eq!(state.activate_hotkey(0, press), None);
        let removed = state.hotkey_plan().resolve(&kept, |_| false);
        assert!(!removed.active.contains_key(&press.chord));
        state.config.hotkeys.clear();
        assert_eq!(state.activate_hotkey(0, press), None);
    }
}
