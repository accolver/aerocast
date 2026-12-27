//! Native GPU-accelerated GPUI launcher overlay (`cast-ui`).
//! Strictly a thin declarative renderer driven by `UiSnapshot` from `cast-core`,
//! emitting typed `UiIntent` events back to the Brain via non-blocking channels.
//!
//! Platform overlay lifecycle:
//! - macOS: keeps a `WindowKind::PopUp` overlay alive and toggles via `cx.activate(true)` / `cx.hide()`.
//! - Linux (Wayland & X11): uses `QuitMode::Explicit` with an `App`-level mailbox watcher so hiding
//!   cleanly closes the Wayland/X11 surface (`window.remove_window()`) and showing re-opens it.
//!   Tries `WindowKind::LayerShell` first (Bazzite KDE Plasma 6 / KWin, Sway, Hyprland, Niri, COSMIC)
//!   and falls back seamlessly to borderless `xdg_toplevel` (`WindowKind::Normal` + client decorations)
//!   on compositors without `zwlr_layer_shell_v1` (Bazzite GNOME Mutter) or on X11.

use cast_protocol::{
    ActionPanelModel, BrainToUi, ConfirmFocus, ConfirmationDialogModel, IconSpec, ListItem,
    QueryDeleteUnit, UiIntent, UiSnapshot, ViewNode,
};
use gpui::{
    div, img, point, prelude::*, px, rgb, rgba, size, App, Application, AsyncApp, Bounds,
    ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent, Pixels, QuitMode, SharedString,
    Window, WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zeroize::Zeroize;
mod clipboard_preview;
mod icons;

const OVERLAY_WIDTH: f32 = 740.0;
const OVERLAY_HEIGHT: f32 = 470.0;
/// Vertical offset from the top of the visible display area (matches Raycast's upper-third placement).
const OVERLAY_TOP_FRACTION: f32 = 0.13;
const LINUX_APP_ID: &str = "io.aerocast.AeroCast";

fn overlay_bounds(cx: &App) -> Bounds<Pixels> {
    let target = size(px(OVERLAY_WIDTH), px(OVERLAY_HEIGHT));
    let Some(display) = cx.primary_display() else {
        return Bounds::centered(None, target, cx);
    };
    let visible = display.visible_bounds();
    let clamped = target.min(&visible.size);
    let x = visible.origin.x + (visible.size.width - clamped.width) * 0.5;
    let max_y_offset = (visible.size.height - clamped.height).max(px(0.0));
    let y = visible.origin.y + (visible.size.height * OVERLAY_TOP_FRACTION).min(max_y_offset);
    Bounds::new(point(x, y), clamped)
}

mod script_editor;

/// Runtime presentation options for the GPUI overlay shell.
#[derive(Debug, Clone, Copy)]
pub struct OverlayOptions {
    pub dismiss_on_blur: bool,
}

impl Default for OverlayOptions {
    fn default() -> Self {
        Self {
            dismiss_on_blur: true,
        }
    }
}

struct MailboxState {
    revision: u64,
    snapshot: UiSnapshot,
    purged: bool,
    clipboard: VecDeque<String>,
    activated_copy: Option<ActivatedCopy>,
}

struct ActivatedCopy {
    text: zeroize::Zeroizing<String>,
    cancelled: Box<dyn Fn() -> bool + Send>,
    submitted: Box<dyn FnOnce() + Send>,
}

fn clear_private_text(snapshot: &mut UiSnapshot) {
    if let Some(ViewNode::List {
        detail_pane: Some(pane),
        ..
    }) = snapshot.active_view.as_mut()
    {
        pane.markdown.zeroize();
        for m in &mut pane.metadata {
            m.value.zeroize();
        }
    }
    match snapshot.active_view.as_mut() {
        Some(
            ViewNode::List {
                query, sections, ..
            }
            | ViewNode::Grid {
                query, sections, ..
            },
        ) => {
            query.zeroize();
            for item in sections.iter_mut().flat_map(|section| &mut section.items) {
                item.title.zeroize();
                item.subtitle.zeroize();
                if let IconSpec::FilePath { path, .. } = &mut item.icon {
                    path.zeroize();
                }
            }
        }
        Some(ViewNode::Detail {
            markdown, metadata, ..
        }) => {
            markdown.zeroize();
            for item in metadata {
                item.value.zeroize();
            }
        }
        Some(ViewNode::Form { fields, .. }) => {
            for field in fields {
                field.value.zeroize();
            }
        }
        None => {}
    }
    if let Some(panel) = &mut snapshot.action_panel {
        panel.filter_query.zeroize();
        for action in &mut panel.actions {
            action.title.zeroize();
        }
    }
    if let Some(confirm) = &mut snapshot.confirmation {
        confirm.title.zeroize();
        confirm.message.zeroize();
    }
    if let Some(toast) = &mut snapshot.toast {
        toast.title.zeroize();
        toast.message.zeroize();
    }
    if let Some(hud) = &mut snapshot.hud {
        hud.message.zeroize();
    }
}

/// Snapshot and clipboard share a lock so a purge is a single transition.
#[derive(Clone)]
pub struct UiMailbox {
    script_edit: Option<script_editor::Editor>,
    latest: Arc<Mutex<MailboxState>>,
    intent_tx: Arc<dyn Fn(UiIntent) + Send + Sync>,
    on_ready: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
}

#[cfg(test)]
mod snippet_tests;

impl UiMailbox {
    pub fn with_script_editor(
        mut self,
        handler: impl Fn(cast_protocol::SessionId, u64, cast_script::Edit) + Send + Sync + 'static,
    ) -> Self {
        self.script_edit = Some(Arc::new(handler));
        self
    }
    pub fn new<F>(initial: UiSnapshot, intent_tx: F) -> Self
    where
        F: Fn(UiIntent) + Send + Sync + 'static,
    {
        Self {
            script_edit: None,
            latest: Arc::new(Mutex::new(MailboxState {
                revision: 0,
                snapshot: initial,
                purged: false,
                clipboard: VecDeque::new(),
                activated_copy: None,
            })),
            intent_tx: Arc::new(intent_tx),
            on_ready: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_on_ready<F: FnOnce() + Send + 'static>(&self, f: F) {
        *self.on_ready.lock().expect("on_ready lock") = Some(Box::new(f));
    }

    pub fn publish(&self, msg: BrainToUi) {
        let mut state = self.latest.lock().expect("mailbox lock");
        let epoch = state.snapshot.lock_epoch;
        match msg {
            BrainToUi::Snapshot(mut snap) => {
                if snap.lock_epoch < epoch || (state.purged && snap.lock_epoch == epoch) {
                    clear_private_text(&mut snap);
                    return;
                }
                clear_private_text(&mut state.snapshot);
                if snap.lock_epoch > epoch {
                    state.clipboard.drain(..).for_each(|mut s| s.zeroize());
                }
                state.purged = false;
                state.snapshot = snap;
            }
            BrainToUi::SessionLockedPurge { lock_epoch } => {
                if lock_epoch < epoch {
                    return;
                }
                state.purged = true;
                clear_private_text(&mut state.snapshot);
                state.snapshot = UiSnapshot::hidden(lock_epoch);
                state.clipboard.drain(..).for_each(|mut s| s.zeroize());
            }
            BrainToUi::WriteClipboard { text, lock_epoch } => {
                let mut text = text;
                if state.purged || lock_epoch != epoch || state.clipboard.len() >= 8 {
                    text.zeroize();
                } else {
                    state.clipboard.push_back(text);
                }
                return;
            }
        }
        state.activated_copy = None;
        state.revision = state.revision.wrapping_add(1);
    }

    /// A focused write is revoked by any snapshot change. The callback reports
    /// submission to GPUI, which provides no OS-level success indication.
    pub fn queue_activated_copy(
        &self,
        text: String,
        epoch: u64,
        cancelled: impl Fn() -> bool + Send + 'static,
        submitted: impl FnOnce() + Send + 'static,
    ) -> bool {
        let text = zeroize::Zeroizing::new(text);
        let mut state = self.latest.lock().expect("mailbox lock");
        if !state.snapshot.visible
            || state.purged
            || state.snapshot.lock_epoch != epoch
            || state.activated_copy.is_some()
        {
            return false;
        }
        state.activated_copy = Some(ActivatedCopy {
            text, cancelled: Box::new(cancelled), submitted: Box::new(submitted),
        });
        true
    }

    pub fn read_latest(&self) -> (u64, UiSnapshot) {
        let state = self.latest.lock().expect("mailbox lock");
        (state.revision, state.snapshot.clone())
    }

    fn changed_since(&self, revision: u64) -> Option<(u64, UiSnapshot)> {
        let state = self.latest.lock().expect("mailbox lock");
        (state.revision != revision).then(|| (state.revision, state.snapshot.clone()))
    }

    fn consume_clipboard(&self, mut write: impl FnMut(String)) {
        let mut state = self.latest.lock().expect("mailbox lock");
        state.clipboard.drain(..).for_each(&mut write);
        if let Some(mut copy) = state.activated_copy.take()
            && !(copy.cancelled)()
        {
            write(std::mem::take(&mut *copy.text));
            drop(state);
            (copy.submitted)();
        }
    }

    pub fn emit(&self, intent: UiIntent) {
        (self.intent_tx)(intent);
    }
}

#[test]
fn purge_rejects_queued_late_and_equal_epoch_writes_and_snapshots() {
    let mailbox = UiMailbox::new(UiSnapshot::hidden(0), |_| {});
    let write = |lock_epoch| {
        mailbox.publish(BrainToUi::WriteClipboard {
            text: format!("epoch {lock_epoch}"),
            lock_epoch,
        })
    };
    write(0);
    mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 1 });
    for epoch in [0, 1] {
        write(epoch);
        let mut old = UiSnapshot::hidden(epoch);
        old.visible = true;
        mailbox.publish(BrainToUi::Snapshot(old));
    }
    assert_eq!(mailbox.read_latest().1, UiSnapshot::hidden(1));
    mailbox.consume_clipboard(|_| panic!("stale write"));
    mailbox.publish(BrainToUi::Snapshot(UiSnapshot::hidden(2)));
    write(1);
    write(2);
    let mut received = Vec::new();
    mailbox.consume_clipboard(|text| received.push(text));
    assert_eq!(received, ["epoch 2"]);
}

