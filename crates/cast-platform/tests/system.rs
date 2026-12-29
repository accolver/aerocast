use cast_platform::system::*;
use std::cell::RefCell;

#[test]
fn cancellation_after_enumeration_or_theme_read_prevents_mutation() {
    for (os, reply, action) in [
        (Desktop::Gnome, "'default'", SystemAction::DarkMode),
        (Desktop::Kde, "BreezeDark", SystemAction::DarkMode),
        (
            Desktop::Mac,
            "Speaker",
            SystemAction::Device(Direction::Output, "Speaker".into()),
        ),
        (
            Desktop::Other,
            "1\tmic\talsa",
            SystemAction::Device(Direction::Input, "mic".into()),
        ),
    ] {
        let fake = Fake {
            answer: reply.into(),
            ..Default::default()
        };
        let cancelled = || !fake.calls.borrow().is_empty();
        let runner = Guarded::new(&fake, &cancelled);
        assert!(apply(&runner, os, &action).is_err());
        assert_eq!(fake.calls.borrow().len(), 1);
    }
}

#[test]
fn cancellation_during_identity_read_or_missing_proof_never_signals() {
    let id = ProcessId {
        pid: 42,
        start: "1234".into(),
    };
    let cancelled = std::cell::Cell::new(false);
    let never = |_, _| -> Result<(), String> { panic!("must not signal") };
    assert!(verified_signal(&id, 9001, Signal::Kill, |_| None, never, &|| false).is_err());
    assert!(
        verified_signal(
            &id,
            9001,
            Signal::Kill,
            |_| {
                cancelled.set(true);
                Some(id.clone())
            },
            never,
            &|| cancelled.get()
        )
        .is_err()
    );
}

#[derive(Default)]
struct Fake {
    calls: RefCell<Vec<Vec<String>>>,
    answer: String,
}
impl Runner for Fake {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.calls.borrow_mut().push(
            std::iter::once(program.to_string())
                .chain(args.iter().map(|s| s.to_string()))
                .collect(),
        );
        Ok(self.answer.clone())
    }
}
#[test]
fn media_and_mute_use_the_native_player_and_correct_audio_endpoint() {
    use SystemAction::*;
    for (os, action, expected) in [
        (
            Desktop::Mac,
            MediaPlayPause,
            vec!["nowplaying-cli", "togglePlayPause"],
        ),
        (
            Desktop::Gnome,
            MediaPlayPause,
            vec!["playerctl", "play-pause"],
        ),
        (
            Desktop::Other,
            ToggleMicrophone,
            vec!["pactl", "set-source-mute", "@DEFAULT_SOURCE@", "toggle"],
        ),
        (
            Desktop::Kde,
            ToggleMute,
            vec!["pactl", "set-sink-mute", "@DEFAULT_SINK@", "toggle"],
        ),
    ] {
        let fake = Fake::default();
        apply(&fake, os, &action).unwrap();
        assert_eq!(*fake.calls.borrow(), vec![expected]);
    }
}

#[test]
fn unsupported_app_actions_and_unknown_notification_state_do_not_mutate() {
    use SystemAction::*;
    let fake = Fake::default();
    for action in [QuitAllApps, HideAllApps, UnhideAllApps, ToggleDock, LogOut] {
        assert!(apply(&fake, Desktop::Gnome, &action).is_err());
    }
    assert!(fake.calls.borrow().is_empty());
    assert!(apply(&fake, Desktop::Gnome, &ToggleNotifications).is_err());
    assert_eq!(fake.calls.borrow().len(), 1);
    assert_eq!(fake.calls.borrow()[0][1], "get");
}

#[test]
fn invalid_volume_never_runs_and_bounds_are_exact() {
    for os in [Desktop::Gnome, Desktop::Mac] {
        let fake = Fake::default();
        for n in 101..=255 {
            assert!(apply(&fake, os, &SystemAction::Volume(n)).is_err());
        }
        assert!(fake.calls.borrow().is_empty());
        for n in [0, 100] {
            apply(&fake, os, &SystemAction::Volume(n)).unwrap();
        }
        assert_eq!(fake.calls.borrow().len(), 2);
    }
}
#[test]
fn native_plans_use_only_expected_programs() {
    let fake = Fake::default();
    for id in ["", "--all", "bad\nsession"] {
        assert!(linux_lock(&fake, id).is_err());
    }
    assert!(fake.calls.borrow().is_empty());
    linux_lock(&fake, "c12").unwrap();
    assert_eq!(fake.calls.borrow()[0], ["loginctl", "lock-session", "c12"]);
    for (os, action, expected) in [
        (Desktop::Kde, SystemAction::Sleep, "systemctl"),
        (Desktop::Gnome, SystemAction::EmptyTrash, "gio"),
        (Desktop::Mac, SystemAction::Lock, "/usr/bin/osascript"),
        (Desktop::Mac, SystemAction::Sleep, "/usr/bin/pmset"),
        (Desktop::Mac, SystemAction::EmptyTrash, "/usr/bin/osascript"),
        (Desktop::Mac, SystemAction::DarkMode, "/usr/bin/osascript"),
    ] {
        let fake = Fake::default();
        apply(&fake, os, &action).unwrap();
        assert_eq!(fake.calls.borrow()[0][0], expected);
    }
}
#[test]
fn unknown_themes_and_unsupported_desktops_do_not_write() {
    let fake = Fake::default();
    assert!(apply(&fake, Desktop::Other, &SystemAction::DarkMode).is_err());
    assert!(fake.calls.borrow().is_empty());
    assert!(apply(&fake, Desktop::Gnome, &SystemAction::DarkMode).is_err());
    assert_eq!(fake.calls.borrow().len(), 1);
}

