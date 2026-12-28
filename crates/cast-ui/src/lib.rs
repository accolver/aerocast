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
    ActionPanelModel, BrainToUi, ConfirmFocus, ConfirmationDialogModel, FormFieldKind, IconSpec,
    ListItem, QueryDeleteUnit, UiIntent, UiSnapshot, ViewNode,
};
use gpui::{
    div, img, point, prelude::*, px, rgb, rgba, size, App, Application, AsyncApp, Bounds,
    ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent, Pixels, QuitMode, SharedString,
    Window, WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroize;
mod clipboard_preview;
mod icons;
mod theme;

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

const CONFETTI_DURATION_MS: u64 = 1500;
const CONFETTI_PARTICLE_COUNT: usize = 48;
const CONFETTI_PALETTE: [u32; 8] = [
    0xf43f5e, 0xf59e0b, 0x10b981, 0x3b82f6, 0x8b5cf6, 0xec4899, 0x06b6d4, 0xfacc15,
];

#[derive(Debug, Clone, PartialEq)]
struct ConfettiParticle {
    x0: f32,
    y0: f32,
    vx: f32,
    vy: f32,
    gravity: f32,
    width: f32,
    height: f32,
    color: u32,
}

#[derive(Debug, Clone)]
struct ConfettiOverlay {
    lock_epoch: u64,
    started_at: Instant,
    particles: Vec<ConfettiParticle>,
}

impl ConfettiOverlay {
    fn new(lock_epoch: u64, seq: u64, now: Instant) -> Self {
        let mut rng = lock_epoch
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ seq.wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ 0x94d0_49bb_1331_11eb;
        let next_u32 = |state: &mut u64| -> u32 {
            *state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (*state >> 32) as u32
        };
        let next_f32 = |state: &mut u64| -> f32 { (next_u32(state) as f32) / (u32::MAX as f32) };

        let mut particles = Vec::with_capacity(CONFETTI_PARTICLE_COUNT);
        for _ in 0..CONFETTI_PARTICLE_COUNT {
            let x0 = 0.12 + next_f32(&mut rng) * 0.76;
            let y0 = 0.08 + next_f32(&mut rng) * 0.24;
            let vx = (next_f32(&mut rng) - 0.5) * 280.0;
            let vy = -120.0 - next_f32(&mut rng) * 140.0;
            let gravity = 460.0 + next_f32(&mut rng) * 240.0;
            let width = 6.0 + next_f32(&mut rng) * 6.0;
            let height = 4.0 + next_f32(&mut rng) * 5.0;
            let color = CONFETTI_PALETTE[(next_u32(&mut rng) as usize) % CONFETTI_PALETTE.len()];
            particles.push(ConfettiParticle {
                x0,
                y0,
                vx,
                vy,
                gravity,
                width,
                height,
                color,
            });
        }
        Self {
            lock_epoch,
            started_at: now,
            particles,
        }
    }

    fn is_active(&self, current_epoch: u64, now: Instant) -> bool {
        self.lock_epoch == current_epoch
            && now.saturating_duration_since(self.started_at)
                < Duration::from_millis(CONFETTI_DURATION_MS)
    }

    fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.started_at).as_secs_f32()
            / (CONFETTI_DURATION_MS as f32 / 1000.0))
            .clamp(0.0, 1.0)
    }
}

