use super::*;

impl Appearance {
    pub(super) fn window_controls(
        &self,
        matches: impl Fn(&str) -> bool,
        mut push: impl FnMut(&str, &str, &str, String, Vec<ActionNode>),
    ) {
        let get = |key: &str| self.prefs.get(key).map(String::as_str);
        let mut toggle = |key: &str, title: &str, hint: &str| {
            if matches(&format!("appearance {}", title.to_lowercase())) {
                let (current, next, label) = if get(key) == Some("on") {
                    ("On", "off", "Turn Off")
                } else {
                    ("Off", "on", "Turn On")
                };
                push(
                    key,
                    title,
                    hint,
                    current.into(),
                    vec![action(&format!("{key}:{next}"), label)],
                );
            }
        };
        toggle(
            "follow-system",
            "Follow System",
            "Switch themes with your device’s light or dark mode.",
        );
        toggle(
            "compact-favorites",
            "Show Favorites in Compact Mode",
            "Show pinned commands before you type.",
        );
        for (key, title, light) in [
            ("light-theme", "Light Theme", true),
            ("dark-theme", "Dark Theme", false),
        ] {
            let choices = PRESETS
                .iter()
                .filter(|p| {
                    p.light == light
                        && matches(
                            &format!("appearance {title} {} {}", p.name, p.id).to_lowercase(),
                        )
                })
                .map(|p| action(&format!("{key}:{}", p.id), p.name))
                .collect();
            push(
                key,
                title,
                "Used when Follow System is on.",
                appearance::system_preset(&self.prefs, light).name.into(),
                choices,
            );
        }
        for (key, title, hint, default, choices) in [
            (
                "window-mode",
                "Window Mode",
                "Compact opens with just search or your favorites.",
                "Expanded",
                &["Expanded", "Compact"][..],
            ),
            (
                "interface-size",
                "Interface Size",
                "Adjust the window and text together.",
                "Medium",
                &["Small", "Medium", "Large"][..],
            ),
        ] {
            let current = choices
                .iter()
                .copied()
                .find(|v| get(key).is_some_and(|s| s.eq_ignore_ascii_case(v)))
                .unwrap_or(default);
            let actions = choices
                .iter()
                .filter(|v| matches(&format!("appearance {title} {v}").to_lowercase()))
                .map(|v| action(&format!("{key}:{}", v.to_lowercase()), v))
                .collect();
            push(key, title, hint, current.into(), actions);
        }
    }
}

#[test]
fn appearance_controls_round_trip_and_reject_wrong_palette() {
    use cast_platform::OsProfile;
    let mut doc = DocumentMut::new();
    let mut config = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
    for (query, field, value, display) in [
        ("follow system", "follow-system", "on", "On"),
        (
            "light theme tokyo day",
            "light-theme",
            "tokyo-day",
            "Tokyo Day",
        ),
        ("dark theme forest", "dark-theme", "forest", "Forest"),
        ("window mode compact", "window-mode", "compact", "Compact"),
        ("compact favorites", "compact-favorites", "on", "On"),
        ("interface size large", "interface-size", "large", "Large"),
    ] {
        let setting = format!("theme.{field}");
        let rows = Appearance::new(&config).rows(query);
        let row = rows
            .iter()
            .find(|r| r.payload["setting"] == setting)
            .unwrap();
        assert_eq!(row.actions[0].id.0, format!("{field}:{value}"));
        themes::apply(&mut doc, "linux", field, value).unwrap();
        config = AeroCastConfig::parse_for_profile(&doc.to_string(), OsProfile::LinuxX11).unwrap();
        let rows = Appearance::new(&config).rows("");
        assert!(
            rows.iter()
                .any(|r| r.payload["setting"] == setting && r.payload["current"] == display)
        );
    }
    assert!(themes::apply(&mut doc, "linux", "dark-theme", "light").is_err());
    themes::apply(&mut doc, "linux", "preset", "rust").unwrap();
    assert_eq!(
        doc["plugins"][themes::ID]["preferences"]["follow-system"].as_str(),
        Some("off")
    );
}
