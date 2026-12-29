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
    Hover {
        row,
        id: id.into(),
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