/// Runs the GPUI main-thread application loop hosting AeroCast's floating launcher overlay.
pub fn run_overlay_app(mailbox: UiMailbox) {
    run_overlay_app_with_options(mailbox, OverlayOptions::default());
}

/// Runs the GPUI main-thread application loop with explicit overlay options.
pub fn run_overlay_app_with_options(mailbox: UiMailbox, overlay_opts: OverlayOptions) {
    let app = Application::with_platform(gpui_platform::current_platform(false))
        .with_quit_mode(QuitMode::Explicit);

    app.run(move |cx: &mut App| {
        if let Some(cb) = mailbox.on_ready.lock().expect("on_ready").take() {
            cb();
        }

        let (initial_gen, initial_snap) = mailbox.read_latest();
        let mb_poll = mailbox.clone();

        // App-level 16ms mailbox watcher stays alive even when the Linux overlay window is closed.
        cx.spawn(async move |cx: &mut AsyncApp| {
            let mut layer_shell_supported =
                cfg!(all(target_os = "linux", feature = "linux-wayland"));
            #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
            let mut open_win: Option<WindowHandle<LauncherView>> =
                if initial_snap.visible || cfg!(target_os = "macos") {
                    open_overlay_window(
                        cx,
                        &mb_poll,
                        initial_snap.clone(),
                        overlay_opts,
                        &mut layer_shell_supported,
                    )
                    .await
                } else {
                    None
                };

            let mut last_gen = initial_gen;
            let mut was_visible = initial_snap.visible;
            drop(initial_snap);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;

                // Drain UI-assisted clipboard writes BEFORE closing any Wayland surface so the
                // active focus serial is still valid for `wl_data_device.set_selection`.
                cx.update(|cx| {
                    mb_poll.consume_clipboard(|text| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    })
                });

                let Some((next_gen, next_snap)) = mb_poll.changed_since(last_gen) else {
                    continue;
                };
                let now_visible = next_snap.visible;
                last_gen = next_gen;

                #[cfg(target_os = "linux")]
                {
                    if now_visible {
                        if let Some(handle) = open_win {
                            let updated = cx.update(|cx| {
                                handle.update(cx, |view, window, cx| {
                                    clear_private_text(&mut view.snapshot);
                                    view.snapshot = next_snap.clone();
                                    if !was_visible {
                                        window.activate_window();
                                        view.focus_handle.focus(window, cx);
                                    }
                                    cx.notify();
                                })
                            });
                            if updated.is_err() {
                                // Window was closed externally; reopen cleanly.
                                open_win = open_overlay_window(
                                    cx,
                                    &mb_poll,
                                    next_snap,
                                    overlay_opts,
                                    &mut layer_shell_supported,
                                )
                                .await;
                            }
                        } else {
                            open_win = open_overlay_window(
                                cx,
                                &mb_poll,
                                next_snap,
                                overlay_opts,
                                &mut layer_shell_supported,
                            )
                            .await;
                        }
                    } else if let Some(handle) = open_win.take() {
                        cx.update(|cx| {
                            let _ = handle.update(cx, |view, window, _| {
                                clear_private_text(&mut view.snapshot);
                                window.remove_window();
                            });
                        });
                    }
                }

                #[cfg(not(target_os = "linux"))]
                {
                    if let Some(handle) = open_win {
                        cx.update(|cx| {
                            let _ = handle.update(cx, |view, window, cx| {
                                if next_snap.lock_epoch > view.snapshot.lock_epoch {
                                    view.icons.purge(window);
                                    view.preview_image.purge(window);
                                }
                                if !next_snap.visible {
                                    view.preview_image.purge(window);
                                }
                                let prev_frame = view.active_frame_id();
                                let next_frame = match &next_snap.active_view {
                                    Some(ViewNode::List { frame_id, .. })
                                    | Some(ViewNode::Grid { frame_id, .. })
                                    | Some(ViewNode::Detail { frame_id, .. })
                                    | Some(ViewNode::Form { frame_id, .. }) => Some(*frame_id),
                                    None => None,
                                };
                                let has_filter = matches!(
                                    &next_snap.active_view,
                                    Some(ViewNode::List { filter: Some(_), .. })
                                );
                                if !next_snap.visible
                                    || next_snap.lock_epoch != view.snapshot.lock_epoch
                                    || next_snap.session_id != view.snapshot.session_id
                                    || next_snap.action_panel.is_some()
                                    || next_snap.confirmation.is_some()
                                    || prev_frame != next_frame
                                    || !has_filter
                                {
                                    view.filter_menu_open = false;
                                }
                                clear_private_text(&mut view.snapshot);
                                view.snapshot = next_snap;
                                cx.notify();
                                if now_visible && !was_visible {
                                    cx.activate(true);
                                    window.activate_window();
                                    view.focus_handle.focus(window, cx);
                                }
                            });
                            if !now_visible && was_visible {
                                cx.hide();
                            }
                        });
                    }
                }

                was_visible = now_visible;
            }
        })
        .detach();
    });
}

