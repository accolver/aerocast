use super::vector_icons::{GRID_METRICS, IconMetrics, LIST_METRICS};
use cast_protocol::{IconSpec, ListItem, ListSection};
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
const GAP: f32 = 4.;

pub(super) fn movement(key: &str, cols: i32) -> Option<i32> {
    Some(match key {
        "right" => 1,
        "left" => -1,
        "down" => cols,
        "up" => -cols,
        "pagedown" => 3 * cols,
        "pageup" => -3 * cols,
        _ => return None,
    })
}

pub(super) fn selected_detail(sections: &[ListSection], index: Option<usize>) -> Option<String> {
    let labels = Labels::new(super::results::item_at(sections, index?)?);
    Some(format!("{} · {}", labels.subtitle?, labels.detail?))
}

pub(super) struct Row {
    pub height: f32,
    pub heading: f32,
    pub tile: f32,
    pub padding: f32,
    pub gap: f32,
    pub icon: IconMetrics,
}

#[derive(Clone, Copy)]
pub(super) struct Metrics {
    pub font: f32,
    pub line: f32,
    pub tile: f32,
}

impl Metrics {
    // A section starts in the same virtual slot as any other row. Pay for its
    // heading locally with the compact icon, tighter padding and a smaller gutter.
    pub fn row(self, header: bool) -> Row {
        let height = self.tile + 10.;
        let heading = if header { self.line + 2. } else { 0. };
        let gutter = if header { 6. } else { 10. };
        Row {
            height,
            heading,
            tile: height - gutter - heading,
            padding: if header { PADDING / 2. } else { PADDING },
            gap: if header { GAP / 2. } else { GAP },
            icon: if header { LIST_METRICS } else { GRID_METRICS },
        }
    }

    pub fn new(cols: usize, size: f32, lines: usize) -> Self {
        let font = (size * 0.75).max(12.);
        let line = (font * 1.5).ceil();
        let content = GRID_METRICS.box_size + (line + GAP) * lines as f32;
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
    fn grid_down_right_updates_selected_detail_across_sections() {
        let sections = [0..5, 5..12].map(|range| ListSection {
            title: Some("Palette".into()),
            items: range
                .map(|n| ListItem {
                    id: ItemId(n.to_string()),
                    stable_key: StableCommandKey::new("builtin.dev", "color-picker"),
                    title: format!("Blue · #{n:06X}"),
                    subtitle: Some(format!("rgb(0, 0, {n}) · hsl(240, 100%, 1%)")),
                    icon: IconSpec::Badge {
                        text: "■".into(),
                        accent: format!("#{n:06X}"),
                    },
                    accessories: vec![],
                    actions: vec![],
                })
                .collect(),
        });
        let mut index = 0;
        for (key, expected) in [("down", 5), ("right", 6)] {
            index += movement(key, 5).unwrap();
            let selected = Some(index as usize);
            let layout = crate::results::Layout::new(&sections, 5, selected);
            assert_eq!(layout.selected, Some(1));
            let row = layout.row(layout.selected.unwrap(), &sections).unwrap();
            assert!(row.header);
            assert_eq!(row.absolute, 5);
            assert!(!layout.row(2, &sections).unwrap().header);
            assert_eq!(
                selected_detail(&sections, selected),
                Some(format!(
                    "#00000{expected} · rgb(0, 0, {expected}) · hsl(240, 100%, 1%)"
                ))
            );
        }
        assert_eq!(selected_detail(&sections, None), None);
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
                        assert!(metrics.line >= line);
                        let plain = metrics.row(false);
                        for header in [false, true] {
                            let row = metrics.row(header);
                            assert_eq!(row.height, plain.height, "heading tax at {size}px");
                            assert_eq!(row.height, metrics.tile + 10.);
                            assert!(row.heading + row.tile + 6. <= row.height);
                            if header {
                                assert!(row.heading >= metrics.line + 2.);
                            } else {
                                assert_eq!(row.tile, plain.tile);
                                assert_eq!(row.heading, 0.);
                            }
                            let content =
                                row.icon.box_size + (metrics.line + row.gap) * lines as f32;
                            assert!(row.tile >= content + 2. * (row.padding + 1.));
                        }
                    }
                }
            }
        }
    }
}