#[test]
fn themes_toggle_both_ways_without_overwriting_custom_plasma_schemes() {
    for (os, before, after) in [
        (Desktop::Gnome, "'prefer-dark'\n", "prefer-light"),
        (Desktop::Gnome, "'default'", "prefer-dark"),
        (Desktop::Kde, "BreezeDark", "BreezeLight"),
        (Desktop::Kde, "BreezeLight", "BreezeDark"),
    ] {
        let fake = Fake {
            answer: before.into(),
            ..Default::default()
        };
        apply(&fake, os, &SystemAction::DarkMode).unwrap();
        assert_eq!(fake.calls.borrow().len(), 2);
        assert_eq!(fake.calls.borrow()[1].last().unwrap(), after);
    }
    let fake = Fake {
        answer: "Custom".into(),
        ..Default::default()
    };
    assert!(apply(&fake, Desktop::Kde, &SystemAction::DarkMode).is_err());
    assert_eq!(fake.calls.borrow().len(), 1);
}

#[test]
fn monitors_invalid_rows_duplicates_and_malformed_selectors_are_filtered() {
    let fake = Fake {
        answer: "1\tspeaker.monitor\talsa\n2\tmic\talsa\nbad\n3\tmic\talsa\n4\t--option\talsa\n"
            .into(),
        ..Default::default()
    };
    assert_eq!(
        devices(&fake, Desktop::Other, Direction::Input).unwrap(),
        ["mic"]
    );
    assert_eq!(
        fake.calls.borrow()[0],
        ["pactl", "list", "short", "sources"]
    );
}
#[test]
fn audio_is_argv_only_and_stale_or_option_names_fail() {
    for (os, answer, name) in [
        (Desktop::Mac, "USB $(touch BAD)\n", "USB $(touch BAD)"),
        (Desktop::Kde, "2\talsa.output\tfoo\n", "alsa.output"),
    ] {
        let fake = Fake {
            answer: answer.into(),
            ..Default::default()
        };
        for direction in [Direction::Input, Direction::Output] {
            for invalid in ["--help", "gone", "", "\n"] {
                assert!(
                    apply(&fake, os, &SystemAction::Device(direction, invalid.into())).is_err()
                );
            }
            apply(&fake, os, &SystemAction::Device(direction, name.into())).unwrap();
            assert_eq!(fake.calls.borrow().last().unwrap().last().unwrap(), name);
        }
    }
}
#[test]
fn process_parser_rejects_ambiguous_or_invalid_rows_and_keeps_spaces() {
    let rows = parse_ps(
        "42 12.4 2048 Sat Dec 26 21:03:00 2026 /Applications/Fancy App\n0 1 1 Sat Dec 26 21:03:00 2026 bad\n1 1 1 Sat Dec 26 21:03:00 2026 bad\n999 NaN 0 Sat Dec 26 21:03:00 2026 bad\n2 2 3 bad\n",
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id.pid, 42);
    assert_eq!(rows[0].id.start, "Sat Dec 26 21:03:00 2026");
    assert!(rows[0].name.ends_with("Fancy App"));
    assert_eq!(rows[0].rss_kib, 2048);
}
#[test]
fn signal_rechecks_pid_start_and_protects_special_targets() {
    let calls = RefCell::new(Vec::new());
    let send = |pid, signal| {
        calls.borrow_mut().push((pid, signal));
        Ok(())
    };
    let read = |pid| {
        (pid == 42).then(|| ProcessId {
            pid,
            start: "1800000000.001235".into(),
        })
    };
    for pid in [0, 1, 9001, u32::MAX, 43, 42] {
        let id = ProcessId {
            pid,
            start: "1800000000.001234".into(),
        };
        assert!(verified_signal(&id, 9001, Signal::Kill, read, send, &|| false).is_err());
        if pid != 42 && pid != 43 {
            assert!(
                verified_signal(&id, 9001, Signal::Kill, |_| Some(id.clone()), send, &|| {
                    false
                })
                .is_err()
            );
        }
    }
    assert!(calls.borrow().is_empty());
    let id = ProcessId {
        pid: 42,
        start: "1800000000.001235".into(),
    };
    for signal in [Signal::Term, Signal::Kill] {
        verified_signal(&id, 9001, signal, read, send, &|| false).unwrap();
        assert_eq!(calls.borrow().last(), Some(&(42, signal)));
    }
}