async fn open_overlay_window(
    cx: &mut AsyncApp,
    mailbox: &UiMailbox,
    snapshot: UiSnapshot,
    overlay_opts: OverlayOptions,
    layer_shell_supported: &mut bool,
) -> Option<WindowHandle<LauncherView>> {
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    if *layer_shell_supported {
        let mb_clone = mailbox.clone();
        let snap_clone = snapshot.clone();
        let task = cx.update(|cx| {
            let layer_opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(OVERLAY_WIDTH), px(OVERLAY_HEIGHT)),
                    cx,
                ))),
                titlebar: None,
                focus: true,
                show: true,
                kind: WindowKind::LayerShell(gpui::layer_shell::LayerShellOptions {
                    namespace: "aerocast".into(),
                    layer: gpui::layer_shell::Layer::Overlay,
                    anchor: gpui::layer_shell::Anchor::empty(),
                    exclusive_zone: None,
                    exclusive_edge: None,
                    margin: None,
                    keyboard_interactivity: gpui::layer_shell::KeyboardInteractivity::Exclusive,
                }),
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                app_id: Some(LINUX_APP_ID.into()),
                window_decorations: Some(WindowDecorations::Client),
                ..Default::default()
            };
            cx.open_window(layer_opts, move |window, cx| {
                build_launcher_view(window, cx, mb_clone, snap_clone, overlay_opts)
            })
        });
        match task.await {
            Ok(handle) => {
                tracing::debug!("opened Wayland layer-shell overlay");
                return Some(handle);
            }
            Err(err) => {
                tracing::info!(
                    "Wayland layer-shell unavailable ({err}); falling back to borderless xdg_toplevel/X11 window"
                );
                *layer_shell_supported = false;
            }
        }
    }

    let _ = layer_shell_supported;
    let mb_clone = mailbox.clone();
    let task = cx.update(|cx| {
        let bounds = overlay_bounds(cx);
        let kind = if cfg!(target_os = "linux") {
            WindowKind::Normal
        } else {
            WindowKind::PopUp
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: true,
            show: true,
            kind,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            app_id: Some(LINUX_APP_ID.into()),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            build_launcher_view(window, cx, mb_clone, snapshot, overlay_opts)
        })
    });
    match task.await {
        Ok(handle) => Some(handle),
        Err(err) => {
            tracing::error!("failed to open AeroCast overlay window: {err}");
            None
        }
    }
}

