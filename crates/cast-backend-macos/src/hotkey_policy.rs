use cast_platform::hotkey::canonical;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHotkey {
    /// `None` is the launcher, never a user-defined stable command key.
    pub command: Option<String>,
    pub chord: String,
    requested: String,
}

#[derive(Default)]
pub struct HotkeyReport {
    pub(super) active: BTreeMap<String, CommandHotkey>,
    pub errors: Vec<String>,
}

impl HotkeyReport {
    pub fn launcher(&self) -> Option<&str> {
        self.active
            .values()
            .find(|key| key.command.is_none())
            .map(|key| key.chord.as_str())
    }

    pub fn registered(&self) -> usize {
        self.active.len()
    }

    // Check both the latest Carbon result and the live config. Either can change
    // while a press waits for the Brain (including a retry with the same config).
    pub fn accepts(
        &self,
        key: &CommandHotkey,
        launcher: &str,
        commands: &BTreeMap<String, String>,
    ) -> bool {
        if self.active.get(&key.chord) != Some(key) {
            return false;
        }
        let requested = match &key.command {
            None => Some(launcher),
            Some(name) => commands.get(name).map(String::as_str),
        };
        requested.and_then(|s| canonical(s).ok()).as_ref() == Some(&key.requested)
            && (key.command.is_none() || canonical(launcher).as_ref() != Ok(&key.chord))
            && !commands.iter().any(|(name, spec)| {
                Some(name) != key.command.as_ref() && canonical(spec).as_ref() == Ok(&key.chord)
            })
    }
}

/// Map actual chords to callbacks. Reuse existing grabs (including swaps),
/// and reserve even unavailable targets' chords against accidental fallback.
pub(super) fn reconcile(
    previous: &BTreeMap<String, CommandHotkey>,
    launcher: &str,
    configured: &BTreeMap<String, String>,
    available: impl Fn(&str) -> bool,
    mut install: impl FnMut(&CommandHotkey) -> Result<(), String>,
) -> HotkeyReport {
    let mut report = HotkeyReport::default();
    let reserved: BTreeSet<_> = std::iter::once(launcher)
        .chain(configured.values().map(String::as_str))
        .filter_map(|spec| canonical(spec).ok())
        .collect();
    let bindings = std::iter::once((None, launcher)).chain(
        configured
            .iter()
            .filter(|(key, _)| available(key))
            .map(|(key, spec)| (Some(key.clone()), spec.as_str())),
    );
    for (command, spec) in bindings {
        let Ok(chord) = canonical(spec) else {
            report.errors.push(format!("Invalid hotkey: {spec}"));
            continue;
        };
        if report.active.contains_key(&chord) {
            report.errors.push(format!("{spec}: duplicate shortcut"));
            continue;
        }
        let mut binding = CommandHotkey {
            command,
            requested: chord.clone(),
            chord: chord.clone(),
        };
        if !previous.contains_key(&chord)
            && let Err(reason) = install(&binding)
        {
            let old = previous.values().find(|old| old.command == binding.command);
            if let Some(old) = old
                && !reserved.contains(&old.chord)
            {
                binding.chord.clone_from(&old.chord);
                report
                    .errors
                    .push(format!("{spec} (kept {}) — {reason}", old.chord));
            } else {
                report.errors.push(format!("{spec} — {reason}"));
                continue;
            }
        }
        report.active.insert(binding.chord.clone(), binding);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_retains_only_the_original_target_until_retry_or_edit() {
        let launcher = "mod-space";
        let mut config = BTreeMap::from([("picker".into(), "Cmd+E".into())]);
        let old = reconcile(&BTreeMap::new(), launcher, &config, |_| true, |_| Ok(()));
        config.insert("picker".into(), "ctrl-p".into());
        let kept = reconcile(
            &old.active,
            launcher,
            &config,
            |_| true,
            |_| Err("busy".into()),
        );
        assert!(kept.errors[0].contains("ctrl-p"));
        let press = &kept.active["mod-e"];
        assert!(kept.accepts(press, launcher, &config));
        assert!(!old.accepts(&old.active["mod-e"], launcher, &config));
        let retry = reconcile(&kept.active, launcher, &config, |_| true, |_| Ok(()));
        assert!(retry.active.contains_key("ctrl-p"));
        assert!(!retry.accepts(press, launcher, &config));
        config.insert("other".into(), "Command+E".into());
        assert!(!kept.accepts(press, launcher, &config));
        let removed = reconcile(
            &kept.active,
            launcher,
            &config,
            |k| k == "picker",
            |_| Err("busy".into()),
        );
        assert_eq!(removed.registered(), 1);
        assert_eq!(removed.launcher(), Some(launcher));
        config.remove("picker");
        let moved = reconcile(
            &kept.active,
            launcher,
            &config,
            |_| true,
            |_| panic!("already grabbed"),
        );
        assert_eq!(moved.active["mod-e"].command.as_deref(), Some("other"));
        assert!(!moved.accepts(press, launcher, &config));
    }

    #[test]
    fn launcher_swaps_with_command_without_releasing_either_chord() {
        let mut config = BTreeMap::from([("picker".into(), "Cmd+E".into())]);
        let old = reconcile(&BTreeMap::new(), "Alt+Space", &config, |_| true, |_| Ok(()));
        config.insert("picker".into(), "Space+Option".into());
        let swapped = reconcile(
            &old.active,
            "mod-e",
            &config,
            |_| true,
            |_| panic!("already grabbed"),
        );
        assert_eq!(swapped.launcher(), Some("mod-e"));
        assert_eq!(
            swapped.active["alt-space"].command.as_deref(),
            Some("picker")
        );
        assert!(swapped.errors.is_empty());
        for key in old.active.values() {
            assert!(!old.accepts(key, "cmd-e", &config));
            assert!(!swapped.accepts(key, "cmd-e", &config));
        }
        for key in swapped.active.values() {
            assert!(swapped.accepts(key, "cmd-e", &config));
        }
    }

    #[test]
    fn failed_launcher_change_keeps_only_an_unclaimed_chord_until_retry() {
        let mut config = BTreeMap::new();
        let busy = |_: &CommandHotkey| Err("busy".into());
        let failed = reconcile(&BTreeMap::new(), "alt-space", &config, |_| false, busy);
        assert_eq!(failed.launcher(), None);
        assert_eq!(failed.registered(), 0);
        assert!(failed.errors[0].contains("alt-space"));
        let initial = reconcile(&failed.active, "alt-space", &config, |_| false, |_| Ok(()));
        let kept = reconcile(&initial.active, "cmd-p", &config, |_| false, busy);
        assert_eq!(kept.launcher(), Some("alt-space"));
        assert!(kept.errors[0].contains("kept alt-space"));
        let press = &kept.active["alt-space"];
        assert!(kept.accepts(press, "mod-p", &config));
        assert!(!kept.accepts(press, "ctrl-p", &config));
        let retry = reconcile(&kept.active, "cmd-p", &config, |_| false, |_| Ok(()));
        assert_eq!(retry.launcher(), Some("mod-p"));
        assert!(retry.errors.is_empty());
        assert!(!retry.accepts(press, "cmd-p", &config));

        config.insert("disabled".into(), "Option+Space".into());
        assert!(!kept.accepts(press, "cmd-p", &config));
        let removed = reconcile(&kept.active, "cmd-p", &config, |_| false, busy);
        assert_eq!(removed.launcher(), None);
        assert_eq!(removed.registered(), 0);
    }
}
