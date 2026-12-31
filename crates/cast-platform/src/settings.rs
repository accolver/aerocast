//! Desktop settings routes are closed sets. The launcher and the shell adapter
//! must agree on the exact URIs; do not accept arbitrary protocol arguments.
pub struct SettingsPane {
    pub id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
    pub url: &'static str,
}

pub const INSTALLED_APPS: &str = "ms-settings:appsfeatures";

macro_rules! windows_panes {
    ($(($name:literal, $title:literal, $page:literal)),+ $(,)?) => {
        &[$(SettingsPane {
            id: concat!("settings-", $name),
            title: $title,
            keywords: &["settings", $name, $page],
            url: concat!("ms-settings:", $page),
        }),+]
    };
}

pub const WINDOWS: &[SettingsPane] = windows_panes![
    ("software-update", "Windows Update", "windowsupdate"),
    ("wifi", "Wi-Fi", "network-wifi"),
    ("bluetooth", "Bluetooth", "bluetooth"),
    ("network", "Network & Internet", "network-status"),
    ("sound", "Sound", "sound"),
    ("displays", "Display", "display"),
    ("notifications", "Notifications", "notifications"),
    ("appearance", "Colors", "colors"),
    ("keyboard", "Keyboard", "easeofaccess-keyboard"),
    ("trackpad", "Touchpad", "devices-touchpad"),
    ("mouse", "Mouse", "mousetouchpad"),
    ("battery", "Power & Battery", "powersleep"),
    ("privacy", "Privacy", "privacy"),
    ("lock-screen", "Lock Screen", "lockscreen"),
    ("users", "Other Users", "otherusers"),
    ("general", "About This PC", "about"),
    ("storage", "Storage", "storagesense"),
    ("login-items", "Startup Apps", "startupapps"),
    ("desktop-dock", "Taskbar", "taskbar"),
    ("printers", "Printers & Scanners", "printers"),
    ("date-time", "Date & Time", "dateandtime"),
    ("accessibility", "Accessibility", "easeofaccess-display"),
];

pub fn is_windows_route(target: &str) -> bool {
    target == INSTALLED_APPS || WINDOWS.iter().any(|pane| pane.url == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_builtin_windows_pages_are_accepted() {
        assert!(is_windows_route("ms-settings:network-wifi"));
        assert!(is_windows_route(INSTALLED_APPS));
        assert!(!is_windows_route("ms-settings:appsfeatures?name=example"));
        assert!(!is_windows_route("ms-settings:unknown"));
    }
}
