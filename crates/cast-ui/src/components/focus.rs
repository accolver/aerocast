use super::theme::Theme;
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
