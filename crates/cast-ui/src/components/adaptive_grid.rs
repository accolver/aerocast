use cast_protocol::{IconSpec, ListItem};
use gpui::{Div, Rgba, SharedString, div, prelude::*, px};

pub(super) struct Labels<'a> {
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub detail: Option<&'a str>,
}

impl<'a> Labels<'a> {
    pub fn new(item: &'a ListItem) -> Self {
        // Only split swatches whose actual color matches the displayed value.
        if let IconSpec::Badge { text, accent } = &item.icon
            && text == "■"
            && item.subtitle.is_some()
            && let Some((name, hex)) = item.title.rsplit_once(" · ")
            && hex.eq_ignore_ascii_case(accent)
            && hex.starts_with('#')
            && hex.len() == 7
            && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Self {
                title: name,
                subtitle: Some(hex),
                detail: item.subtitle.as_deref(),
            };
        }
        Self {
            title: &item.title,
            subtitle: item.subtitle.as_deref(),
            detail: None,
        }
    }
}

pub(super) const PADDING: f32 = 8.;
pub(super) const GAP: f32 = 4.;

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub font: f32,
    pub line: f32,
    pub tile: f32,
}

impl Metrics {
    pub fn new(cols: usize, size: f32, lines: usize) -> Self {
        let font = (size * 0.75).max(12.);
        let line = (font * 1.5).ceil();
        let content = super::vector_icons::GRID_ICON_SIZE + (line + GAP) * lines as f32;
        let minimum = if cols <= 4 { 96. } else { 84. };
        Self {
            font,
            line,
            tile: (content + 2. * (PADDING + 1.)).max(minimum),
        }
    }

    pub fn label(self, text: &str, color: Rgba) -> Div {
        div()
            .w_full()
            .flex_shrink_0()
            .h(px(self.line))
            .flex()
            .justify_center()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(self.font))
                    .line_height(px(self.line))
                    .text_color(color)
                    .child(SharedString::from(text.to_owned())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cast_protocol::{IconSpec, ItemId, ListItem, StableCommandKey};

    #[test]
    fn picker_keeps_full_hex_separate_from_name_and_selected_conversions() {
        let mut item = ListItem {
            id: ItemId("sky".into()),
            stable_key: StableCommandKey::new("builtin.dev", "color-picker"),
            title: "Sky Blue · #87CEEB".into(),
            subtitle: Some("rgb(135, 206, 235) · hsl(197, 71%, 73%)".into()),
            icon: IconSpec::Badge {
                text: "■".into(),
                accent: "#87CEEB".into(),
            },
            accessories: vec![],
            actions: vec![],
        };
        let labels = Labels::new(&item);
        assert_eq!(labels.title, "Sky Blue");
        assert_eq!(labels.subtitle, Some("#87CEEB"));
        assert_eq!(labels.detail, item.subtitle.as_deref());
        item.icon = IconSpec::Emoji("x".into());
        let labels = Labels::new(&item);
        assert_eq!(labels.title, item.title);
        assert_eq!(labels.subtitle, item.subtitle.as_deref());
        assert_eq!(labels.detail, None);
    }

    #[test]
    fn labels_fit_with_swatch_padding_and_borders_at_every_setting() {
        for scale in [0.9, 1., 1.125] {
            for base in 13..=19 {
                let size = base as f32 * scale;
                let line = (size * 0.75).max(12.) * 1.5;
                for cols in 2..=8 {
                    for lines in 1..=3 {
                        let metrics = Metrics::new(cols, size, lines);
                        let available = metrics.tile - 36. - 18. - 4. * lines as f32;
                        assert!(metrics.line >= line);
                        assert!(
                            available >= metrics.line * lines as f32,
                            "{cols} columns, {size}px: {available}px for {lines} lines of {line}px"
                        );
                    }
                }
            }
        }
    }
}