fn build_launcher_view(
    window: &mut Window,
    cx: &mut App,
    mailbox: UiMailbox,
    snapshot: UiSnapshot,
    overlay_opts: OverlayOptions,
) -> gpui::Entity<LauncherView> {
    let focus = cx.focus_handle();
    focus.focus(window, cx);

    let mb_close = mailbox.clone();
    window.on_window_should_close(cx, move |_window, _cx| {
        mb_close.emit(UiIntent::BlurHide);
        true
    });

    cx.new(|cx| {
        if overlay_opts.dismiss_on_blur {
            cx.observe_window_activation(window, |view: &mut LauncherView, window, _cx| {
                let active = window.is_window_active();
                if active {
                    view.has_been_active = true;
                } else if view.has_been_active && view.snapshot.visible {
                    view.mailbox.emit(UiIntent::BlurHide);
                }
            })
            .detach();
        }

        LauncherView {
            mailbox,
            snapshot,
            focus_handle: focus,
            has_been_active: window.is_window_active(),
            icons: icons::IconCache::default(),
            preview_image: clipboard_preview::PreviewImageCache::default(),
            filter_menu_open: false,
        }
    })
}

struct LauncherView {
    mailbox: UiMailbox,
    snapshot: UiSnapshot,
    focus_handle: FocusHandle,
    has_been_active: bool,
    icons: icons::IconCache,
    preview_image: clipboard_preview::PreviewImageCache,
    filter_menu_open: bool,
}

impl Focusable for LauncherView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl LauncherView {
    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let Some(session_id) = self.snapshot.session_id else {
            return;
        };

        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let mod_pressed = mods.platform || mods.control;

        // 1. ConfirmationDialog modal takes exclusive keyboard ownership (I6)
        if let Some(confirm) = &self.snapshot.confirmation {
            match key {
                "escape" => self.mailbox.emit(UiIntent::ConfirmationCancel {
                    session_id,
                    confirm_gen: confirm.confirm_gen,
                }),
                "tab" | "left" | "right" => self.mailbox.emit(UiIntent::ConfirmationToggleFocus {
                    session_id,
                    confirm_gen: confirm.confirm_gen,
                }),
                "enter" => match confirm.focus {
                    ConfirmFocus::Cancel => self.mailbox.emit(UiIntent::ConfirmationCancel {
                        session_id,
                        confirm_gen: confirm.confirm_gen,
                    }),
                    ConfirmFocus::Confirm => self.mailbox.emit(UiIntent::ConfirmationConfirm {
                        session_id,
                        confirm_gen: confirm.confirm_gen,
                    }),
                },
                _ => {}
            }
            return;
        }

