use super::UiMailbox;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Theme {
    pub bg: u32,
    pub text: u32,
    pub muted: u32,
    pub border: u32,
    pub panel: u32,
    pub selection: u32,
    pub accent: u32,
    pub error: u32,
    pub family: Option<String>,
    pub size: f32,
    pub padding: f32,
}

pub(super) fn color(s: &str) -> Option<u32> {
    let digits = s.strip_prefix('#')?;
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

fn luminance(c: u32) -> f32 {
    let linear = |shift: u32| {
        let v = ((c >> shift) & 255) as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
}

pub(super) fn readable(fg: u32, bg: u32) -> u32 {
    let a = luminance(fg) + 0.05;
    let b = luminance(bg) + 0.05;
    if a.max(b) >= 4.5 * a.min(b) {
        fg
    } else if b * b > 1.05 * 0.05 {
        0
    } else {
        0xffffff
    }
}

impl Theme {
    pub fn resolve(name: &str, prefs: Option<&BTreeMap<String, String>>) -> Self {
        // background, foreground, secondary, divider, raised, selected, accent
        let [bg, text, muted, border, panel, selection, accent] = match name {
            "light" => [
                0xf8f9fc, 0x172341, 0x455574, 0xc8d2e5, 0xeff3fb, 0xdbe7fe, 0x2453ae,
            ],
            "forest" => [
                0x101f1d, 0xe6faf1, 0xa3c8bc, 0x32534c, 0x182e2a, 0x22453d, 0x62ddb3,
            ],
            "plum" => [
                0x211825, 0xfff2ff, 0xd0b4cf, 0x503750, 0x302134, 0x482f4b, 0xe0aeff,
            ],
            _ => [
                0x14161c, 0xf1f5f9, 0x94a3b8, 0x2b2f3a, 0x1b1e28, 0x252b3b, 0x312e81,
            ],
        };
        let get = |key: &str| prefs.and_then(|p| p.get(key)).map(String::as_str);
        let pick = |key, fallback| get(key).and_then(color).unwrap_or(fallback);
        let bg = pick("background", bg);
        let text = readable(pick("text", text), bg);
        let selection = pick("selection", selection);
        Self {
            bg,
            text,
            muted: readable(pick("muted", muted), bg),
            border: pick("border", border),
            panel: pick("panel", panel),
            selection: if selection == bg { text } else { selection },
            accent: pick("accent", accent),
            error: readable(
                if luminance(bg) > 0.4 {
                    0xaf1733
                } else {
                    0xff9292
                },
                bg,
            ),
            family: get("font")
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 80
                        && !s.chars().any(char::is_control)
                        && !s.eq_ignore_ascii_case("system")
                })
                .map(str::to_owned),
            size: get("size")
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|n| (13..=19).contains(n))
                .unwrap_or(16) as f32,
            padding: match get("density") {
                Some("compact") => 3.,
                Some("spacious") => 12.,
                _ => 8.,
            },
        }
    }

    pub fn visible_rows(&self, titled: bool) -> usize {
        // Reserve the search field, footer, list insets and one section title.
        let available =
            super::OVERLAY_HEIGHT - 65. - 2.5 * self.size - if titled { 26. } else { 0. };
        (available / ((self.size * 1.5).max(22.) + 2. * self.padding + 2.))
            .floor()
            .max(1.) as usize
    }
}

impl UiMailbox {
    /// Called with the active config at startup and after a successful reload.
    pub fn set_theme(&self, name: &str, preferences: Option<&BTreeMap<String, String>>) {
        let theme = Theme::resolve(name, preferences);
        let mut state = self.latest.lock().expect("mailbox lock");
        if state.theme != theme {
            state.theme = theme;
            state.revision = state.revision.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_overrides_are_applied_on_reload() {
        let mb = UiMailbox::new(cast_protocol::UiSnapshot::hidden(0), |_| {});
        let prefs = BTreeMap::from([
            ("font".into(), "IBM Plex Sans".into()),
            ("density".into(), "compact".into()),
            ("accent".into(), "#abcdef".into()),
        ]);
        mb.set_theme("light", Some(&prefs));
        assert!(mb.changed_since(0).is_some());
        let theme = mb.latest.lock().unwrap().theme.clone();
        assert_eq!(theme.bg, 0xf8f9fc);
        assert_eq!(theme.accent, 0xabcdef);
        assert_eq!(theme.family.as_deref(), Some("IBM Plex Sans"));
        assert!(theme.visible_rows(false) > Theme::resolve("dark", None).visible_rows(false));
        mb.set_theme("forest", None);
        assert_eq!(mb.latest.lock().unwrap().theme.accent, 0x62ddb3);
    }

    #[test]
    fn invalid_values_fall_back_and_text_stays_readable() {
        let prefs = BTreeMap::from([
            ("size".into(), "400".into()),
            ("accent".into(), "#+12345".into()),
        ]);
        assert_eq!(
            Theme::resolve("unknown", Some(&prefs)),
            Theme::resolve("dark", None)
        );
        assert_eq!(readable(0xffeeee, 0xffffff), 0);
        assert_eq!(readable(0x111111, 0), 0xffffff);
    }
}
