use gpui::{
    Animation, AnimationExt, App, Div, IntoElement, RenderOnce, Rgba, SharedString,
    SpringAnimation, SpringConfig, Stateful, StatefulInteractiveElement, Styled, Window,
};
use std::time::Duration;

pub(super) fn sync_preference(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let reduce =
        objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    // Without a platform preference, leave nonessential motion off.
    #[cfg(not(target_os = "macos"))]
    let reduce = true;
    cx.set_reduce_motion(reduce);
}

pub(super) fn menu_open(
    menu: impl IntoElement + Styled + 'static,
    id: impl Into<gpui::ElementId>,
) -> impl IntoElement {
    menu.with_animation(
        id,
        Animation::new(Duration::from_millis(150)).with_easing(|t| 1.0 - (1.0 - t).powi(3)),
        |menu, progress| menu.opacity(0.82 + 0.18 * progress),
    )
}

pub(super) fn toast_opacity(progress: f32) -> f32 {
    let t = progress.clamp(0.0, 1.0);
    if t <= 0.0 || t >= 1.0 {
        0.0
    } else if t < 0.06 {
        let u = t / 0.06;
        1.0 - (1.0 - u).powi(3)
    } else if t > 0.92 {
        let u = (t - 0.92) / 0.08;
        (1.0 - u.powi(2)).max(0.0)
    } else {
        1.0
    }
}

pub(super) fn toast(
    el: impl IntoElement + Styled + 'static,
    id: impl Into<gpui::ElementId>,
) -> impl IntoElement {
    el.with_animation(
        id,
        Animation::new(Duration::from_millis(3_000)),
        |el, progress| el.opacity(toast_opacity(progress)),
    )
}

pub(super) fn hover_fill(base: Rgba, over: Rgba, progress: f32) -> Rgba {
    if progress <= 0.0 {
        return base;
    }
    if progress >= 1.0 {
        return over;
    }
    let t = progress;
    Rgba {
        r: base.r + (over.r - base.r) * t,
        g: base.g + (over.g - base.g) * t,
        b: base.b + (over.b - base.b) * t,
        a: base.a + (over.a - base.a) * t,
    }
}

#[derive(IntoElement)]
pub(super) struct Hover {
    row: Stateful<Div>,
    id: SharedString,
    base: Rgba,
    over: Rgba,
}

pub(super) fn hover(
    row: Stateful<Div>,
    id: impl Into<SharedString>,
    base: Rgba,
    over: Rgba,
) -> Hover {
    // The spring wraps the row, so its ID is also part of the descendant's
    // AccessKit node ID. Follow the row across filtering and sorting.
    let id = gpui::Element::id(&row)
        .map(|key| SharedString::from(format!("spring:{key}")))
        .unwrap_or_else(|| id.into());
    Hover {
        row,
        id,
        base,
        over,
    }
}

impl RenderOnce for Hover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            row,
            id,
            base,
            over,
        } = self;
        let hovered = window.use_keyed_state(format!("hover:{id}"), cx, |_, _| false);
        let target = if *hovered.read(cx) { 1.0 } else { 0.0 };
        row.on_hover(move |inside, _, cx| {
            hovered.update(cx, |current, cx| {
                *current = *inside;
                cx.notify();
            });
        })
        .with_spring(
            id,
            SpringAnimation::new(SpringConfig::new(3_600.0, 120.0, 1.0))
                .to(target)
                .with_epsilon(0.01),
            move |row, value| row.bg(hover_fill(base, over, value)),
        )
    }
}

#[cfg(test)]
#[test]
fn accessibility_hover_ancestor_survives_reordering() {
    let key = |name: &'static str, index| {
        let fill = gpui::rgb(0);
        hover(gpui::div().id(name), format!("row-{index}"), fill, fill).id
    };
    use gpui::InteractiveElement;
    assert_eq!(key("action-open", 2), key("action-open", 0));
    assert_ne!(key("setting-theme", 0), key("setting-font", 0));
}

#[cfg(test)]
mod tests {
    use super::toast_opacity;

    #[test]
    fn toast_fades_in_holds_and_fades_out() {
        assert_eq!(toast_opacity(0.0), 0.0);
        assert!(toast_opacity(0.03) > 0.0 && toast_opacity(0.03) < 1.0);
        assert_eq!(toast_opacity(0.5), 1.0);
        assert!(toast_opacity(0.96) > 0.0 && toast_opacity(0.96) < 1.0);
        assert_eq!(toast_opacity(1.0), 0.0);
    }
}