        if let (Some(send), Some(view)) = (&self.mailbox.script_edit, &self.snapshot.active_view) {
            if script_editor::consume(send, session_id, view, &event.keystroke) {
                return;
            }
        }
        // 2. ActionPanel modal takes exclusive keyboard ownership (I6)
        let active_frame = self.active_frame_id();
        let mb_edit = self.mailbox.clone();
        let edit = |panel, insert| {
            if let Some(frame_id) = active_frame {
                mb_edit.emit(UiIntent::EditQuery {
                    session_id,
                    frame_id,
                    panel,
                    insert,
                });
            }
        };
        let mb_del = self.mailbox.clone();
        let delete_query = |panel, unit| {
            if let Some(frame_id) = active_frame {
                mb_del.emit(UiIntent::DeleteQuery {
                    session_id,
                    frame_id,
                    panel,
                    unit,
                });
            }
        };
        let word_delete_mod = mods.alt || (!cfg!(target_os = "macos") && mods.control);
        if let Some(ap) = &self.snapshot.action_panel {
            match key {
                "escape" => self.mailbox.emit(UiIntent::Escape { session_id }),
                "up" => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: -1,
                }),
                "down" => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: 1,
                }),
                "n" if mods.control => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: 1,
                }),
                "p" if mods.control => self.mailbox.emit(UiIntent::ActionPanelMove {
                    session_id,
                    delta: -1,
                }),
                "enter" => {
                    if let Some(intent) = ap.run_selected(session_id) {
                        self.mailbox.emit(intent);
                    }
                }
                "backspace" | "delete" if mods.platform => {
                    delete_query(true, QueryDeleteUnit::Line)
                }
                "backspace" | "delete" if word_delete_mod => {
                    delete_query(true, QueryDeleteUnit::Word)
                }
                "backspace" => edit(true, None),
                "k" if mod_pressed => {
                    if let Some(frame_id) = self.active_frame_id() {
                        self.mailbox.emit(UiIntent::ToggleActionPanel {
                            session_id,
                            frame_id,
                        });
                    }
                }
                _ => {
                    if !mod_pressed && !mods.alt {
                        if let Some(ch) = &event.keystroke.key_char {
                            if !ch.chars().any(|c| c.is_control()) {
                                edit(true, Some(ch.to_string()));
                            }
                        }
                    }
                }
            }
            return;
        }

        // 3. Active View navigation
        if key == "escape" {
            if self.filter_menu_open {
                self.filter_menu_open = false;
                _cx.notify();
                return;
            }
            self.mailbox.emit(UiIntent::Escape { session_id });
            return;
        }

        let cycle_filter_mod = (cfg!(target_os = "macos")
            && mods.platform
            && !mods.control
            && !mods.alt)
            || (!cfg!(target_os = "macos") && mods.alt && !mods.control && !mods.platform);
        if key == "p" && cycle_filter_mod {
            if let Some(ViewNode::List {
                frame_id,
                filter: Some(_),
                ..
            }) = &self.snapshot.active_view
            {
                self.filter_menu_open = false;
                self.mailbox.emit(UiIntent::CycleListFilter {
                    session_id,
                    frame_id: *frame_id,
                });
                _cx.notify();
                return;
            }
        }
        if self.filter_menu_open {
            self.filter_menu_open = false;
            _cx.notify();
        }

        if key == "k" && mod_pressed {
            if let Some(frame_id) = self.active_frame_id() {
                self.mailbox.emit(UiIntent::ToggleActionPanel {
                    session_id,
                    frame_id,
                });
            }
            return;
        }

        if let Some(ViewNode::Detail { frame_id, .. }) = &self.snapshot.active_view {
            if key == "enter" {
                self.mailbox.emit(UiIntent::Activate {
                    session_id,
                    frame_id: *frame_id,
                    target_item_id: cast_protocol::ItemId("detail".into()),
                    action_id: cast_protocol::ActionId("copy".into()),
                });
                return;
            }
        }

        if let Some(ViewNode::List {
            frame_id,
            view_gen,
            sections,
            selected_index,
            ..
        }) = &self.snapshot.active_view
        {
            let flat_items: Vec<&ListItem> = sections.iter().flat_map(|s| s.items.iter()).collect();
            match key {
                "down" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: 1,
                }),
                "up" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -1,
                }),
                "n" if mods.control => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: 1,
                }),
                "p" if mods.control => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -1,
                }),
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| flat_items.get(i)) {
                        if let Some(action) = item.actions.get(usize::from(mod_pressed)).or_else(|| item.actions.first()) {
                            self.mailbox.emit(UiIntent::ActivateSelection {
                                session_id,
                                frame_id: *frame_id,
                                view_gen: *view_gen,
                                target_item_id: item.id.clone(),
                                action_id: action.id.clone(),
                            });
                        }
                    } else if flat_items.is_empty() && !mod_pressed {
                        self.mailbox.emit(UiIntent::SubmitCurrentPath {
                            session_id,
                            frame_id: *frame_id,
                            view_gen: *view_gen,
                        });
                    }
                }
                "tab" => {
                    if let Some(item) = selected_index.and_then(|i| flat_items.get(i)) {
                        self.mailbox.emit(UiIntent::AutocompleteSelection {
                            session_id,
                            frame_id: *frame_id,
                            view_gen: *view_gen,
                            target_item_id: item.id.clone(),
                        });
                    }
                }
                "backspace" | "delete" if mods.platform => {
                    delete_query(false, QueryDeleteUnit::Line)
                }
                "backspace" | "delete" if word_delete_mod => {
                    delete_query(false, QueryDeleteUnit::Word)
                }
                "backspace" => edit(false, None),
                _ => {
                    if !mod_pressed && !mods.alt {
                        if let Some(ch) = &event.keystroke.key_char {
                            if !ch.chars().any(|c| c.is_control()) {
                                edit(false, Some(ch.to_string()));
                            }
                        }
                    }
                }
            }
        }
    }

    fn active_frame_id(&self) -> Option<cast_protocol::FrameId> {
        match &self.snapshot.active_view {
            Some(ViewNode::List { frame_id, .. })
            | Some(ViewNode::Grid { frame_id, .. })
            | Some(ViewNode::Detail { frame_id, .. })
            | Some(ViewNode::Form { frame_id, .. }) => Some(*frame_id),
            None => None,
        }
    }
}