struct MailboxState {
    theme: theme::Theme,
    revision: u64,
    snapshot: UiSnapshot,
    purged: bool,
    clipboard: VecDeque<String>,
    activated_copy: Option<ActivatedCopy>,
    confetti_seq: u64,
    confetti_epoch: Option<u64>,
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
        Some(ViewNode::Form {
            fields,
            validation_errors,
            ..
        }) => {
            for field in fields {
                field.value.zeroize();
            }
            for err in validation_errors.values_mut() {
                err.zeroize();
            }
            validation_errors.clear();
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
                theme: theme::Theme::resolve("dark", None),
                revision: 0,
                snapshot: initial,
                purged: false,
                clipboard: VecDeque::new(),
                activated_copy: None,
                confetti_seq: 0,
                confetti_epoch: None,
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
                    state.confetti_epoch = None;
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
                state.confetti_epoch = None;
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
            BrainToUi::Confetti { lock_epoch } => {
                if state.purged || lock_epoch != epoch {
                    return;
                }
                state.confetti_seq = state.confetti_seq.wrapping_add(1);
                state.confetti_epoch = Some(lock_epoch);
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

    fn changed_since(&self, revision: u64) -> Option<(u64, UiSnapshot, u64, Option<u64>)> {
        let state = self.latest.lock().expect("mailbox lock");
        (state.revision != revision).then(|| {
            (
                state.revision,
                state.snapshot.clone(),
                state.confetti_seq,
                state.confetti_epoch,
            )
        })
    }

    fn confetti_state(&self) -> (u64, Option<u64>) {
        let state = self.latest.lock().expect("mailbox lock");
        (state.confetti_seq, state.confetti_epoch)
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

#[test]
fn confetti_ignores_mismatched_epoch_and_resets_on_session_lock() {
    let mut snap = UiSnapshot::hidden(2);
    snap.visible = true;
    let mailbox = UiMailbox::new(snap, |_| {});

    // Stale/wrong lock_epoch is ignored
    mailbox.publish(BrainToUi::Confetti { lock_epoch: 1 });
    assert_eq!(mailbox.confetti_state(), (0, None));
    mailbox.publish(BrainToUi::Confetti { lock_epoch: 3 });
    assert_eq!(mailbox.confetti_state(), (0, None));

    // Matching lock_epoch triggers confetti
    mailbox.publish(BrainToUi::Confetti { lock_epoch: 2 });
    let (seq, epoch) = mailbox.confetti_state();
    assert_eq!(seq, 1);
    assert_eq!(epoch, Some(2));

    // Deterministic particle animation active within 1.5s, inactive on epoch mismatch or expiry
    let t0 = Instant::now();
    let overlay = ConfettiOverlay::new(2, seq, t0);
    assert_eq!(overlay.particles.len(), CONFETTI_PARTICLE_COUNT);
    assert!(overlay.is_active(2, t0));
    assert!(overlay.is_active(2, t0 + Duration::from_millis(750)));
    assert!(!overlay.is_active(3, t0 + Duration::from_millis(100)));
    assert!(!overlay.is_active(2, t0 + Duration::from_millis(CONFETTI_DURATION_MS + 10)));

    // Session lock purges confetti state and blocks equal-epoch re-trigger
    mailbox.publish(BrainToUi::SessionLockedPurge { lock_epoch: 3 });
    assert_eq!(mailbox.confetti_state().1, None);
    mailbox.publish(BrainToUi::Confetti { lock_epoch: 3 });
    assert_eq!(mailbox.confetti_state().1, None);

    // After unlock with a new snapshot at epoch 4, confetti works again
    let mut unlocked = UiSnapshot::hidden(4);
    unlocked.visible = true;
    mailbox.publish(BrainToUi::Snapshot(unlocked));
    mailbox.publish(BrainToUi::Confetti { lock_epoch: 4 });
    assert_eq!(mailbox.confetti_state().1, Some(4));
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

                let Some((next_gen, next_snap, confetti_seq, confetti_epoch)) =
                    mb_poll.changed_since(last_gen)
                else {
                    if let Some(handle) = open_win {
                        let _ = cx.update(|cx| {
                            let _ = handle.update(cx, |view, _win, cx| {
                                if view.tick_confetti() {
                                    cx.notify();
                                }
                            });
                        });
                    }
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
                                    if next_snap.lock_epoch != view.snapshot.lock_epoch {
                                        view.preview_image.purge(window);
                                    }
                                    clear_private_text(&mut view.snapshot);
                                    view.snapshot = next_snap.clone();
                                    view.sync_confetti(confetti_seq, confetti_epoch);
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
                                view.confetti = None;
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
                                    view.confetti = None;
                                }
                                if !next_snap.visible {
                                    view.preview_image.purge(window);
                                    view.confetti = None;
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
                                    Some(
                                        ViewNode::List {
                                            filter: Some(_), ..
                                        } | ViewNode::Grid {
                                            filter: Some(_), ..
                                        }
                                    )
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
                                view.sync_confetti(confetti_seq, confetti_epoch);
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

        let (confetti_seq, confetti_epoch) = mailbox.confetti_state();
        let initial_confetti = (snapshot.visible && confetti_epoch == Some(snapshot.lock_epoch))
            .then(|| ConfettiOverlay::new(snapshot.lock_epoch, confetti_seq, Instant::now()));

        LauncherView {
            mailbox,
            snapshot,
            focus_handle: focus,
            has_been_active: window.is_window_active(),
            icons: icons::IconCache::default(),
            preview_image: clipboard_preview::PreviewImageCache::default(),
            filter_menu_open: false,
            confetti: initial_confetti,
            last_confetti_seq: confetti_seq,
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
    confetti: Option<ConfettiOverlay>,
    last_confetti_seq: u64,
}

impl LauncherView {
    fn sync_confetti(&mut self, confetti_seq: u64, confetti_epoch: Option<u64>) {
        if !self.snapshot.visible {
            self.confetti = None;
            return;
        }
        if let Some(active) = &self.confetti {
            if active.lock_epoch != self.snapshot.lock_epoch {
                self.confetti = None;
            }
        }
        if confetti_epoch == Some(self.snapshot.lock_epoch) && confetti_seq != self.last_confetti_seq
        {
            self.last_confetti_seq = confetti_seq;
            self.confetti = Some(ConfettiOverlay::new(
                self.snapshot.lock_epoch,
                confetti_seq,
                Instant::now(),
            ));
        }
    }

    fn tick_confetti(&mut self) -> bool {
        let Some(c) = &self.confetti else {
            return false;
        };
        if self.snapshot.visible && c.is_active(self.snapshot.lock_epoch, Instant::now()) {
            true
        } else {
            self.confetti = None;
            true
        }
    }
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

        // 3b. Native Form view takes keyboard ownership before List/Grid shortcuts
        if let Some(ViewNode::Form {
            frame_id,
            fields,
            focused_index,
            ..
        }) = &self.snapshot.active_view
        {
            match key {
                "tab" if mods.shift => self.mailbox.emit(UiIntent::FormMoveFocus {
                    session_id,
                    frame_id: *frame_id,
                    delta: -1,
                }),
                "tab" => self.mailbox.emit(UiIntent::FormMoveFocus {
                    session_id,
                    frame_id: *frame_id,
                    delta: 1,
                }),
                "enter" if mod_pressed => self.mailbox.emit(UiIntent::FormSubmit {
                    session_id,
                    frame_id: *frame_id,
                }),
                _ => {
                    if let Some(field) = fields.get(*focused_index) {
                        let is_space =
                            key == "space" || event.keystroke.key_char.as_deref() == Some(" ");
                        match &field.kind {
                            FormFieldKind::Checkbox
                            | FormFieldKind::Dropdown { .. }
                            | FormFieldKind::TagPicker { .. } => {
                                if is_space
                                    || (matches!(field.kind, FormFieldKind::Dropdown { .. })
                                        && matches!(key, "right" | "down"))
                                {
                                    self.mailbox.emit(UiIntent::FormToggleField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                    });
                                }
                            }
                            FormFieldKind::Text
                            | FormFieldKind::Password
                            | FormFieldKind::TextArea
                            | FormFieldKind::DatePicker => match key {
                                "enter"
                                    if matches!(field.kind, FormFieldKind::TextArea)
                                        && !mod_pressed =>
                                {
                                    let mut next = field.value.clone();
                                    next.push('\n');
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
                                    });
                                }
                                "backspace" | "delete" if mods.platform => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: String::new(),
                                    });
                                }
                                "backspace" => {
                                    let mut next = field.value.clone();
                                    next.pop();
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
                                    });
                                }
                                _ if !mod_pressed && !mods.alt => {
                                    if let Some(ch) = &event.keystroke.key_char {
                                        if !ch.chars().any(|c| c.is_control()) {
                                            let mut next = field.value.clone();
                                            next.push_str(ch);
                                            self.mailbox.emit(UiIntent::FormEditField {
                                                session_id,
                                                frame_id: *frame_id,
                                                field_id: field.id.clone(),
                                                value: next,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            },
                        }
                    }
                }
            }
            return;
        }

        let cycle_filter_mod = (cfg!(target_os = "macos")
            && mods.platform
            && !mods.control
            && !mods.alt)
            || (!cfg!(target_os = "macos") && mods.alt && !mods.control && !mods.platform);
        if key == "p" && cycle_filter_mod {
            if let Some(
                ViewNode::List {
                    frame_id,
                    filter: Some(_),
                    ..
                }
                | ViewNode::Grid {
                    frame_id,
                    filter: Some(_),
                    ..
                },
            ) = &self.snapshot.active_view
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

        if let Some(ViewNode::Detail {
            frame_id, actions, ..
        }) = &self.snapshot.active_view
        {
            if key == "enter" {
                let action_id = actions
                    .first()
                    .map(|a| a.id.clone())
                    .unwrap_or_else(|| cast_protocol::ActionId("copy".into()));
                self.mailbox.emit(UiIntent::Activate {
                    session_id,
                    frame_id: *frame_id,
                    target_item_id: cast_protocol::ItemId("detail".into()),
                    action_id,
                });
                return;
            }
        }

        if let Some(ViewNode::Grid {
            frame_id,
            view_gen,
            columns,
            sections,
            selected_index,
            ..
        }) = &self.snapshot.active_view
        {
            let cols = (*columns).clamp(2, 8) as i32;
            let flat_items: Vec<&ListItem> = sections.iter().flat_map(|s| s.items.iter()).collect();
            match key {
                "right" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: 1,
                }),
                "left" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -1,
                }),
                "down" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: cols,
                }),
                "up" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -cols,
                }),
                "n" if mods.control => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: cols,
                }),
                "p" if mods.control => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -cols,
                }),
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| flat_items.get(i)) {
                        let action_idx = if mod_pressed && mods.shift {
                            2
                        } else {
                            usize::from(mod_pressed)
                        };
                        let action = item
                            .actions
                            .get(action_idx)
                            .or_else(|| mod_pressed.then(|| item.actions.get(1)).flatten())
                            .or_else(|| item.actions.first());
                        if let Some(action) = action {
                            self.mailbox.emit(UiIntent::ActivateSelection {
                                session_id,
                                frame_id: *frame_id,
                                view_gen: *view_gen,
                                target_item_id: item.id.clone(),
                                action_id: action.id.clone(),
                            });
                        }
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
            return;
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
                        let action_idx = if mod_pressed && mods.shift {
                            2
                        } else {
                            usize::from(mod_pressed)
                        };
                        let action = item
                            .actions
                            .get(action_idx)
                            .or_else(|| mod_pressed.then(|| item.actions.get(1)).flatten())
                            .or_else(|| item.actions.first());
                        if let Some(action) = action {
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
        let theme = self.mailbox.latest.lock().expect("mailbox lock").theme.clone();
        _window.set_rem_size(px(theme.size));
        let bg = rgb(theme.bg);
        let border = rgb(theme.border);
        let text_primary = rgb(theme.text);
        let text_muted = rgb(theme.muted);
        let panel_text = rgb(theme::readable(theme.text, theme.panel));
        let panel_muted = rgb(theme::readable(theme.muted, theme.panel));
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
                    let visible_rows = theme.visible_rows(has_titled_section);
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
                        let row_bg = if selected { theme.selection } else { theme.bg };
                        let row_text = rgb(theme::readable(theme.text, row_bg));
                        let row_muted = rgb(theme::readable(theme.muted, row_bg));
                        let badge = match &item.icon {
                            IconSpec::Badge { accent, .. }
                                if item.stable_key.plugin_id().is_some_and(|id| {
                                    matches!(
                                        id,
                                        "builtin.themes" | "builtin.dev" | "builtin.clipboard"
                                    ) || !id.starts_with("builtin.")
                                }) =>
                            {
                                theme::color(accent).unwrap_or(theme.accent)
                            }
                            _ => theme.accent,
                        };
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
                                .py(px(theme.padding))
                                .rounded(px(8.0))
                                .bg(rgb(row_bg))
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
                                        .min_w_0()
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
                                                .bg(rgb(badge))
                                                .text_color(rgb(theme::readable(0xffffff, badge)))
                                                .text_xs()
                                                .child(SharedString::from(badge_label))
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .when(detail_pane.is_some(), |d| {
                                                    d.max_w(px(175.)).truncate()
                                                })
                                                .truncate()
                                                .text_color(row_text)
                                                .child(SharedString::from(item.title.clone())),
                                        )
                                        .when_some(item.subtitle.clone(), |d, sub| {
                                            d.child(
                                                div()
                                                    .when(detail_pane.is_some(), |d| {
                                                        d.max_w(px(160.)).truncate()
                                                    })
                                                    .truncate()
                                                    .text_color(row_muted)
                                                    .text_sm()
                                                    .child(SharedString::from(sub)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_color(row_muted)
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
                        .bg(rgb(theme.panel))
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(panel_text)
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
                                        text_muted,
                                        &theme,
                                    )
                                    .border_l_1()
                                    .border_color(border)
                                    .text_color(text_primary),
                                )
                            }),
                    )
            }
            Some(ViewNode::Grid {
                frame_id,
                view_gen,
                search_placeholder,
                query,
                columns,
                is_loading,
                sections,
                selected_index,
                empty_state,
                filter,
            }) => {
                let cols = (*columns).clamp(2, 8) as usize;
                let total_items: usize = sections.iter().map(|s| s.items.len()).sum();
                let search_display = if query.is_empty() {
                    div()
                        .text_color(text_muted)
                        .child(SharedString::from(search_placeholder.clone()))
                } else {
                    div()
                        .text_color(text_primary)
                        .child(SharedString::from(format!("{query}|")))
                };
                let filter_pill = filter.as_ref().map(|f| {
                    let active_label = f
                        .options
                        .iter()
                        .find(|o| o.id == f.selected)
                        .map(|o| o.label.clone())
                        .unwrap_or_else(|| "All".into());
                    div()
                        .id("grid-filter-pill")
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(rgb(theme.panel))
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(panel_text)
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

                let mut grid_body = div()
                    .id("grid-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0));

                if total_items == 0 {
                    let (empty_title, empty_desc) = if *is_loading {
                        ("Loading…".to_owned(), String::new())
                    } else if let Some(empty) = empty_state {
                        (empty.title.clone(), empty.description.clone())
                    } else {
                        ("No Results".to_owned(), "Try a different query.".to_owned())
                    };
                    grid_body = grid_body.items_center().justify_center().child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_color(text_primary)
                                    .child(SharedString::from(empty_title)),
                            )
                            .when(!empty_desc.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_color(text_muted)
                                        .text_sm()
                                        .child(SharedString::from(empty_desc)),
                                )
                            }),
                    );
                } else {
                    let tile_h = if cols <= 4 { 96.0 } else { 84.0 };
                    let mut abs_idx = 0usize;
                    for sec in sections {
                        if let Some(sec_title) = &sec.title {
                            grid_body = grid_body.child(
                                div()
                                    .px(px(4.0))
                                    .text_xs()
                                    .text_color(text_muted)
                                    .child(SharedString::from(sec_title.clone())),
                            );
                        }
                        for chunk in sec.items.chunks(cols) {
                            let mut row_div = div().w_full().flex().gap(px(8.0));
                            for item in chunk {
                                let idx = abs_idx;
                                abs_idx += 1;
                                let selected = *selected_index == Some(idx);
                                let tile_bg = if selected {
                                    theme.selection
                                } else {
                                    theme.panel
                                };
                                let tile_border = if selected { theme.accent } else { theme.border };
                                let tile_text = rgb(theme::readable(theme.text, tile_bg));
                                let tile_muted = rgb(theme::readable(theme.muted, tile_bg));

                                let native_icon = self.icons.get_or_load(&item.icon, _window);
                                let visual = if let Some(icon_img) = native_icon {
                                    img(icon_img)
                                        .w(px(34.0))
                                        .h(px(34.0))
                                        .flex_shrink_0()
                                        .into_any_element()
                                } else {
                                    match &item.icon {
                                        IconSpec::Emoji(e) => div()
                                            .text_size(px(26.0))
                                            .child(SharedString::from(e.clone()))
                                            .into_any_element(),
                                        IconSpec::Badge { text, accent } => {
                                            let swatch =
                                                theme::color(accent).unwrap_or(theme.accent);
                                            div()
                                                .w(px(36.0))
                                                .h(px(36.0))
                                                .rounded(px(8.0))
                                                .bg(rgb(swatch))
                                                .border_1()
                                                .border_color(border)
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(rgb(theme::readable(0xffffff, swatch)))
                                                .child(SharedString::from(text.clone()))
                                                .into_any_element()
                                        }
                                        IconSpec::Symbol(s) => div()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .bg(rgb(theme.accent))
                                            .text_color(rgb(theme::readable(
                                                0xffffff,
                                                theme.accent,
                                            )))
                                            .text_sm()
                                            .child(SharedString::from(s.clone()))
                                            .into_any_element(),
                                        IconSpec::AppPath(_) => div()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .bg(rgb(theme.accent))
                                            .text_color(rgb(theme::readable(
                                                0xffffff,
                                                theme.accent,
                                            )))
                                            .text_xs()
                                            .child("APP")
                                            .into_any_element(),
                                        IconSpec::FilePath { is_dir, .. } => div()
                                            .px(px(8.0))
                                            .py(px(6.0))
                                            .rounded(px(8.0))
                                            .bg(rgb(theme.accent))
                                            .text_color(rgb(theme::readable(
                                                0xffffff,
                                                theme.accent,
                                            )))
                                            .text_xs()
                                            .child(if *is_dir { "DIR" } else { "FILE" })
                                            .into_any_element(),
                                    }
                                };

                                let mb_click = self.mailbox.clone();
                                let click_item_id = item.id.clone();
                                let click_action_id = item.actions.first().map(|a| a.id.clone());
                                let click_frame = *frame_id;
                                let click_vgen = *view_gen;

                                row_div = row_div.child(
                                    div()
                                        .id(SharedString::from(format!("grid-tile-{idx}")))
                                        .flex_1()
                                        .min_w_0()
                                        .h(px(tile_h))
                                        .p(px(8.0))
                                        .rounded(px(10.0))
                                        .bg(rgb(tile_bg))
                                        .border_1()
                                        .border_color(rgb(tile_border))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(4.0))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            move |ev, _win, _cx| {
                                                if let Some(sid) = session_id {
                                                    mb_click.emit(UiIntent::SelectIndex {
                                                        session_id: sid,
                                                        frame_id: click_frame,
                                                        view_gen: click_vgen,
                                                        index: idx,
                                                    });
                                                    if ev.click_count >= 2 {
                                                        if let Some(aid) = &click_action_id {
                                                            mb_click.emit(
                                                                UiIntent::ActivateSelection {
                                                                    session_id: sid,
                                                                    frame_id: click_frame,
                                                                    view_gen: click_vgen,
                                                                    target_item_id: click_item_id
                                                                        .clone(),
                                                                    action_id: aid.clone(),
                                                                },
                                                            );
                                                        }
                                                    }
                                                }
                                            },
                                        )
                                        .child(visual)
                                        .child(
                                            div()
                                                .w_full()
                                                .overflow_hidden()
                                                .flex()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_xs()
                                                        .text_color(tile_text)
                                                        .child(SharedString::from(
                                                            item.title.clone(),
                                                        )),
                                                ),
                                        )
                                        .when_some(item.subtitle.clone(), |d, sub| {
                                            d.child(
                                                div()
                                                    .w_full()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .justify_center()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(px(10.0))
                                                            .text_color(tile_muted)
                                                            .child(SharedString::from(sub)),
                                                    ),
                                            )
                                        }),
                                );
                            }
                            for _ in chunk.len()..cols {
                                row_div = row_div.child(div().flex_1().min_w_0());
                            }
                            grid_body = grid_body.child(row_div);
                        }
                    }
                }

                div()
                    .flex_1()
                    .min_h_0()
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
                    .child(grid_body)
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
                frame_id,
                title,
                submit_label,
                fields,
                focused_index,
                validation_errors,
                ..
            }) => {
                let fid = *frame_id;
                let mb_submit = self.mailbox.clone();
                let header = div()
                    .px(px(16.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_lg()
                            .text_color(text_primary)
                            .child(SharedString::from(title.clone())),
                    )
                    .child(
                        div()
                            .id("form-submit-btn")
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(rgb(theme.accent))
                            .text_xs()
                            .text_color(rgb(theme::readable(0xffffff, theme.accent)))
                            .cursor_pointer()
                            .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                if let Some(sid) = session_id {
                                    mb_submit.emit(UiIntent::FormSubmit {
                                        session_id: sid,
                                        frame_id: fid,
                                    });
                                }
                            })
                            .child(SharedString::from(submit_label.clone())),
                    );

                let mut fields_col = div()
                    .id("form-fields-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0));

                for (idx, f) in fields.iter().enumerate() {
                    let is_focused = idx == *focused_index;
                    let err = validation_errors.get(&f.id).cloned();
                    let field_border = if err.is_some() {
                        rgb(theme.error)
                    } else if is_focused {
                        rgb(theme.accent)
                    } else {
                        border
                    };

                    let label_row = div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if is_focused { text_primary } else { text_muted })
                                .child(SharedString::from(f.label.clone())),
                        )
                        .when(f.required, |d| {
                            d.child(div().text_xs().text_color(rgb(theme.error)).child("*"))
                        });

                    let control = match &f.kind {
                        FormFieldKind::Checkbox => {
                            let checked = f.value.eq_ignore_ascii_case("true");
                            let mb_toggle = self.mailbox.clone();
                            let toggle_id = f.id.clone();
                            let hint = if f.placeholder.is_empty() {
                                f.label.clone()
                            } else {
                                f.placeholder.clone()
                            };
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_toggle.emit(UiIntent::FormFocusField {
                                            session_id: sid,
                                            frame_id: fid,
                                            index: idx,
                                        });
                                        mb_toggle.emit(UiIntent::FormToggleField {
                                            session_id: sid,
                                            frame_id: fid,
                                            field_id: toggle_id.clone(),
                                        });
                                    }
                                })
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_sm()
                                        .text_color(if checked {
                                            rgb(theme.accent)
                                        } else {
                                            panel_muted
                                        })
                                        .child(if checked { "[x]" } else { "[ ]" }),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(panel_text)
                                        .child(SharedString::from(hint)),
                                )
                                .into_any_element()
                        }
                        FormFieldKind::Dropdown { options } => {
                            let mut row = div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .p(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0));
                            if options.is_empty() {
                                row = row.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .text_sm()
                                        .text_color(panel_muted)
                                        .child(SharedString::from(if f.value.is_empty() {
                                            f.placeholder.clone()
                                        } else {
                                            f.value.clone()
                                        })),
                                );
                            } else {
                                for (opt_i, (opt_val, opt_label)) in options.iter().enumerate() {
                                    let selected = opt_val == &f.value;
                                    let mb_opt = self.mailbox.clone();
                                    let fid_opt = f.id.clone();
                                    let val_opt = opt_val.clone();
                                    let chip_bg = if selected { theme.accent } else { theme.bg };
                                    row = row.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "form-dd-{idx}-{opt_i}"
                                            )))
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(5.0))
                                            .bg(rgb(chip_bg))
                                            .text_xs()
                                            .text_color(rgb(theme::readable(
                                                if selected { 0xffffff } else { theme.text },
                                                chip_bg,
                                            )))
                                            .cursor_pointer()
                                            .on_mouse_down(
                                                gpui::MouseButton::Left,
                                                move |_ev, _win, _cx| {
                                                    if let Some(sid) = session_id {
                                                        mb_opt.emit(UiIntent::FormFocusField {
                                                            session_id: sid,
                                                            frame_id: fid,
                                                            index: idx,
                                                        });
                                                        mb_opt.emit(UiIntent::FormEditField {
                                                            session_id: sid,
                                                            frame_id: fid,
                                                            field_id: fid_opt.clone(),
                                                            value: val_opt.clone(),
                                                        });
                                                    }
                                                },
                                            )
                                            .child(SharedString::from(opt_label.clone())),
                                    );
                                }
                            }
                            row.into_any_element()
                        }
                        FormFieldKind::TagPicker { options } => {
                            let active_tags: Vec<String> = f
                                .value
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect();
                            let mut row = div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .p(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .flex_wrap()
                                .gap(px(6.0));
                            for (opt_i, (opt_val, opt_label)) in options.iter().enumerate() {
                                let selected = active_tags.iter().any(|t| t == opt_val);
                                let mut next_tags = active_tags.clone();
                                if selected {
                                    next_tags.retain(|t| t != opt_val);
                                } else {
                                    next_tags.push(opt_val.clone());
                                }
                                let next_csv = next_tags.join(",");
                                let mb_tag = self.mailbox.clone();
                                let fid_tag = f.id.clone();
                                let chip_bg = if selected { theme.accent } else { theme.bg };
                                let chip_label = if selected {
                                    format!("✓ {opt_label}")
                                } else {
                                    format!("+ {opt_label}")
                                };
                                row = row.child(
                                    div()
                                        .id(SharedString::from(format!("form-tag-{idx}-{opt_i}")))
                                        .px(px(8.0))
                                        .py(px(4.0))
                                        .rounded(px(999.0))
                                        .bg(rgb(chip_bg))
                                        .text_xs()
                                        .text_color(rgb(theme::readable(
                                            if selected { 0xffffff } else { theme.text },
                                            chip_bg,
                                        )))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            move |_ev, _win, _cx| {
                                                if let Some(sid) = session_id {
                                                    mb_tag.emit(UiIntent::FormFocusField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        index: idx,
                                                    });
                                                    mb_tag.emit(UiIntent::FormEditField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        field_id: fid_tag.clone(),
                                                        value: next_csv.clone(),
                                                    });
                                                }
                                            },
                                        )
                                        .child(SharedString::from(chip_label)),
                                );
                            }
                            row.into_any_element()
                        }
                        FormFieldKind::TextArea => {
                            let mb_focus = self.mailbox.clone();
                            let is_empty = f.value.is_empty();
                            let display_val = if is_empty {
                                if is_focused {
                                    format!("|{}", f.placeholder)
                                } else {
                                    f.placeholder.clone()
                                }
                            } else if is_focused {
                                format!("{}|", f.value)
                            } else {
                                f.value.clone()
                            };
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .min_h(px(72.0))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm()
                                .text_color(if is_empty { panel_muted } else { panel_text })
                                .cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_focus.emit(UiIntent::FormFocusField {
                                            session_id: sid,
                                            frame_id: fid,
                                            index: idx,
                                        });
                                    }
                                })
                                .child(SharedString::from(display_val))
                                .into_any_element()
                        }
                        FormFieldKind::DatePicker => {
                            let mb_focus = self.mailbox.clone();
                            let placeholder = if f.placeholder.is_empty() {
                                "YYYY-MM-DD".to_owned()
                            } else {
                                f.placeholder.clone()
                            };
                            let is_empty = f.value.is_empty();
                            let display_val = if is_empty {
                                if is_focused {
                                    format!("|{placeholder}")
                                } else {
                                    placeholder
                                }
                            } else if is_focused {
                                format!("{}|", f.value)
                            } else {
                                f.value.clone()
                            };
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_focus.emit(UiIntent::FormFocusField {
                                            session_id: sid,
                                            frame_id: fid,
                                            index: idx,
                                        });
                                    }
                                })
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_sm()
                                        .text_color(if is_empty { panel_muted } else { panel_text })
                                        .child(SharedString::from(display_val)),
                                )
                                .child(div().text_xs().text_color(panel_muted).child("DATE"))
                                .into_any_element()
                        }
                        FormFieldKind::Password => {
                            let mb_focus = self.mailbox.clone();
                            let is_empty = f.value.is_empty();
                            let masked = "•".repeat(f.value.chars().count());
                            let display_val = if is_empty {
                                if is_focused {
                                    format!("|{}", f.placeholder)
                                } else {
                                    f.placeholder.clone()
                                }
                            } else if is_focused {
                                format!("{masked}|")
                            } else {
                                masked
                            };
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm()
                                .text_color(if is_empty { panel_muted } else { panel_text })
                                .cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_focus.emit(UiIntent::FormFocusField {
                                            session_id: sid,
                                            frame_id: fid,
                                            index: idx,
                                        });
                                    }
                                })
                                .child(SharedString::from(display_val))
                                .into_any_element()
                        }
                        FormFieldKind::Text => {
                            let mb_focus = self.mailbox.clone();
                            let is_empty = f.value.is_empty();
                            let display_val = if is_empty {
                                if is_focused {
                                    format!("|{}", f.placeholder)
                                } else {
                                    f.placeholder.clone()
                                }
                            } else if is_focused {
                                format!("{}|", f.value)
                            } else {
                                f.value.clone()
                            };
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm()
                                .text_color(if is_empty { panel_muted } else { panel_text })
                                .cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if let Some(sid) = session_id {
                                        mb_focus.emit(UiIntent::FormFocusField {
                                            session_id: sid,
                                            frame_id: fid,
                                            index: idx,
                                        });
                                    }
                                })
                                .child(SharedString::from(display_val))
                                .into_any_element()
                        }
                    };

                    fields_col = fields_col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(label_row)
                            .child(control)
                            .when_some(err, |d, e| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme.error))
                                        .child(SharedString::from(e)),
                                )
                            }),
                    );
                }

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(fields_col)
            }
            None => div().flex_1(),
        };

        let shortcut_hint = self
            .snapshot
            .active_view
            .as_ref()
            .and_then(script_editor::footer)
            .map(String::from)
            .unwrap_or_else(|| match &self.snapshot.active_view {
                Some(ViewNode::Form { submit_label, .. }) => format!(
                    "Tab Next   ·   Shift+Tab Prev   ·   {mod_label}Enter {submit_label}   ·   Esc Back"
                ),
                Some(ViewNode::Grid { .. }) => {
                    format!("←↑↓→ Move   ·   Enter Run   ·   {mod_label}K Actions   ·   Esc Back")
                }
                _ => format!("Enter Run   ·   {mod_label}K Actions   ·   Esc Back/Hide"),
            });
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
            .when_some(theme.family.clone(), |d, family| d.font_family(family))
            .text_base()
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
            if let Some(
                ViewNode::List {
                    frame_id,
                    filter: Some(f),
                    ..
                }
                | ViewNode::Grid {
                    frame_id,
                    filter: Some(f),
                    ..
                },
            ) = &self.snapshot.active_view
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
                    .bg(rgb(theme.panel))
                    .border_1()
                    .border_color(border)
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
                            .bg(rgb(if is_sel { theme.selection } else { theme.panel }))
                            .text_xs()
                            .text_color(if is_sel { rgb(theme::readable(theme.text, theme.selection)) } else { panel_muted })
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
            root = root.child(render_action_panel(ap, &theme));
        }
        if let Some(confirm) = &self.snapshot.confirmation {
            root = root.child(render_confirmation_dialog(confirm, &theme));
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
                    .bg(rgb(theme.panel))
                    .text_color(panel_text)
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
                    .bg(rgb(theme.panel))
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(panel_text)
                    .child(SharedString::from(hud.message.clone())),
            );
        }

        if let Some(confetti) = &self.confetti {
            let now = Instant::now();
            if confetti.is_active(self.snapshot.lock_epoch, now) {
                let elapsed_secs = now.saturating_duration_since(confetti.started_at).as_secs_f32();
                let progress = confetti.progress(now);
                let particles = confetti.particles.clone();
                root = root.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let alpha =
                                ((1.0 - progress * progress) * 255.0).clamp(0.0, 255.0) as u32;
                            if alpha == 0 {
                                return;
                            }
                            for p in &particles {
                                let x = bounds.origin.x
                                    + bounds.size.width * p.x0
                                    + px(p.vx * elapsed_secs);
                                let y = bounds.origin.y
                                    + bounds.size.height * p.y0
                                    + px(p.vy * elapsed_secs
                                        + 0.5 * p.gravity * elapsed_secs * elapsed_secs);
                                if y < bounds.origin.y - px(20.0)
                                    || y > bounds.origin.y + bounds.size.height
                                {
                                    continue;
                                }
                                let w = p.width
                                    * (0.45
                                        + 0.55 * (elapsed_secs * 9.0 + p.x0 * 12.0).cos().abs());
                                window.paint_quad(gpui::fill(
                                    Bounds::new(point(x, y), size(px(w), px(p.height))),
                                    rgba((p.color << 8) | alpha),
                                ));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
            }
        }

        root
    }
}

