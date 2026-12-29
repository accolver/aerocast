use cast_config::AeroCastConfig;
use cast_platform::OsProfile;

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
fn linux_login_registration_requires_an_explicit_opt_in() {
    for profile in [OsProfile::LinuxX11, OsProfile::LinuxWaylandLayerShell] {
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