fn mod_key_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = rgb(0x14161c);
        let border = rgb(0x2b2f3a);
        let text_primary = rgb(0xf1f5f9);
        let text_muted = rgb(0x94a3b8);
        let mod_label = mod_key_label();

        if !self.snapshot.visible {
            return div()
                .size_full()
                .bg(bg)
                .text_color(text_muted)
                .flex()
                .items_center()
                .justify_center()
                .child("AeroCast hidden — press shortcut or run `aerocast toggle`");
        }

        let session_id = self.snapshot.session_id;
        let content = match &self.snapshot.active_view {
            Some(ViewNode::List {
                frame_id,
                view_gen,
                search_placeholder,
                query,
                sections,
                selected_index,
                empty_state,
                detail_pane,
                filter,
                ..
            }) => {
                let items: Vec<&ListItem> = sections.iter().flat_map(|s| s.items.iter()).collect();
                let search_display = if query.is_empty() {
                    div()
                        .text_color(text_muted)
                        .child(SharedString::from(search_placeholder.clone()))
                } else {
                    div()
                        .text_color(text_primary)
                        .child(SharedString::from(format!("{query}|")))
                };

                let mut list_col = div().flex_1().flex().flex_col().gap(px(2.0)).p(px(8.0));
                if items.is_empty() {
                    if let Some(empty) = empty_state {
                        list_col = list_col.items_center().justify_center().child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_color(text_primary)
                                        .child(SharedString::from(empty.title.clone())),
                                )
                                .child(
                                    div()
                                        .text_color(text_muted)
                                        .text_sm()
                                        .child(SharedString::from(empty.description.clone())),
                                ),
                        );
                    }
                } else {
                    let mut flat: Vec<(usize, Option<&str>, Option<&str>, &ListItem)> = Vec::new();
                    for sec in sections {
                        let sec_title = sec.title.as_deref();
                        for (i, item) in sec.items.iter().enumerate() {
                            let is_first = (i == 0).then_some(sec_title).flatten();
                            flat.push((flat.len(), is_first, sec_title, item));
                        }
                    }
                    let has_titled_section = sections.iter().any(|s| s.title.is_some());
                    let visible_rows: usize = if has_titled_section { 8 } else { 9 };
                    let sel = selected_index.unwrap_or(0);
                    let start = sel.saturating_sub(visible_rows / 2);
                    let end = (start + visible_rows).min(flat.len());
                    let start = end.saturating_sub(visible_rows);

                    for (win_idx, &(abs_idx, first_header, sec_title, item)) in
                        flat[start..end].iter().enumerate()
                    {
                        let header_to_show = if win_idx == 0 {
                            first_header.or(sec_title)
                        } else {
                            first_header
                        };
                        if let Some(title) = header_to_show {
                            list_col = list_col.child(
                                div()
                                    .px(px(12.0))
                                    .pt(px(if win_idx == 0 { 2.0 } else { 8.0 }))
                                    .pb(px(2.0))
                                    .text_xs()
                                    .text_color(text_muted)
                                    .child(SharedString::from(title.to_owned())),
                            );
                        }
                        let selected = *selected_index == Some(abs_idx);
                        let row_bg = if selected { rgb(0x252b3b) } else { bg };
                        let native_icon = self.icons.get_or_load(&item.icon, _window);
                        let badge_label = match &item.icon {
                            IconSpec::Emoji(e) => e.clone(),
                            IconSpec::Badge { text, .. } => text.clone(),
                            IconSpec::AppPath(_) => "APP".into(),
                            IconSpec::FilePath { is_dir: true, .. } => "DIR".into(),
                            IconSpec::FilePath { is_dir: false, .. } => "FILE".into(),
                            IconSpec::Symbol(s) => s.clone(),
                        };
                        let accessory_text = item
                            .accessories
                            .first()
                            .map(|a| a.text.clone())
                            .unwrap_or_default();

                        let mb_click = self.mailbox.clone();
                        let click_item_id = item.id.clone();
                        let click_action_id = item.actions.first().map(|a| a.id.clone());
                        let click_frame = *frame_id;
                        let click_vgen = *view_gen;

                        list_col = list_col.child(
                            div()
                                .id(SharedString::from(format!("row-{abs_idx}")))
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(row_bg)
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_mouse_down(gpui::MouseButton::Left, move |ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_click.emit(UiIntent::SelectIndex {
                                            session_id: sid,
                                            frame_id: click_frame,
                                            view_gen: click_vgen,
                                            index: abs_idx,
                                        });
                                        if ev.click_count >= 2 {
                                            if let Some(aid) = &click_action_id {
                                                mb_click.emit(UiIntent::ActivateSelection {
                                                    session_id: sid,
                                                    frame_id: click_frame,
                                                    view_gen: click_vgen,
                                                    target_item_id: click_item_id.clone(),
                                                    action_id: aid.clone(),
                                                });
                                            }
                                        }
                                    }
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(if let Some(icon_img) = native_icon {
                                            img(icon_img)
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .flex_shrink_0()
                                                .into_any_element()
                                        } else {
                                            div()
                                                .px(px(6.0))
                                                .py(px(2.0))
                                                .rounded(px(5.0))
                                                .bg(rgb(0x312e81))
                                                .text_color(rgb(0xe0e7ff))
                                                .text_xs()
                                                .child(SharedString::from(badge_label))
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .when(detail_pane.is_some(), |d| {
                                                    d.max_w(px(175.)).truncate()
                                                })
                                                .text_color(text_primary)
                                                .child(SharedString::from(item.title.clone())),
                                        )
                                        .when_some(item.subtitle.clone(), |d, sub| {
                                            d.child(
                                                div()
                                                    .when(detail_pane.is_some(), |d| {
                                                        d.max_w(px(160.)).truncate()
                                                    })
                                                    .text_color(text_muted)
                                                    .text_sm()
                                                    .child(SharedString::from(sub)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_color(text_muted)
                                        .text_xs()
                                        .child(SharedString::from(accessory_text)),
                                ),
                        );
                    }
                }

                let filter_pill = filter.as_ref().map(|f| {
                    let active_label = f
                        .options
                        .iter()
                        .find(|o| o.id == f.selected)
                        .map(|o| o.label.clone())
                        .unwrap_or_else(|| "All Types".into());
                    div()
                        .id("list-filter-pill")
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(0x1f2433))
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(text_primary)
                        .flex_shrink_0()
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|view, _ev, _win, cx| {
                                cx.stop_propagation();
                                view.filter_menu_open = !view.filter_menu_open;
                                cx.notify();
                            }),
                        )
                        .child(SharedString::from(format!("{active_label} ▾")))
                });

                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(16.0))
                            .py(px(14.0))
                            .border_b_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(div().flex_1().min_w_0().text_lg().child(search_display))
                            .when_some(filter_pill, |d, pill| d.child(pill)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .overflow_hidden()
                            .child(list_col.min_w_0().overflow_hidden())
                            .when_some(detail_pane.as_ref(), |d, pane| {
                                d.child(
                                    clipboard_preview::pane(
                                        pane,
                                        &mut self.preview_image,
                                        _window,
                                    )
                                    .border_l_1()
                                    .border_color(border)
                                    .text_color(text_primary),
                                )
                            }),
                    )
            }
            Some(ViewNode::Detail {
                title,
                markdown,
                metadata,
                ..
            }) => {
                let mut meta_col = div().flex().flex_col().gap(px(6.0)).pt(px(8.0));
                for m in metadata {
                    meta_col = meta_col.child(
                        div()
                            .flex()
                            .justify_between()
                            .text_sm()
                            .child(
                                div()
                                    .text_color(text_muted)
                                    .child(SharedString::from(m.label.clone())),
                            )
                            .child(
                                div()
                                    .text_color(text_primary)
                                    .child(SharedString::from(m.value.clone())),
                            ),
                    );
                }
                div().flex_1().overflow_hidden().child(
                    div()
                        .id("detail-content")
                        .overflow_y_scroll()
                        .size_full()
                        .p(px(16.0))
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_lg()
                                .text_color(text_primary)
                                .child(SharedString::from(title.clone())),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(text_primary)
                                .child(SharedString::from(markdown.clone())),
                        )
                        .child(meta_col),
                )
            }
            Some(ViewNode::Form {
                title,
                submit_label,
                fields,
                validation_errors,
                ..
            }) => {
                let mut col = div()
                    .flex_1()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_lg()
                            .text_color(text_primary)
                            .child(SharedString::from(title.clone())),
                    );
                for f in fields {
                    let display_val = if matches!(f.kind, cast_protocol::FormFieldKind::Password) {
                        "•".repeat(f.value.chars().count())
                    } else if f.value.is_empty() {
                        f.placeholder.clone()
                    } else {
                        f.value.clone()
                    };
                    let err = validation_errors.get(&f.id).cloned();
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(text_muted)
                                    .child(SharedString::from(f.label.clone())),
                            )
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(rgb(0x1e222d))
                                    .border_1()
                                    .border_color(border)
                                    .text_sm()
                                    .text_color(text_primary)
                                    .child(SharedString::from(display_val)),
                            )
                            .when_some(err, |d, e| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(0xf87171))
                                        .child(SharedString::from(e)),
                                )
                            }),
                    );
                }
                col.child(
                    div()
                        .pt(px(8.0))
                        .text_xs()
                        .text_color(text_muted)
                        .child(SharedString::from(format!(
                            "Press {mod_label}Enter to {submit_label}"
                        ))),
                )
            }
            _ => div().flex_1(),
        };

        let shortcut_hint = self.snapshot.active_view.as_ref()
            .and_then(script_editor::footer)
            .map(String::from)
            .unwrap_or_else(|| format!("Enter Run   ·   {mod_label}K Actions   ·   Esc Back/Hide"));
        let footer = div()
            .px(px(14.0))
            .py(px(8.0))
            .border_t_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .text_xs()
            .text_color(text_muted)
            .child("AeroCast · Pluggable Microkernel")
            .child(SharedString::from(shortcut_hint));

        let mut root = div()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(px(12.0))
            .flex()
            .flex_col()
            .relative()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|view, _ev, _win, cx| {
                    if view.filter_menu_open {
                        view.filter_menu_open = false;
                        cx.notify();
                    }
                }),
            )
            .child(content)
            .child(footer);

        if self.filter_menu_open
            && self.snapshot.action_panel.is_none()
            && self.snapshot.confirmation.is_none()
        {
            if let Some(ViewNode::List {
                frame_id,
                filter: Some(f),
                ..
            }) = &self.snapshot.active_view
            {
                let fid = *frame_id;
                let mut menu = div()
                    .id("list-filter-menu")
                    .absolute()
                    .top(px(50.0))
                    .right(px(14.0))
                    .w(px(170.0))
                    .p(px(6.0))
                    .rounded(px(8.0))
                    .bg(rgb(0x161925))
                    .border_1()
                    .border_color(rgb(0x3b4261))
                    .flex()
                    .flex_col()
                    .gap(px(2.0));
                for (i, opt) in f.options.iter().enumerate() {
                    let is_sel = opt.id == f.selected;
                    let opt_id = opt.id.clone();
                    let label = opt.label.clone();
                    menu = menu.child(
                        div()
                            .id(SharedString::from(format!("filter-opt-{i}")))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(if is_sel { rgb(0x252b3b) } else { rgb(0x161925) })
                            .text_xs()
                            .text_color(if is_sel { text_primary } else { text_muted })
                            .cursor_pointer()
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |view, _ev, _win, cx| {
                                    cx.stop_propagation();
                                    view.filter_menu_open = false;
                                    if let Some(sid) = view.snapshot.session_id {
                                        view.mailbox.emit(UiIntent::SetListFilter {
                                            session_id: sid,
                                            frame_id: fid,
                                            filter_id: opt_id.clone(),
                                        });
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(SharedString::from(label)),
                    );
                }
                root = root.child(menu);
            }
        }

        if let Some(ap) = &self.snapshot.action_panel {
            root = root.child(render_action_panel(ap));
        }
        if let Some(confirm) = &self.snapshot.confirmation {
            root = root.child(render_confirmation_dialog(confirm));
        }
        if let Some(toast) = &self.snapshot.toast {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(36.0))
                    .left(px(14.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(rgb(0x1e293b))
                    .text_color(text_primary)
                    .text_xs()
                    .child(SharedString::from(toast.title.clone())),
            );
        }
        if let Some(hud) = &self.snapshot.hud {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(44.0))
                    .left(px(220.0))
                    .right(px(220.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(999.0))
                    .bg(rgb(0x1e293b))
                    .border_1()
                    .border_color(rgb(0x475569))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(text_primary)
                    .child(SharedString::from(hud.message.clone())),
            );
        }

        root
    }
}

