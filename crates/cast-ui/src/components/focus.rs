use super::theme::{Theme, readable};
use gpui::{Div, div, prelude::*, px, rgb};

/// The opaque 1 px surround keeps the 2 px stroke legible over glass,
/// wallpaper and animated hover fills without making the whole row opaque.
pub(super) fn stroke(theme: &Theme, surface: u32) -> Div {
    div()
        .w(px(4.))
        .flex_shrink_0()
        .border_1()
        .border_color(rgb(surface))
        .bg(rgb(theme.focus_on(surface)))
}

pub(super) fn mark(theme: &Theme, surface: u32) -> Div {
    stroke(theme, surface)
        .absolute()
        .left(px(3.))
        .top(px(6.))
        .bottom(px(6.))
        .rounded(px(2.))
}

struct Choice {
    fill: u32,
    text: u32,
    outline: Option<(u8, u32)>,
}

fn choice_style(theme: &Theme, selected: bool, today: bool) -> Choice {
    let fill = if selected { theme.accent } else { theme.bg };
    Choice {
        fill,
        text: readable(if selected { 0xffffff } else { theme.text }, fill),
        outline: (selected || today).then(|| (if selected { 2 } else { 1 }, theme.focus_on(fill))),
    }
}

/// Inset the outline so toggling a chip cannot reflow the surrounding choices.
pub(super) fn choice(theme: &Theme, selected: bool, today: bool, radius: f32) -> Div {
    let style = choice_style(theme, selected, today);
    div()
        .rounded(px(radius))
        .bg(rgb(style.fill))
        .text_xs()
        .text_color(rgb(style.text))
        .when_some(style.outline, |d, (width, color)| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius))
                    .when(width == 1, |d| d.border_1())
                    .when(width == 2, |d| d.border_2())
                    .border_color(rgb(color)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_selection_survives_identical_fills() {
        for id in ["dark", "light"] {
            let mut theme = Theme::resolve(id, None);
            theme.accent = theme.bg;
            let idle = choice_style(&theme, false, false);
            let selected = choice_style(&theme, true, false);
            assert_eq!(idle.fill, selected.fill);
            assert_eq!(idle.outline, None);
            assert_eq!(selected.outline, Some((2, theme.focus_on(selected.fill))));
            assert_eq!(readable(selected.text, selected.fill), selected.text);
        }
    }

    #[test]
    fn choice_selection_takes_priority_over_today() {
        let theme = Theme::resolve("dark", None);
        let today = choice_style(&theme, false, true);
        let selected_today = choice_style(&theme, true, true);
        assert_eq!(today.outline, Some((1, theme.focus_on(today.fill))));
        assert_eq!(
            selected_today.outline,
            Some((2, theme.focus_on(theme.accent)))
        );
        assert_eq!(
            selected_today.outline,
            choice_style(&theme, true, false).outline
        );
    }
}
