use super::*;
use cast_protocol::DesktopSection;
use gpui::{FontWeight, MouseButton};
use std::sync::atomic::{AtomicBool, Ordering};
use theme::readable;

#[derive(Clone, Copy)]
pub enum DesktopAction {
    Open,
    Refresh,
}

#[derive(Clone)]
pub struct DesktopPanel {
    pub sections: Vec<DesktopSection>,
    pub updated: Option<String>,
    send: Arc<dyn Fn(DesktopAction) + Send + Sync>,
    closed: Arc<AtomicBool>,
}

impl DesktopPanel {
    pub fn new(send: impl Fn(DesktopAction) + Send + Sync + 'static) -> Self {
        Self {
            sections: vec![],
            updated: None,
            send: Arc::new(send),
            closed: Default::default(),
        }
    }

    pub fn closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn resume(&self) {
        self.closed.store(false, Ordering::Release);
    }
}

impl UiMailbox {
    pub fn set_desktop_panel(&self, epoch: u64, panel: Option<DesktopPanel>) {
        let mut state = self.latest.lock().unwrap();
        if state.purged || epoch != state.snapshot.lock_epoch {
            return;
        }
        if panel.as_ref().is_some_and(DesktopPanel::closed) {
            return;
        }
        if panel.is_none() && state.desktop_panel.is_none() {
            return;
        }
        state.desktop_panel = panel;
        state.desktop_changed = true;
        state.wake();
    }
}

pub(super) struct PanelView {
    mailbox: UiMailbox,
    focus: FocusHandle,
}

pub(super) async fn sync(
    cx: &mut AsyncApp,
    mailbox: &UiMailbox,
    handle: &mut Option<WindowHandle<PanelView>>,
) {
    let visible = {
        let mut state = mailbox.latest.lock().unwrap();
        if !std::mem::take(&mut state.desktop_changed) {
            return;
        }
        state.desktop_panel.is_some()
    };
    if let Some(existing) = handle.take() {
        let ok = cx
            .update(|cx| {
                existing.update(cx, |_, window, cx| {
                    if visible {
                        cx.notify()
                    } else {
                        window.remove_window()
                    }
                })
            })
            .is_ok();
        if ok && visible {
            *handle = Some(existing);
            return;
        }
    }
    if !visible {
        return;
    }
    let mb = mailbox.clone();
    let task = cx.update(|cx| {
        let target = size(px(344.), px(404.));
        let bounds = if let Some(screen) = cx.primary_display() {
            let visible = screen.visible_bounds();
            let size = target.min(&visible.size);
            Bounds::new(
                point(
                    visible.origin.x + (visible.size.width - size.width - px(20.)).max(px(0.)),
                    visible.origin.y + (visible.size.height - size.height).min(px(20.)),
                ),
                size,
            )
        } else {
            Bounds::centered(None, target, cx)
        };
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::Normal,
            focus: false,
            show: !cfg!(target_os = "macos"),
            is_movable: true,
            is_resizable: true,
            app_id: Some("io.aerocast.Widgets".into()),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        cx.open_window(opts, move |window, cx| {
            #[cfg(target_os = "macos")]
            mac_display::place_widgets(window);
            window.set_window_title("AeroCast Widgets");
            let close = mb.clone();
            window.on_window_should_close(cx, move |_, _| {
                let mut state = close.latest.lock().unwrap();
                if let Some(panel) = state.desktop_panel.take() {
                    panel.closed.store(true, Ordering::Release);
                }
                state.desktop_changed = true;
                state.wake();
                true
            });
            cx.new(|cx| {
                cx.observe_window_appearance(window, |_: &mut PanelView, _, cx| cx.notify())
                    .detach();
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                PanelView { mailbox: mb, focus }
            })
        })
    });
    match task.await {
        Ok(opened) => *handle = Some(opened),
        Err(error) => tracing::warn!("Cannot open desktop widgets: {error}"),
    }
}

impl Render for PanelView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = self.mailbox.window_theme(window.appearance());
        let panel = self.mailbox.latest.lock().unwrap().desktop_panel.clone();
        let Some(panel) = panel else { return div() };
        let foreground = rgb(readable(theme.text, theme.bg));
        let muted = rgb(readable(theme.muted, theme.bg));
        let accent = rgb(readable(theme.accent, theme.bg));
        let button = |label: &'static str, action| {
            let send = panel.send.clone();
            div()
                .id(label)
                .cursor_pointer()
                .rounded(px(5.))
                .px(px(8.))
                .py(px(5.))
                .text_sm()
                .text_color(accent)
                .hover(|d| {
                    d.bg(rgb(theme.selection))
                        .text_color(rgb(readable(theme.text, theme.selection)))
                })
                .on_click(move |_, _, _| send(action))
                .child(label)
        };
        let mut list = div()
            .id("widgets")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(18.))
            .pb(px(16.));
        for section in panel.sections {
            list = list.child(
                div()
                    .pt(px(15.))
                    .pb(px(4.))
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(section.heading),
            );
            if section.items.is_empty() {
                list = list.child(div().text_sm().text_color(muted).child(section.empty));
            }
            for (title, detail) in section.items {
                list = list.child(
                    div()
                        .py(px(6.))
                        .child(
                            div()
                                .line_clamp(section.title_lines)
                                .text_ellipsis()
                                .font_weight(FontWeight::MEDIUM)
                                .child(title),
                        )
                        .when(!detail.is_empty(), |d| {
                            d.child(div().truncate().text_sm().text_color(muted).child(detail))
                        }),
                );
            }
        }
        if panel.updated.is_none() {
            list = list.child(
                div()
                    .pt(px(18.))
                    .text_color(muted)
                    .child("Loading widgets…"),
            );
        }
        let send = panel.send.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.bg))
            .text_color(foreground)
            .border_1()
            .border_color(rgb(theme.border))
            .text_size(px(theme.size))
            .track_focus(&self.focus)
            .on_key_down(move |event, _, _| match event.keystroke.key.as_str() {
                "enter" => send(DesktopAction::Open),
                "r" => send(DesktopAction::Refresh),
                _ => {}
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(10.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .flex_1()
                            .pl(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move()
                            })
                            .child("AeroCast"),
                    )
                    .child(button("Refresh", DesktopAction::Refresh)),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pl(px(18.))
                    .pr(px(10.))
                    .py(px(7.))
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div().text_xs().text_color(muted).child(
                            panel
                                .updated
                                .map(|s| format!("Updated {s}"))
                                .unwrap_or_default(),
                        ),
                    )
                    .child(button("Open Widgets", DesktopAction::Open)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_survives_launcher_hide_but_not_lock_or_stale_refresh() {
        let mailbox = UiMailbox::new(UiSnapshot::hidden(0), |_| {});
        let panel = || Some(DesktopPanel::new(|_| {}));
        mailbox.set_desktop_panel(0, panel());
        mailbox.publish(BrainToUi::Snapshot(UiSnapshot::hidden(0)));
        assert!(mailbox.latest.lock().unwrap().desktop_panel.is_some());
        mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
        mailbox.set_desktop_panel(0, panel());
        mailbox.set_desktop_panel(1, panel());
        assert!(mailbox.latest.lock().unwrap().desktop_panel.is_none());
        mailbox.publish(BrainToUi::Snapshot(UiSnapshot::hidden(2)));
        mailbox.set_desktop_panel(0, panel());
        assert!(mailbox.latest.lock().unwrap().desktop_panel.is_none());
        mailbox.set_desktop_panel(2, panel());
        assert!(mailbox.latest.lock().unwrap().desktop_panel.is_some());
    }
}
