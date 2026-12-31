use cast_config::{AeroCastConfig, default_excluded_apps};
use cast_platform::OsProfile::*;

#[test]
fn malformed_privacy_settings_never_fall_back_to_permissive_defaults() {
    for line in [
        "clipboard=false",
        "clipboard.enabled='false'",
        "clipboard.allow-unknown-source=0",
        "clipboard.allow-apps=[1]",
        "clipboard.excluded-apps=['secret',false]",
        "clipboard.max-items='100'",
        "clipboard.default-action=1",
        "clipboard.allow-unknown-sources=true",
        "os.linux.clipboard=5",
        "os.linux.clipboard.use-default-excluded-apps=0",
        "os.linux.clipboard.excluded-apps=[' ']",
    ] {
        assert!(
            AeroCastConfig::parse_for_profile(line, LinuxX11).is_err(),
            "{line}"
        );
    }
}

#[test]
fn explicit_duplicate_exclusions_survive_defaults_off() {
    let cfg=AeroCastConfig::parse_for_profile("[clipboard]\nexcluded-apps=['Bitwarden']\n[os.linux.clipboard]\nuse-default-excluded-apps=false",LinuxX11).unwrap();
    assert_eq!(cfg.clipboard.excluded_apps, ["bitwarden"]);
}

#[test]
fn history_is_opt_in() {
    assert!(!AeroCastConfig::default_for_profile(Macos).clipboard.enabled);
    assert!(
        !AeroCastConfig::default_for_profile(Windows)
            .clipboard
            .enabled
    );
    assert!(
        !AeroCastConfig::parse_for_profile("", LinuxX11)
            .unwrap()
            .clipboard
            .enabled
    );
}

#[test]
fn windows_overlay_keeps_default_and_custom_exclusions_unless_explicitly_allowed() {
    let cfg = AeroCastConfig::parse_for_profile(
        "[clipboard]\nexcluded-apps=['Custom.exe']\n[os.windows.clipboard]\nenabled=true\nallow-apps=['KEEPASS.EXE']",
        Windows,
    )
    .unwrap();
    assert!(cfg.clipboard.enabled);
    assert!(!cfg.clipboard.excluded_apps.contains(&"keepass.exe".into()));
    for app in [
        "custom.exe",
        "keepassxc.exe",
        "protonpass.exe",
        "bitwarden.exe",
    ] {
        assert!(cfg.clipboard.excluded_apps.contains(&app.into()));
    }
}

#[test]
fn retention_is_applied_and_invalid_values_fail_closed() {
    let parse = |v: &str| {
        AeroCastConfig::parse_for_profile(&format!("[clipboard]\nretention-days={v}"), LinuxX11)
    };
    assert_eq!(parse("2").unwrap().clipboard.retention_days, 2);
    for bad in ["0", "-1", "4294967296", "'never'"] {
        assert!(parse(bad).is_err());
    }
}

#[test]
fn password_manager_aliases_cover_linux_windows_and_mac() {
    for (os, name) in [
        (LinuxX11, "com.apple.passwords"),
        (LinuxWaylandLayerShell, "me.proton.pass.electron"),
        (Windows, "passwords.exe"),
        (Macos, "com.agilebits.onepassword7"),
    ] {
        assert!(default_excluded_apps(os).contains(&name.into()), "{name}");
    }
}
