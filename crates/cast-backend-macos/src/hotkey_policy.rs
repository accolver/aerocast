use cast_platform::hotkey::canonical;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHotkey {
    pub command: String,
    pub chord: String,
    requested: String,
}

impl CommandHotkey {
    // A queued press belongs to the target at registration time. A fallback
    // expires on another edit, removal, or any new owner of its actual chord.
    pub fn matches(&self, live: &BTreeMap<String, String>, toggle: &str) -> bool {
        live.get(&self.command)
            .and_then(|s| canonical(s).ok())
            .as_ref()
            == Some(&self.requested)
            && canonical(toggle).as_ref() != Ok(&self.chord)
            && !live.iter().any(|(key, spec)| {
                key != &self.command && canonical(spec).as_ref() == Ok(&self.chord)
            })
    }
}

/// Map actual chords to callbacks. Reuse existing grabs (including swaps),
/// and reserve even unavailable targets' chords against accidental fallback.
pub(super) fn reconcile(
    previous: &BTreeMap<String, CommandHotkey>,
    configured: &BTreeMap<String, String>,
    available: impl Fn(&str) -> bool,
    mut install: impl FnMut(&CommandHotkey) -> Result<(), String>,
) -> (BTreeMap<String, CommandHotkey>, Vec<String>) {
    let mut active = BTreeMap::new();
    let mut failures = Vec::new();
    for (command, spec) in configured {
        if !available(command) {
            continue;
        }
        let Ok(chord) = canonical(spec) else {
            failures.push(spec.clone());
            continue;
        };
        let mut binding = CommandHotkey {
            command: command.clone(),
            requested: chord.clone(),
            chord: chord.clone(),
        };
        if !previous.contains_key(&chord)
            && let Err(reason) = install(&binding)
        {
            let old = previous.values().find(|old| old.command == *command);
            if let Some(old) = old
                && !configured
                    .values()
                    .any(|s| canonical(s).as_ref() == Ok(&old.chord))
            {
                binding.chord.clone_from(&old.chord);
                failures.push(format!("{spec} (kept {}) — {reason}", old.chord));
            } else {
                failures.push(format!("{spec} — {reason}"));
                continue;
            }
        }
        active.insert(binding.chord.clone(), binding);
    }
    (active, failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_retains_only_the_original_target_until_retry_or_edit() {
        let mut config = BTreeMap::from([("picker".into(), "Cmd+E".into())]);
        let (old, _) = reconcile(&BTreeMap::new(), &config, |_| true, |_| Ok(()));
        config.insert("picker".into(), "ctrl-p".into());
        let (kept, failures) = reconcile(&old, &config, |_| true, |_| Err("busy".into()));
        assert!(failures[0].contains("ctrl-p"));
        let press = &kept["mod-e"];
        assert!(press.matches(&config, "mod-space"));
        assert!(!old["mod-e"].matches(&config, "mod-space"));
        let (retry, _) = reconcile(&kept, &config, |_| true, |_| Ok(()));
        assert!(retry.contains_key("ctrl-p") && !retry.contains_key("mod-e"));
        config.insert("other".into(), "Command+E".into());
        assert!(!press.matches(&config, "mod-space"));
        let (removed, _) = reconcile(&kept, &config, |k| k == "picker", |_| Err("busy".into()));
        assert!(removed.is_empty());
        config.remove("picker");
        let (moved, _) = reconcile(&kept, &config, |_| true, |_| panic!("already grabbed"));
        assert_eq!(moved["mod-e"].command, "other");
        assert!(!press.matches(&config, "mod-space"));
    }
}
