use cast_config::AeroCastConfig;
use cast_platform::{MockPlatformBackend, OsProfile};
use cast_plugins_builtin::default_builtin_plugins;
use std::sync::Arc;

#[test]
fn system_catalog_is_complete_and_dangerous_commands_fail_closed() {
    let provider = default_builtin_plugins(
        Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Macos),
            ..Default::default()
        }),
        AeroCastConfig::default_for_profile(OsProfile::Macos),
    )
    .into_iter()
    .find(|p| p.manifest().id.as_str() == "builtin.system")
    .unwrap();
    let entries = provider.root_items();
    for id in [
        "lock",
        "sleep",
        "empty-trash",
        "dark-mode",
        "audio-input",
        "audio-output",
        "volume",
        "processes",
        "reload-config",
        "open-config",
        "restart",
        "export-diagnostics",
        "doctor",
    ] {
        let row = entries
            .iter()
            .find(|e| e.stable_key.command_id() == Some(id))
            .unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(row.actions[0].id.0, "run");
        assert_ne!(row.actions[0].title, "Run");
        assert!(row.actions[1..].iter().all(|a| {
            !a.destructive && a.id.0 != "run" && a.shortcut.as_deref() != Some("Enter")
        }), "{id} has an unsafe secondary action");
        assert_eq!(
            row.actions[0].destructive,
            matches!(id, "sleep" | "empty-trash" | "restart"),
            "{id}"
        );
    }
}

#[test]
fn windows_offers_confirmed_app_choices_and_hands_device_selection_to_sound_settings() {
    use cast_plugin_api::PluginActionOutcome;
    use cast_plugins_builtin::system::{Command, command};

    let provider = default_builtin_plugins(
        Arc::new(MockPlatformBackend {
            profile: Some(OsProfile::Windows),
            ..Default::default()
        }),
        AeroCastConfig::default_for_profile(OsProfile::Windows),
    )
    .into_iter()
    .find(|p| p.manifest().id.as_str() == "builtin.system")
    .unwrap();
    let entries = provider.root_items();
    let row = |id: &str| {
        entries
            .iter()
            .find(|e| e.stable_key.command_id() == Some(id))
            .unwrap()
    };
    let chooser = row("processes");
    let subtitle = chooser.subtitle.as_deref().unwrap();
    assert!(subtitle.contains("force quit") && !subtitle.contains("SIG"));
    assert_eq!(chooser.actions.len(), 1);
    assert_eq!(chooser.actions[0].title, "Choose App to Quit");
    assert_eq!(chooser.actions[0].id.0, "run");
    assert!(!chooser.actions[0].destructive);
    assert_eq!(command("processes"), Some(Command::Processes));
    for id in ["audio-input", "audio-output"] {
        let entry = row(id);
        assert!(
            entry
                .subtitle
                .as_deref()
                .unwrap()
                .contains("Sound settings")
        );
        let action = &entry.actions[0];
        assert_eq!(action.title, "Open Sound Settings");
        assert_eq!(action.shortcut.as_deref(), Some("Enter"));
        assert!(entry.actions[1..].iter().all(|a| a.id != action.id));
        let execute = |cancel| {
            provider.execute_cancellable(
                &entry.stable_key,
                &action.id.0,
                &entry.payload,
                None,
                &|| cancel,
            )
        };
        assert!(
            matches!(execute(false), PluginActionOutcome::OpenTarget { target, .. }
            if target == "ms-settings:sound")
        );
        assert!(matches!(execute(true), PluginActionOutcome::Error(_)));
    }
}

#[test]
fn trash_does_not_run_via_secondary_activation_or_cancel() {
    use cast_platform::{BackendCapabilities, SimInstant, SimWallTime};
    use cast_protocol::{ConfirmFocus, UiIntent, ViewNode};
    let config = AeroCastConfig::default_for_profile(OsProfile::Macos);
    let p = default_builtin_plugins(Arc::new(MockPlatformBackend::default()), config.clone())
        .into_iter()
        .find(|p| p.manifest().id.as_str() == "builtin.system")
        .unwrap();
    let mut s = cast_core::LauncherState::new(config, BackendCapabilities::empty());
    s.configure_plugins(vec![p.manifest()], &Default::default())
        .unwrap();
    s.set_plugin_entries(&p.manifest().id, p.root_items(), SimWallTime(0))
        .unwrap();
    s.show(None, SimInstant(0), SimWallTime(0));
    let session_id = s.snapshot().session_id.unwrap();
    let Some(ViewNode::List {
        frame_id, sections, ..
    }) = s.snapshot().active_view
    else {
        panic!()
    };
    let row = sections
        .iter()
        .flat_map(|s| &s.items)
        .find(|i| i.title == "Empty Trash")
        .expect("missing trash");
    let unbound = UiIntent::ActivateSecondary {
        session_id,
        frame_id,
        target_item_id: row.id.clone(),
    };
    assert!(
        s.handle_intent(unbound, SimInstant(1), SimWallTime(0))
            .is_empty()
    );
    assert!(s.snapshot().confirmation.is_none());
    let activate = UiIntent::Activate {
        session_id,
        frame_id,
        target_item_id: row.id.clone(),
        action_id: row.actions[0].id.clone(),
    };
    assert!(
        s.handle_intent(activate.clone(), SimInstant(1), SimWallTime(0))
            .is_empty()
    );
    let c = s.snapshot().confirmation.unwrap();
    assert!(c.destructive);
    assert_eq!(c.focus, ConfirmFocus::Cancel);
    assert!(
        s.handle_intent(activate, SimInstant(20), SimWallTime(0))
            .is_empty()
    );
    assert!(
        s.handle_intent(
            UiIntent::ConfirmationCancel {
                session_id,
                confirm_gen: c.confirm_gen
            },
            SimInstant(40),
            SimWallTime(0)
        )
        .is_empty()
    );
    assert!(
        s.handle_intent(
            UiIntent::ConfirmationConfirm {
                session_id,
                confirm_gen: c.confirm_gen
            },
            SimInstant(800),
            SimWallTime(0)
        )
        .is_empty()
    );
}