fn render_action_panel(ap: &ActionPanelModel, theme: &theme::Theme) -> gpui::Div {
    let mut col = div()
        .absolute()
        .bottom(px(38.0))
        .right(px(14.0))
        .w(px(if ap.target_item_id.is_none() { 540.0 } else { 280.0 }))
        .p(px(8.0))
        .rounded(px(10.0))
        .bg(rgb(theme.panel))
        .border_1()
        .border_color(rgb(theme.border))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_xs()
                .text_color(rgb(theme::readable(theme.muted, theme.panel)))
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
        let surface = if selected { theme.accent } else { theme.panel };
        col = col.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(rgb(surface))
                .flex()
                .justify_between()
                .text_sm()
                .text_color(rgb(theme::readable(theme.text, surface)))
                .child(div().truncate().child(SharedString::from(act.title.clone())))
                .when_some(act.shortcut.clone(), |d, sc| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::readable(theme.muted, surface)))
                            .child(SharedString::from(sc)),
                    )
                }),
        );
    }
    col
}

fn render_confirmation_dialog(c: &ConfirmationDialogModel, theme: &theme::Theme) -> gpui::Div {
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
                .bg(rgb(theme.panel))
                .border_1()
                .border_color(rgb(theme.border))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_base()
                        .text_color(rgb(theme::readable(theme.text, theme.panel)))
                        .child(SharedString::from(c.title.clone())),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme::readable(theme.muted, theme.panel)))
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
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.bg)
                                })
                                .text_color(rgb(if c.focus == ConfirmFocus::Cancel {
                                    theme::readable(theme.text, theme.accent)
                                } else {
                                    theme.text
                                }))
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
