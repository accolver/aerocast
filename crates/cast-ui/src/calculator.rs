use super::theme;
use cast_protocol::{IconSpec, ListItem};
use gpui::{FontWeight, HighlightStyle, SharedString, StyledText, rgb};

pub(super) fn accent(item: &ListItem) -> Option<u32> {
    if matches!(
        item.stable_key.plugin_id(),
        Some("builtin.calc" | "builtin.math" | "builtin.calc-history")
    ) && let IconSpec::Badge { text, accent } = &item.icon
        && text == "="
    {
        return theme::color(accent);
    }
    None
}

pub(super) fn expression(text: String, accent: Option<u32>, background: u32) -> StyledText {
    let Some(accent) = accent else {
        return StyledText::new(SharedString::from(text));
    };
    let color = theme::readable(accent, background);
    let highlights = text
        .char_indices()
        .filter_map(|(i, c)| {
            "+-*/^%=()×÷−".contains(c).then_some((
                i..i + c.len_utf8(),
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            ))
        })
        .collect::<Vec<_>>();
    StyledText::new(SharedString::from(text)).with_highlights(highlights)
}
