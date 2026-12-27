use cast_config::{AeroCastConfig, default_excluded_apps};
use cast_platform::OsProfile::*;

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