fn render_action_panel(ap: &ActionPanelModel) -> impl IntoElement {
    let mut col = div()
        .absolute()
        .bottom(px(38.0))
        .right(px(14.0))
        .w(px(if ap.target_item_id.is_none() { 540.0 } else { 280.0 }))
        .p(px(8.0))
        .rounded(px(10.0))
        .bg(rgb(0x1b1e28))
        .border_1()
        .border_color(rgb(0x334155))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_xs()
                .text_color(rgb(0x94a3b8))
                .child(SharedString::from(if ap.filter_query.is_empty() {
                    "Search Actions...".into()
                } else {
                    ap.filter_query.clone()
                })),
        );

    // Keep selection visible even for large, filtered system pickers.
    let start = ap.selected_index.unwrap_or(0).saturating_sub(4);
    for (i, act) in ap.actions.iter().enumerate().skip(start).take(8) {
        let selected = ap.selected_index == Some(i);
        col = col.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(if selected { rgb(0x312e81) } else { rgb(0x1b1e28) })
                .flex()
                .justify_between()
                .text_sm()
                .text_color(rgb(0xf8fafc))
                .child(div().truncate().child(SharedString::from(act.title.clone())))
                .when_some(act.shortcut.clone(), |d, sc| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(0x94a3b8))
                            .child(SharedString::from(sc)),
                    )
                }),
        );
    }
    col
}

fn render_confirmation_dialog(c: &ConfirmationDialogModel) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .bg(rgba(0x00000099))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px(420.0))
                .p(px(18.0))
                .rounded(px(12.0))
                .bg(rgb(0x1b1e28))
                .border_1()
                .border_color(rgb(0x475569))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_base()
                        .text_color(rgb(0xf8fafc))
                        .child(SharedString::from(c.title.clone())),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(0xcbd5e1))
                        .child(SharedString::from(c.message.clone())),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(if c.focus == ConfirmFocus::Cancel {
                                    rgb(0x334155)
                                } else {
                                    rgb(0x1e293b)
                                })
                                .text_color(rgb(0xf8fafc))
                                .text_sm()
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(if c.focus == ConfirmFocus::Confirm {
                                    rgb(0xdc2626)
                                } else {
                                    rgb(0x3f1d24)
                                })
                                .text_color(rgb(0xf8fafc))
                                .text_sm()
                                .child(SharedString::from(c.confirm_label.clone())),
                        ),
                ),
        )
}
