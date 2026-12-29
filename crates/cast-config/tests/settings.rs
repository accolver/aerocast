use cast_config::AeroCastConfig;
use cast_platform::OsProfile;

#[test]
fn keyboard_preferences_are_opt_in_and_hyper_only_changes_labels() {
    let parse = |text| AeroCastConfig::parse_for_profile(text, OsProfile::Macos);
    let defaults = parse("").unwrap().general;
    assert!(!defaults.auto_switch_input_source && !defaults.show_hyper);
    let cfg = parse("[general]\nauto-switch-input-source = true\nshow-hyper = true").unwrap();
    assert!(cfg.general.auto_switch_input_source && cfg.general.show_hyper);
    assert!(parse("[general]\nauto-switch-input-source = 'true'").is_err());
    let chord = "shift-mod-alt-ctrl-k";
    assert_eq!(cast_config::shortcut_label(chord, false), chord);
    assert_eq!(cast_config::shortcut_label(chord, true), "Hyper+K");
    assert_eq!(cast_config::shortcut_label("ctrl-alt-shift-k", true), "ctrl-alt-shift-k");
}

#[test]
fn explicit_empty_quicklinks_override_defaults() {
    let cfg = AeroCastConfig::parse_for_profile("quicklinks = []", OsProfile::Macos).unwrap();
    assert!(cfg.quicklinks.is_empty());
}

#[test]
fn desktop_and_runtime_overrides_are_applied() {
    let cfg = AeroCastConfig::parse_for_profile(
        r#"
        [general]
        show-tray-icon = false
        start-at-login = false
        [search]
        excluded-apps = ["org.demo"]
        [plugins.runtime]
        inline-timeout-ms = 55
    "#,
        OsProfile::LinuxX11,
    )
    .unwrap();
    assert!(!cfg.general.show_tray_icon);
    assert!(!cfg.general.start_at_login);
    assert_eq!(cfg.search.excluded_apps, ["org.demo"]);
    assert_eq!(cfg.plugins_runtime.inline_timeout_ms, 55);
}

#[test]
fn report_independent_errors_together() {
    let err =
        AeroCastConfig::parse_for_profile("aerogrid = false\nextensions = false", OsProfile::Macos)
            .unwrap_err();
    let message = format!("{err:?}");
    assert!(
        message.contains("aerogrid") && message.contains("extensions"),
        "{message}"
    );
}
#[test]
fn login_registration_requires_an_explicit_opt_in() {
    for profile in [
        OsProfile::Macos,
        OsProfile::LinuxX11,
        OsProfile::LinuxWaylandLayerShell,
    ] {
        assert!(
            !AeroCastConfig::default_for_profile(profile)
                .general
                .start_at_login
        );
        assert!(
            AeroCastConfig::parse_for_profile("[general]\nstart-at-login = true", profile)
                .unwrap()
                .general
                .start_at_login
        );
    }
}

#[test]
fn mac_display_selection_respects_profile_and_rejects_unknown_values() {
    let config = AeroCastConfig::parse_for_profile(
        "[general]\ndisplay = 'primary'\n[os.macos.general]\ndisplay = 'pointer'",
        OsProfile::Macos,
    )
    .unwrap();
    assert_eq!(
        config.general.display,
        cast_config::LauncherDisplay::Pointer
    );
    assert!(
        AeroCastConfig::parse_for_profile("[general]\ndisplay = 'missing'", OsProfile::Macos)
            .is_err()
    );
}
