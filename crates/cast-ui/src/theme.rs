use super::UiMailbox;
use cast_protocol::appearance;
pub(super) use cast_protocol::appearance::color;
use gpui::WindowBackgroundAppearance;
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
    pub opacity: u8,
    pub glass: bool,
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
        let [bg, text, muted, border, panel, selection, accent] = appearance::lookup(name).colors;
        let get = |key: &str| prefs.and_then(|p| p.get(key)).map(String::as_str);
        let pick = |key, fallback| get(key).and_then(color).unwrap_or(fallback);
        let bg = pick("background", bg);
        let text = readable(pick("text", text), bg);
        let selection = pick("selection", selection);
        let glass = get("glass") == Some("on");
        Self {
            glass,
            opacity: get("opacity")
                .and_then(appearance::opacity)
                .unwrap_or(if glass { 70 } else { 100 }),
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

    pub fn row_height(&self) -> f32 {
        (self.size * 1.5).max(22.) + 2. * self.padding + 2.
    }

    pub fn window_background(&self) -> WindowBackgroundAppearance {
        if self.glass {
            WindowBackgroundAppearance::Blurred
        } else if self.opacity < 100 {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }

    pub fn surface(&self) -> gpui::Rgba {
        gpui::rgba((self.bg << 8) | (u32::from(self.opacity) * 255 / 100))
    }

    pub fn translucent_panel(&self) -> gpui::Rgba {
        let alpha = if self.opacity < 100 { 0x59 } else { 0xff };
        gpui::rgba((self.panel << 8) | alpha)
    }

    pub fn translucent_selection(&self) -> gpui::Rgba {
        let alpha = if self.opacity < 100 { 0xb8 } else { 0xff };
        gpui::rgba((self.selection << 8) | alpha)
    }

    pub fn effective_panel(&self) -> u32 {
        if self.opacity < 100 {
            blend(self.panel, self.bg, 0x59)
        } else {
            self.panel
        }
    }

    pub fn effective_selection(&self) -> u32 {
        if self.opacity < 100 {
            blend(self.selection, self.bg, 0xb8)
        } else {
            self.selection
        }
    }

    pub fn fade_stop(&self) -> gpui::Rgba {
        let alpha = if self.opacity < 100 {
            (u32::from(self.opacity) * 255 / 100) / 2
        } else {
            0xff
        };
        gpui::rgba((self.bg << 8) | alpha)
    }
}

fn blend(fg: u32, bg: u32, alpha: u32) -> u32 {
    let mix = |shift: u32| {
        let f = (fg >> shift) & 0xff;
        let b = (bg >> shift) & 0xff;
        ((f * alpha + b * (255 - alpha) + 127) / 255) << shift
    };
    mix(16) | mix(8) | mix(0)
}

impl UiMailbox {
    /// Called with the active config at startup and after a successful reload.
    pub fn set_theme(&self, name: &str, preferences: Option<&BTreeMap<String, String>>) {
        let theme = Theme::resolve(name, preferences);
        let mut state = self.latest.lock().expect("mailbox lock");
        if state.theme != theme {
            state.theme = theme;
            state.revision = state.revision.wrapping_add(1);
            state.wake();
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
        assert!(theme.row_height() < Theme::resolve("dark", None).row_height());
        mb.set_theme("forest", None);
        assert_eq!(mb.latest.lock().unwrap().theme.accent, 0x62ddb3);
    }

    #[test]
    fn window_material_uses_only_background_alpha() {
        let mut prefs = BTreeMap::from([("opacity".into(), "75".into())]);
        let theme = Theme::resolve("tokyo-night", Some(&prefs));
        assert_eq!(theme.bg, 0x1a1b26);
        assert_eq!(
            theme.window_background(),
            WindowBackgroundAppearance::Transparent
        );
        assert!((theme.surface().a - 0.75).abs() < 0.005);
        prefs.insert("glass".into(), "on".into());
        let theme = Theme::resolve("catppuccin-latte", Some(&prefs));
        assert_eq!(
            theme.window_background(),
            WindowBackgroundAppearance::Blurred
        );
        assert_eq!(theme.opacity, 75);
        prefs.clear();
        prefs.insert("glass".into(), "on".into());
        let glass_default = Theme::resolve("tokyo-night", Some(&prefs));
        assert_eq!(glass_default.opacity, 70);
        assert_eq!(
            glass_default.window_background(),
            WindowBackgroundAppearance::Blurred
        );
        assert!(glass_default.translucent_panel().a < 0.5);
        assert!(glass_default.fade_stop().a < 0.5);
        prefs.clear();
        prefs.insert("opacity".into(), "0".into());
        let opaque = Theme::resolve("nord", Some(&prefs));
        assert_eq!(
            opaque.window_background(),
            WindowBackgroundAppearance::Opaque
        );
        assert_eq!(opaque.translucent_panel().a, 1.0);
        assert_eq!(opaque.fade_stop().a, 1.0);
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
        // Translucent light panel over dark bg keeps light readable text instead of flipping to black.
        let mixed = Theme::resolve(
            "dark",
            Some(&BTreeMap::from([
                ("glass".into(), "on".into()),
                ("background".into(), "#101014".into()),
                ("panel".into(), "#ffffff".into()),
            ])),
        );
        assert_eq!(readable(mixed.text, mixed.panel), 0);
        assert_eq!(readable(mixed.text, mixed.effective_panel()), mixed.text);
    }
}
