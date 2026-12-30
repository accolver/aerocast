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
    ActionPanelModel, BrainToUi, ConfirmFocus, ConfirmationDialogModel, FormFieldKind, FrameId,
    IconSpec, ListItem, QueryDeleteUnit, UiIntent, UiSnapshot, ViewNode,
};
use gpui::{
    div, img, point, prelude::*, px, rgb, rgba, size, App, Application, AsyncApp, Bounds,
    ClipboardItem, Context, FocusHandle, Focusable, KeyDownEvent, Pixels, QuitMode, ScrollEvent,
    SharedString, TouchPhase, Window, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroize;
mod clipboard_preview;
mod brand_icons;
mod calculator;
mod shortcut_recorder;
mod action_labels;
mod form_pickers;
#[path = "components/adaptive_grid.rs"]
mod adaptive_grid;
mod results;
mod settings;
mod desktop_widgets;
pub use desktop_widgets::{DesktopAction, DesktopPanel};
mod floating;
#[path = "components/focus.rs"]
mod focus;
#[path = "components/footer.rs"]
mod footer;
mod icons;
mod vector_icons;
#[cfg(target_os = "macos")]
mod macos_blur;
mod markdown;
mod motion;
mod navigation;
mod theme;

fn effective_window_background(
    theme: &theme::Theme,
    #[cfg(target_os = "macos")] mac_blur: macos_blur::MacBlurState,
) -> gpui::WindowBackgroundAppearance {
    #[cfg(target_os = "macos")]
    {
        macos_blur::effective_background(theme, mac_blur)
    }
    #[cfg(not(target_os = "macos"))]
    {
        theme.window_background()
    }
}

const OVERLAY_WIDTH: f32 = 740.0;
const OVERLAY_HEIGHT: f32 = 470.0;
/// Vertical offset from the top of the visible display area (matches Raycast's upper-third placement).
const OVERLAY_TOP_FRACTION: f32 = 0.13;
const LINUX_APP_ID: &str = "io.aerocast.AeroCast";

fn overlay_bounds(cx: &App, target: gpui::Size<Pixels>) -> Bounds<Pixels> {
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
#[cfg(target_os = "macos")]
mod mac_display;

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
    desktop_panel: Option<DesktopPanel>,
    desktop_changed: bool,
    waiter: Option<std::task::Waker>,
    pending_edits: std::collections::HashMap<String, VecDeque<zeroize::Zeroizing<String>>>,
    pending_focus: VecDeque<usize>,
    theme: theme::Theme,
    light_theme: Option<theme::Theme>,
    navigation_mode: cast_config::NavigationMode,
    show_hyper: bool,
    #[cfg(target_os = "macos")]
    auto_switch_input_source: bool,
    page_navigation: bool,
    #[cfg(target_os = "macos")]
    launcher_display: cast_config::LauncherDisplay,
    revision: u64,
    snapshot: UiSnapshot,
    purged: bool,
    clipboard: VecDeque<String>,
    activated_copy: Option<ActivatedCopy>,
    confetti_seq: u64,
    confetti_epoch: Option<u64>,
}

impl MailboxState {
    fn wake(&mut self) {
        if let Some(waker) = self.waiter.take() {
            waker.wake();
        }
    }

    fn reconcile_edits(&mut self, next: &mut UiSnapshot) {
        let same_session = next.visible
            && next.session_id == self.snapshot.session_id
            && next.lock_epoch == self.snapshot.lock_epoch
            && next.action_panel.is_none()
            && next.confirmation.is_none();
        let (
            Some(ViewNode::Form {
                frame_id: old,
                fields: previous,
                ..
            }),
            Some(ViewNode::Form {
                frame_id,
                fields,
                focused_index,
                ..
            }),
        ) = (&self.snapshot.active_view, &mut next.active_view)
        else {
            self.pending_edits.clear();
            self.pending_focus.clear();
            return;
        };
        if !same_session || old != frame_id {
            self.pending_edits.clear();
            self.pending_focus.clear();
            return;
        }
        if previous
            .iter()
            .map(|f| &f.id)
            .ne(fields.iter().map(|f| &f.id))
        {
            self.pending_focus.clear();
        }
        if let Some(i) = self.pending_focus.iter().position(|i| i == focused_index) {
            self.pending_focus.drain(..=i);
        }
        if let Some(index) = self.pending_focus.back() {
            *focused_index = *index;
        }
        self.pending_edits.retain(|id, queue| {
            let Some(field) = fields.iter_mut().find(|f| &f.id == id) else {
                return false;
            };
            // Snapshots can be coalesced. Retire through the first matching echo.
            if let Some(i) = queue.iter().position(|v| **v == field.value) {
                queue.drain(..=i);
            }
            if let Some(latest) = queue.back() {
                field.value.zeroize();
                field.value.push_str(latest);
                true
            } else {
                false
            }
        });
    }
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
        for jpeg in pane.thumbnails.values_mut() {
            jpeg.zeroize();
        }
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
#[cfg(test)]
mod audit_tests;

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
                desktop_panel: None,
                desktop_changed: false,
                waiter: None,
                pending_edits: Default::default(),
                pending_focus: Default::default(),
                theme: theme::Theme::resolve("dark", None),
                light_theme: None,
                navigation_mode: Default::default(),
                show_hyper: false,
                #[cfg(target_os = "macos")]
                auto_switch_input_source: false,
                page_navigation: true,
                #[cfg(target_os = "macos")]
                launcher_display: Default::default(),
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
                state.reconcile_edits(&mut snap);
                clear_private_text(&mut state.snapshot);
                if snap.lock_epoch > epoch {
                    state.desktop_changed |= state.desktop_panel.take().is_some();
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
                state.desktop_changed |= state.desktop_panel.take().is_some();
                state.pending_edits.clear();
                state.pending_focus.clear();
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
                    state.wake();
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
        state.wake();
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
        state.wake();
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

    // A key may arrive between an optimistic focus/edit and GPUI's next render.
    fn sync_form_input(&self, painted: &mut UiSnapshot) {
        let Some(ViewNode::Form {
            frame_id,
            fields,
            focused_index,
            ..
        }) = &mut painted.active_view
        else {
            return;
        };
        let state = self.latest.lock().expect("mailbox lock");
        if state.snapshot.session_id == painted.session_id
            && state.snapshot.lock_epoch == painted.lock_epoch
            && let Some(ViewNode::Form {
                frame_id: current,
                fields: latest,
                focused_index: focus,
                ..
            }) = &state.snapshot.active_view
            && current == frame_id
            && let Some(new) = latest.get(*focus)
            && let Some(index) = fields.iter().position(|f| f.id == new.id)
        {
            *focused_index = index;
            let field = &mut fields[index];
            if field.value != new.value {
                field.value.zeroize();
                field.value.push_str(&new.value);
            }
        }
    }

    pub fn emit(&self, intent: UiIntent) {
        if let UiIntent::FormEditField {
            session_id,
            frame_id,
            ..
        }
        | UiIntent::FormMoveFocus {
            session_id,
            frame_id,
            ..
        }
        | UiIntent::FormFocusField {
            session_id,
            frame_id,
            ..
        } = &intent
        {
            let mut state = self.latest.lock().expect("mailbox lock");
            let snap = &mut state.snapshot;
            if snap.visible
                && snap.session_id == Some(*session_id)
                && snap.action_panel.is_none()
                && snap.confirmation.is_none()
                && let Some(ViewNode::Form {
                    frame_id: current,
                    fields,
                    focused_index,
                    ..
                }) = &mut snap.active_view
                && current == frame_id
                && !fields.is_empty()
            {
                if let UiIntent::FormEditField {
                    field_id, value, ..
                } = &intent
                {
                    if let Some(field) = fields.iter_mut().find(|f| &f.id == field_id) {
                        field.value.zeroize();
                        field.value.push_str(value);
                        let edits = state.pending_edits.entry(field_id.clone()).or_default();
                        if edits.len() >= 32 {
                            edits.pop_front();
                        }
                        edits.push_back(zeroize::Zeroizing::new(value.clone()));
                    }
                } else {
                    let index = match &intent {
                        UiIntent::FormFocusField { index, .. } if *index < fields.len() => *index,
                        UiIntent::FormMoveFocus { delta, .. } => (*focused_index as i64
                            + i64::from(*delta))
                        .rem_euclid(fields.len() as i64)
                            as usize,
                        _ => *focused_index,
                    };
                    if *focused_index != index {
                        *focused_index = index;
                        if state.pending_focus.len() >= 32 {
                            state.pending_focus.pop_front();
                        }
                        state.pending_focus.push_back(index);
                    }
                }
                state.revision = state.revision.wrapping_add(1);
                state.wake();
            }
        }
        (self.intent_tx)(intent);
    }

    async fn wait_for_work(&self, revision: u64, timer: Option<impl Future<Output = ()>>) {
        let mut timer = std::pin::pin!(timer);
        std::future::poll_fn(|cx| {
            use std::task::Poll;
            let mut state = self.latest.lock().expect("mailbox lock");
            if state.revision != revision
                || state.desktop_changed
                || !state.clipboard.is_empty()
                || state.activated_copy.is_some()
                || timer
                    .as_mut()
                    .as_pin_mut()
                    .is_some_and(|t| t.poll(cx).is_ready())
            {
                state.waiter = None;
                return Poll::Ready(());
            }
            state.waiter = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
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
        .with_assets(vector_icons::IconAssets)
        .with_quit_mode(QuitMode::Explicit);

    app.run(move |cx: &mut App| {
        motion::sync_preference(cx);
        if let Some(cb) = mailbox.on_ready.lock().expect("on_ready").take() {
            cb();
        }

        let (initial_gen, initial_snap) = mailbox.read_latest();
        let mb_poll = mailbox.clone();

        // The mailbox also wakes the application when Linux has no window.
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
            let mut widgets = None;
            let mut was_visible = initial_snap.visible;
            drop(initial_snap);
            loop {
                let delay = open_win.and_then(|handle| {
                    cx.update(|cx| {
                        handle
                            .update(cx, |view, _, _| {
                                if !view.snapshot.visible {
                                    None
                                } else if view.confetti.is_some() {
                                    Some(Duration::from_millis(16))
                                } else if matches!(
                                    view.snapshot.active_view,
                                    Some(
                                        ViewNode::List { .. }
                                            | ViewNode::Grid { .. }
                                            | ViewNode::Form { .. }
                                    )
                                ) {
                                    Some(Duration::from_millis(
                                        530 - (view.cursor_epoch.elapsed().as_millis() % 530)
                                            as u64,
                                    ))
                                } else {
                                    None
                                }
                            })
                            .ok()
                            .flatten()
                    })
                });
                mb_poll
                    .wait_for_work(last_gen, delay.map(|d| cx.background_executor().timer(d)))
                    .await;
                desktop_widgets::sync(cx, &mb_poll, &mut widgets).await;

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
                                if view.tick_confetti() | view.tick_cursor() {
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
                                    view.apply_snapshot(next_snap.clone(), window, confetti_seq, confetti_epoch);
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
                                view.apply_snapshot(next_snap, window, confetti_seq, confetti_epoch);
                                cx.notify();
                                if now_visible && !was_visible {
                                    #[cfg(target_os = "macos")]
                                    {
                                        view.mac_blur.invalidate();
                                    }
                                    view.has_been_active = false;
                                    view.last_shown_at = Some(Instant::now());
                                    #[cfg(target_os = "macos")]
                                    mb_poll.place_launcher(window);
                                    cx.activate(true);
                                    window.activate_window();
                                    view.focus_handle.focus(window, cx);
                                    if window.is_window_active() {
                                        view.has_been_active = true;
                                    }
                                }
                                #[cfg(target_os = "macos")]
                                if !now_visible && was_visible && widgets.is_some() {
                                    mac_display::hide_launcher(window);
                                }
                            });
                            if !now_visible && was_visible && !(cfg!(target_os = "macos") && widgets.is_some()) {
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
    let theme = mailbox.latest.lock().expect("mailbox lock").theme.clone();
    let window_background = effective_window_background(
        &theme,
        #[cfg(target_os = "macos")]
        macos_blur::MacBlurState::Unapplied,
    );
    let target = theme.overlay_size(&snapshot, false);
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    if *layer_shell_supported {
        let mb_clone = mailbox.clone();
        let snap_clone = snapshot.clone();
        let task = cx.update(|cx| {
            let layer_opts = WindowOptions {
                window_background,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    target,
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
        let bounds = overlay_bounds(cx, target);
        let kind = if cfg!(target_os = "linux") {
            WindowKind::Normal
        } else {
            WindowKind::PopUp
        };
        let options = WindowOptions {
            window_background,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: !cfg!(target_os = "macos") || snapshot.visible,
            show: !cfg!(target_os = "macos") || snapshot.visible,
            kind,
            is_movable: true,
            is_resizable: false,
            is_minimizable: false,
            app_id: Some(LINUX_APP_ID.into()),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            #[cfg(target_os = "macos")]
            mb_clone.place_launcher(window);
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
        cx.observe_window_appearance(window, |_: &mut LauncherView, _, cx| cx.notify())
            .detach();
        #[cfg(target_os = "macos")]
        cx.observe_window_activation(window, |view: &mut LauncherView, window, _| {
            view.update_input_source(view.snapshot.visible && window.is_window_active());
        })
        .detach();
        if overlay_opts.dismiss_on_blur {
            cx.observe_window_activation(window, |view: &mut LauncherView, window, cx| {
                let active = window.is_window_active();
                tracing::debug!(
                    active,
                    has_been_active = view.has_been_active,
                    visible = view.snapshot.visible,
                    "overlay window activation changed"
                );
                if active {
                    view.has_been_active = true;
                } else if view.has_been_active && view.snapshot.visible {
                    let shown = view.last_shown_at;
                    if let Some(delay) =
                        shown.and_then(|t| Duration::from_millis(250).checked_sub(t.elapsed()))
                    {
                        cx.spawn_in(window, async move |weak, cx| {
                            cx.background_executor().timer(delay).await;
                            let _ = cx.update(|window, cx| {
                                let _ = weak.update(cx, |view, _| {
                                    if view.snapshot.visible
                                        && view.last_shown_at == shown
                                        && view.has_been_active
                                        && !window.is_window_active()
                                    {
                                        view.has_been_active = false;
                                        view.mailbox.emit(UiIntent::BlurHide);
                                    }
                                });
                            });
                        })
                        .detach();
                    } else {
                        view.has_been_active = false;
                        view.mailbox.emit(UiIntent::BlurHide);
                    }
                }
            })
            .detach();
        }

        let (confetti_seq, confetti_epoch) = mailbox.confetti_state();
        let initial_confetti = (snapshot.visible && confetti_epoch == Some(snapshot.lock_epoch))
            .then(|| ConfettiOverlay::new(snapshot.lock_epoch, confetti_seq, Instant::now()));
        let initially_visible = snapshot.visible;

        LauncherView {
            #[cfg(target_os = "macos")]
            input_source: cast_backend_macos::input_source::Session::new(
                initially_visible && window.is_window_active() && mailbox.auto_switch_input_source(),
            ),
            requested_size: None,
            background: None,
            #[cfg(target_os = "macos")]
            mac_blur: macos_blur::MacBlurState::Unapplied,
            mailbox,
            snapshot,
            focus_handle: focus,
            has_been_active: initially_visible && window.is_window_active(),
            last_shown_at: initially_visible.then(Instant::now),
            icons: icons::IconCache::default(),
            scroll: results::Scroll::default(),
            viewport: None,
            form_scroll: gpui::ScrollHandle::new(),
            form_focus: None,
            settings_nav: gpui::ScrollHandle::new(),
            settings_group: None,
            list_scroll_accum: 0.0,
            action_panel_scroll_accum: 0.0,
            preview_image: clipboard_preview::PreviewImageCache::default(),
            clipboard_icons: Default::default(),
            app_menu: None,
            filter_menu_open: false,
            open_calendar: None,
            form_menu: None,
            confetti: initial_confetti,
            last_confetti_seq: confetti_seq,
            cursor_epoch: Instant::now(),
            cursor_visible: true,
        }
    })
}

struct LauncherView {
    #[cfg(target_os = "macos")]
    input_source: cast_backend_macos::input_source::Session,
    requested_size: Option<gpui::Size<Pixels>>,
    background: Option<gpui::WindowBackgroundAppearance>,
    #[cfg(target_os = "macos")]
    mac_blur: macos_blur::MacBlurState,
    mailbox: UiMailbox,
    snapshot: UiSnapshot,
    focus_handle: FocusHandle,
    has_been_active: bool,
    last_shown_at: Option<Instant>,
    icons: icons::IconCache,
    scroll: results::Scroll,
    viewport: Option<gpui::Size<Pixels>>,
    form_scroll: gpui::ScrollHandle,
    form_focus: Option<(usize, Option<usize>, bool, usize)>,
    settings_nav: gpui::ScrollHandle,
    settings_group: Option<usize>,
    list_scroll_accum: f32,
    action_panel_scroll_accum: f32,
    preview_image: clipboard_preview::PreviewImageCache,
    clipboard_icons: clipboard_preview::RowImages,
    app_menu: Option<floating::Menu>,
    filter_menu_open: bool,
    open_calendar: Option<(FrameId, String, i16, i8)>,
    form_menu: Option<usize>,
    confetti: Option<ConfettiOverlay>,
    last_confetti_seq: u64,
    cursor_epoch: Instant,
    cursor_visible: bool,
}

impl LauncherView {
    #[cfg(target_os = "macos")]
    fn update_input_source(&mut self, active: bool) {
        self.input_source.update(active && self.mailbox.auto_switch_input_source());
    }

    fn apply_snapshot(
        &mut self,
        next_snap: UiSnapshot,
        window: &mut Window,
        confetti_seq: u64,
        confetti_epoch: Option<u64>,
    ) {
        #[cfg(target_os = "macos")]
        self.update_input_source(next_snap.visible && window.is_window_active());
        if next_snap.lock_epoch > self.snapshot.lock_epoch {
            self.icons.purge(window);
            self.preview_image.purge(window);
            self.confetti = None;
        }
        if !next_snap.visible {
            self.has_been_active = false;
            self.last_shown_at = None;
            self.preview_image.purge(window);
            self.confetti = None;
        }
        let prev_frame = self.active_frame_id();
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
                    filter: Some(_),
                    ..
                } | ViewNode::Grid {
                    filter: Some(_),
                    ..
                }
            )
        );
        let reset_frame = !next_snap.visible
            || prev_frame != next_frame
            || next_snap.session_id != self.snapshot.session_id
            || next_snap.lock_epoch != self.snapshot.lock_epoch;
        let query_changed = match (&self.snapshot.active_view, &next_snap.active_view) {
            (Some(ViewNode::List { query: a, .. }), Some(ViewNode::List { query: b, .. }))
            | (Some(ViewNode::Grid { query: a, .. }), Some(ViewNode::Grid { query: b, .. })) => {
                a != b
            }
            _ => false,
        };
        if reset_frame || query_changed {
            self.scroll = results::Scroll::default();
            self.settings_group = None;
        }
        if reset_frame {
            self.form_scroll = gpui::ScrollHandle::new();
            self.form_focus = None;
        }
        self.clipboard_icons.retain(&next_snap, window);
        if reset_frame
            || !matches!(
                &next_snap.active_view,
                Some(ViewNode::List {
                    detail_pane: Some(_),
                    ..
                })
            )
        {
            self.preview_image.purge(window);
        }
        let dismiss_menus =
            reset_frame || next_snap.action_panel.is_some() || next_snap.confirmation.is_some();
        if dismiss_menus || !has_filter {
            self.filter_menu_open = false;
        }
        if dismiss_menus {
            self.open_calendar = None;
            self.form_menu = None;
            self.app_menu = None;
            self.list_scroll_accum = 0.0;
        }
        let reset_ap_scroll = reset_frame
            || next_snap.action_panel.is_none()
            || self.snapshot.action_panel.as_ref().map(|ap| ap.revision)
                != next_snap.action_panel.as_ref().map(|ap| ap.revision);
        if reset_ap_scroll {
            self.action_panel_scroll_accum = 0.0;
        }
        clear_private_text(&mut self.snapshot);
        self.snapshot = next_snap;
        self.sync_confetti(confetti_seq, confetti_epoch);
        self.reset_cursor();
    }

    fn on_list_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Rows handle the gesture before the virtual viewport's native scroll:
        // selection drives the viewport, never two independent offsets.
        cx.stop_propagation();
        if self.app_menu.is_some()
            || self.filter_menu_open
            || self.snapshot.action_panel.is_some()
            || self.snapshot.confirmation.is_some()
        {
            return;
        }
        let Some(ViewNode::List {
            frame_id,
            view_gen,
            sections,
            selected_index,
            ..
        }) = &self.snapshot.active_view
        else {
            return;
        };
        if ev.touch_phase == TouchPhase::Started {
            self.list_scroll_accum = 0.0;
        }
        let delta_y = ev.delta.pixel_delta(window.line_height()).y.into();
        let steps = accumulate_list_scroll(&mut self.list_scroll_accum, delta_y);
        if steps == 0 {
            return;
        }
        let len = sections.iter().map(|s| s.items.len()).sum();
        if let (Some(session_id), Some(index)) = (
            self.snapshot.session_id,
            apply_list_scroll_index(*selected_index, len, steps),
        ) {
            self.mailbox.emit(UiIntent::SelectIndex {
                session_id,
                frame_id: *frame_id,
                view_gen: *view_gen,
                index,
            });
        }
    }

    fn on_action_panel_scroll(
        &mut self,
        ev: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        if self.snapshot.action_panel.is_none() || self.snapshot.confirmation.is_some() {
            return;
        }
        if ev.touch_phase == TouchPhase::Started {
            self.action_panel_scroll_accum = 0.0;
        }
        let delta = accumulate_action_panel_scroll(&mut self.action_panel_scroll_accum, ev.delta);
        if ev.touch_phase == TouchPhase::Ended {
            self.action_panel_scroll_accum = 0.0;
        }
        if delta != 0
            && let Some(session_id) = self.snapshot.session_id
        {
            self.mailbox
                .emit(UiIntent::ActionPanelMove { session_id, delta });
        }
    }

    fn reset_cursor(&mut self) {
        self.cursor_epoch = Instant::now();
        self.cursor_visible = true;
    }

    fn tick_cursor(&mut self) -> bool {
        if !self.snapshot.visible {
            return false;
        }
        let next = ((self.cursor_epoch.elapsed().as_millis() / 530) % 2) == 0;
        if next != self.cursor_visible {
            self.cursor_visible = next;
            true
        } else {
            false
        }
    }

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
        self.reset_cursor();
        let Some(session_id) = self.snapshot.session_id else {
            return;
        };

        let key = navigation::resolve(self.mailbox.navigation_mode(), &event.keystroke);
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

        if let Some(panel) = &self.snapshot.action_panel
            && shortcut_recorder::consume(panel, session_id, event, &self.mailbox)
        {
            return;
        }
        if let (Some(send), Some(view)) = (&self.mailbox.script_edit, &self.snapshot.active_view) {
            if script_editor::consume(send, session_id, view, &event.keystroke) {
                return;
            }
        }
        if matches!(key, "pageup" | "pagedown")
            && !self.mailbox.latest.lock().expect("mailbox lock").page_navigation
        {
            return;
        }
        if self.snapshot.action_panel.is_none() && self.menu_key(event, key, _cx) {
            return;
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
                "pageup" | "pagedown" => {
                    let size = self.mailbox.latest.lock().expect("mailbox lock").theme.size;
                    self.mailbox.emit(UiIntent::ActionPanelMove {
                        session_id,
                        delta: navigation::page_delta(
                            key,
                            ap.selected_index,
                            ap.actions.len(),
                            navigation::panel_rows(size),
                        ),
                    });
                }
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
                "actions" => {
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
        if self.form_menu.take().is_some() {
            _cx.notify();
            if key == "escape" { return; }
        }
        if key == "escape" {
            if self.filter_menu_open {
                self.filter_menu_open = false;
                _cx.notify();
                return;
            }
            if self.open_calendar.is_some() {
                self.open_calendar = None;
                _cx.notify();
                return;
            }
            self.mailbox.emit(UiIntent::Escape { session_id });
            return;
        }

        // 3b. Native Form view takes keyboard ownership before List/Grid shortcuts
        if key == "tab" && self.open_calendar.take().is_some() {
            _cx.notify();
        }
        self.mailbox.sync_form_input(&mut self.snapshot);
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
                            let calendar = self.snapshot.breadcrumbs.last().is_some_and(|id| id == "builtin.calendar");
                            match &field.kind {
                                FormFieldKind::Dropdown { .. } if calendar && field.id == "duration"
                                    && fields.iter().any(|f| f.id == "time" && form_pickers::is_all_day(&f.value)) => {}
                                FormFieldKind::TimePicker if calendar && is_space => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: if form_pickers::is_all_day(&field.value) {
                                            "9:00 AM".into()
                                        } else {
                                            form_pickers::ALL_DAY_VALUE.into()
                                        },
                                    });
                                }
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
                            FormFieldKind::DatePicker => match key {
                                "up" => {
                                    let delta = if mods.shift { 7 } else { 1 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, delta),
                                    });
                                }
                                "down" => {
                                    let delta = if mods.shift { -7 } else { -1 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, delta),
                                    });
                                }
                                "right" => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, 1),
                                    });
                                }
                                "left" => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_date(&field.value, -1),
                                    });
                                }
                                _ if is_space => {
                                    let is_same = self.open_calendar.as_ref().is_some_and(
                                        |(f, id, _, _)| *f == *frame_id && id == &field.id,
                                    );
                                    if is_same {
                                        self.open_calendar = None;
                                    } else {
                                        let d = form_pickers::parse_date_prefix(&field.value)
                                            .unwrap_or_else(form_pickers::local_today);
                                        self.open_calendar =
                                            Some((*frame_id, field.id.clone(), d.year(), d.month()));
                                    }
                                    _cx.notify();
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
                                    if let Some(ch) = &event.keystroke.key_char
                                        && !ch.is_empty()
                                        && ch.chars().all(|c| c.is_ascii_digit() || c == '-')
                                        && field.value.len() + ch.len() <= 10
                                    {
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
                                _ => {}
                            },
                            FormFieldKind::TimePicker => match key {
                                "up" | "right" => {
                                    let delta = if mods.shift { 60 } else { 15 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_time(&field.value, delta),
                                    });
                                }
                                "down" | "left" => {
                                    let delta = if mods.shift { -60 } else { -15 };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::step_time(&field.value, delta),
                                    });
                                }
                                "a" | "A" if !mod_pressed && !mods.alt => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::set_meridiem(&field.value, false),
                                    });
                                }
                                "p" | "P" if !mod_pressed && !mods.alt => {
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: form_pickers::set_meridiem(&field.value, true),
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
                                    let next = if form_pickers::is_all_day(&field.value) {
                                        String::new()
                                    } else {
                                        let (mut clock, _) =
                                            form_pickers::split_time_display(&field.value);
                                        clock.pop();
                                        form_pickers::apply_time_edit(&field.value, &clock)
                                    };
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
                                    });
                                }
                                _ if !mod_pressed && !mods.alt => {
                                    if let Some(ch) = &event.keystroke.key_char
                                        && !ch.is_empty()
                                        && ch.chars().all(|c| c.is_ascii_digit() || c == ':')
                                    {
                                        let (mut clock, _) =
                                            if form_pickers::is_all_day(&field.value) {
                                                (String::new(), None)
                                            } else {
                                                form_pickers::split_time_display(&field.value)
                                            };
                                        if clock.len() + ch.len() <= 5 {
                                            clock.push_str(ch);
                                            let next =
                                                form_pickers::apply_time_edit(&field.value, &clock);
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
                            FormFieldKind::Text
                            | FormFieldKind::Password
                            | FormFieldKind::TextArea => match key {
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
                                "backspace" | "delete" if word_delete_mod => {
                                    let mut next = field.value.clone();
                                    form_pickers::pop_word(&mut next);
                                    self.mailbox.emit(UiIntent::FormEditField {
                                        session_id,
                                        frame_id: *frame_id,
                                        field_id: field.id.clone(),
                                        value: next,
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

        if key == "actions" {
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
                let action_idx = usize::from(mod_pressed);
                let action_id = actions
                    .get(action_idx)
                    .or_else(|| actions.first())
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
                "pagedown" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: 3 * cols,
                }),
                "pageup" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: -3 * cols,
                }),
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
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
                    if let Some(idx) = quick_select_index(
                        key,
                        mods.platform,
                        mods.control,
                        mods.alt,
                        mods.shift,
                        cfg!(target_os = "macos"),
                    ) {
                        if let Some(item) = results::item_at(sections, idx) {
                            if let Some(action) = item.actions.first() {
                                self.mailbox.emit(UiIntent::SelectIndex {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    index: idx,
                                });
                                self.mailbox.emit(UiIntent::ActivateSelection {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    target_item_id: item.id.clone(),
                                    action_id: action.id.clone(),
                                });
                            }
                        }
                    } else if !mod_pressed && !mods.alt {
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

        if key == "v" && mod_pressed
            && let Some(ViewNode::List { settings: true, query, frame_id, .. }) = &self.snapshot.active_view
            && let Some((field, _)) = query.split_once(' ')
            && cast_protocol::appearance::COLORS.contains(&field)
        {
            if let Some(text) = _cx.read_from_clipboard().and_then(|item| item.text()) {
                let hex = text.trim().strip_prefix('#').unwrap_or(text.trim());
                if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    self.mailbox.emit(UiIntent::QueryChanged {
                        session_id, frame_id: *frame_id, query: format!("{field} #{hex}"),
                    });
                }
            }
            return;
        }
        if self.settings_key(event, key) {
            return;
        }
        if let Some(ViewNode::List {
            frame_id,
            view_gen,
            sections,
            selected_index,
            checklist,
            ..
        }) = &self.snapshot.active_view
        {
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
                "pageup" | "pagedown" => self.mailbox.emit(UiIntent::MoveSelection {
                    session_id,
                    frame_id: *frame_id,
                    view_gen: *view_gen,
                    delta: navigation::page_delta(
                        key,
                        *selected_index,
                        sections.iter().map(|s| s.items.len()).sum(),
                        8,
                    ),
                }),
                "enter" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
                        let action_idx = if mod_pressed && mods.shift {
                            2
                        } else {
                            usize::from(mod_pressed)
                        };
                        let action = item
                            .actions
                            .get(action_idx)
                            .or_else(|| mod_pressed.then(|| item.actions.get(1)).flatten())
                            // In a checklist, ⌘↵ means Save; never fall back to toggling.
                            .or_else(|| {
                                (!mod_pressed || checklist.is_none())
                                    .then(|| item.actions.first())
                                    .flatten()
                            });
                        if let Some(action) = action {
                            self.mailbox.emit(UiIntent::ActivateSelection {
                                session_id,
                                frame_id: *frame_id,
                                view_gen: *view_gen,
                                target_item_id: item.id.clone(),
                                action_id: action.id.clone(),
                            });
                        }
                    } else if !mod_pressed && sections.iter().all(|s| s.items.is_empty()) {
                        self.mailbox.emit(UiIntent::SubmitCurrentPath {
                            session_id,
                            frame_id: *frame_id,
                            view_gen: *view_gen,
                        });
                    }
                }
                "tab" => {
                    if let Some(item) = selected_index.and_then(|i| results::item_at(sections, i)) {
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
                    if let Some(idx) = quick_select_index(
                        key,
                        mods.platform,
                        mods.control,
                        mods.alt,
                        mods.shift,
                        cfg!(target_os = "macos"),
                    ) {
                        if let Some(item) = results::item_at(sections, idx) {
                            if let Some(action) = item.actions.first() {
                                self.mailbox.emit(UiIntent::SelectIndex {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    index: idx,
                                });
                                self.mailbox.emit(UiIntent::ActivateSelection {
                                    session_id,
                                    frame_id: *frame_id,
                                    view_gen: *view_gen,
                                    target_item_id: item.id.clone(),
                                    action_id: action.id.clone(),
                                });
                            }
                        }
                    } else if !mod_pressed && !mods.alt {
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

fn quick_select_index(
    key: &str,
    platform: bool,
    control: bool,
    alt: bool,
    shift: bool,
    is_macos: bool,
) -> Option<usize> {
    if alt || shift {
        return None;
    }
    let allowed_mod = if is_macos {
        platform && !control
    } else {
        platform || control
    };
    if !allowed_mod {
        return None;
    }
    match key {
        "1" => Some(0),
        "2" => Some(1),
        "3" => Some(2),
        "4" => Some(3),
        "5" => Some(4),
        "6" => Some(5),
        "7" => Some(6),
        "8" => Some(7),
        "9" => Some(8),
        _ => None,
    }
}

fn render_editable_text(
    text: &str,
    placeholder: &str,
    focused: bool,
    cursor_visible: bool,
    text_color: gpui::Rgba,
    muted_color: gpui::Rgba,
    caret: gpui::Div,
    caret_height: f32,
) -> gpui::Div {
    let mut row = div().flex().items_center().min_h(px(caret_height));
    let caret = caret
        .h(px(caret_height))
        .when(!cursor_visible, |d| d.opacity(0.));
    if text.is_empty() {
        if focused {
            row = row.child(caret);
        }
        row = row.child(
            div()
                .text_color(muted_color)
                .child(SharedString::from(placeholder.to_owned())),
        );
    } else {
        row = row.child(
            div()
                .text_color(text_color)
                .child(SharedString::from(text.to_owned())),
        );
        if focused {
            row = row.child(caret);
        }
    }
    row
}

fn is_dot_reference(raw: &str) -> bool {
    let s = raw.trim();
    if !s.contains('.') || s.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = s.split('.');
    let first = parts.next().unwrap_or("");
    if first.is_empty() || !parts.any(|p| !p.is_empty()) {
        return false;
    }
    if matches!(
        first.to_ascii_lowercase().as_str(),
        "builtin" | "core" | "ext" | "plugin" | "com" | "org" | "io" | "dev" | "net" | "app"
    ) {
        return true;
    }
    s.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_'))
        && s.rsplit('.')
            .next()
            .is_some_and(|last| last.bytes().any(|b| b.is_ascii_alphabetic()))
}

pub(crate) fn humanize_breadcrumb(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !is_dot_reference(trimmed) {
        return Some(trimmed.to_owned());
    }
    let segment = trimmed
        .rsplit('.')
        .find(|part| !part.is_empty())
        .unwrap_or(trimmed);
    let words: Vec<String> = segment
        .split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| match w.to_ascii_lowercase().as_str() {
            "ai" => "AI".to_owned(),
            "api" => "API".to_owned(),
            "cli" => "CLI".to_owned(),
            "id" => "ID".to_owned(),
            "ssh" => "SSH".to_owned(),
            "ui" => "UI".to_owned(),
            "url" => "URL".to_owned(),
            _ => {
                let mut chars = w.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = String::with_capacity(w.len());
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                        out
                    }
                    None => String::new(),
                }
            }
        })
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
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
        motion::sync_preference(cx);
        let theme = self.mailbox.window_theme(_window.appearance());
        if self.snapshot.visible {
            let mut target = theme.overlay_size(&self.snapshot, self.app_menu.is_some());
            if let Some(display) = _window.display(cx) {
                target = target.min(&display.visible_bounds().size);
            }
            if self.requested_size != Some(target) {
                self.requested_size = Some(target);
                if _window.viewport_size() != target {
                    _window.resize(target);
                }
            }
        }
        _window.set_rem_size(px(theme.size));
        let appearance = effective_window_background(
            &theme,
            #[cfg(target_os = "macos")]
            self.mac_blur,
        );
        if self.background != Some(appearance) {
            _window.set_background_appearance(appearance);
            self.background = Some(appearance);
            #[cfg(target_os = "macos")]
            {
                self.mac_blur.invalidate();
            }
        }
        #[cfg(target_os = "macos")]
        {
            let target_blur = macos_blur::target_radius(theme.glass, theme.opacity);
            if let macos_blur::BlurStep::Apply(radius) = self.mac_blur.next_step(target_blur) {
                let result = macos_blur::apply(_window, radius);
                if let Err(macos_blur::BlurError::Failed(ref err)) = result {
                    tracing::warn!("macOS WindowServer blur unavailable: {err}");
                }
                match self.mac_blur.record_result(radius, result) {
                    macos_blur::ApplyOutcome::Done => {}
                    macos_blur::ApplyOutcome::RetryNextFrame => {
                        let entity = cx.entity().downgrade();
                        _window.on_next_frame(move |_, cx| {
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        });
                    }
                    macos_blur::ApplyOutcome::FallbackToAppKitBlur => {
                        if self.background != Some(gpui::WindowBackgroundAppearance::Blurred) {
                            _window.set_background_appearance(
                                gpui::WindowBackgroundAppearance::Blurred,
                            );
                            self.background = Some(gpui::WindowBackgroundAppearance::Blurred);
                        }
                    }
                }
            }
        }
        let bg = theme.surface();
        let border = rgb(theme.border);
        let text_primary = rgb(theme.text);
        let text_muted = rgb(theme.muted);
        let panel_text = rgb(theme::readable(theme.text, theme.panel));
        let panel_muted = rgb(theme::readable(theme.muted, theme.panel));
        let menu_closed = self.app_menu.is_none();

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
        // Compact mode and its menus resize asynchronously. Recheck focus
        // when the actual viewport changes, not just when resize is requested.
        let viewport = _window.viewport_size();
        if self.viewport != Some(viewport) {
            self.viewport = Some(viewport);
            self.scroll.viewport_changed();
            self.settings_group = None;
            self.form_focus = None;
        }
        let content = match &self.snapshot.active_view {
            Some(ViewNode::List { settings: true, .. }) => self.settings_panel(&theme, cx),
            Some(ViewNode::List {
                search_placeholder,
                query,
                sections,
                selected_index,
                empty_state,
                is_loading,
                detail_pane,
                filter,
                checklist,
                ..
            }) => {
                let layout = results::Layout::new(sections, 1, *selected_index);
                self.scroll.follow(*selected_index, layout.selected);
                let search_focused = menu_closed
                    && self.snapshot.action_panel.is_none()
                    && self.snapshot.confirmation.is_none();
                let search_display = render_editable_text(
                    query,
                    search_placeholder,
                    search_focused,
                    self.cursor_visible,
                    text_primary,
                    text_muted,
                    focus::stroke(&theme, theme.bg),
                    18.0,
                );

                let mut list_col = div()
                    .id("list-scroll")
                    .flex_1().flex().flex_col().gap(px(2.0))
                    .when(layout.rows != 0 || !theme.compact_home(&self.snapshot), |d| d.p(px(8.0)))
                    .on_scroll(cx.listener(Self::on_list_scroll));
                if layout.rows == 0 {
                    if !*is_loading && !theme.compact_home(&self.snapshot) && let Some(empty) = empty_state {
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
                    let theme = theme.clone();
                    let height = theme.row_height();
                    let rows =
                        gpui::uniform_list(
                            "list-results",
                            layout.rows,
                            cx.processor(move |view, range: std::ops::Range<usize>, _window, cx| {
                                let Some(ViewNode::List {
                                    sections,
                                    frame_id,
                                    view_gen,
                                    selected_index,
                                    detail_pane,
                                    checklist,
                                    ..
                                }) = &view.snapshot.active_view
                                else {
                                    return Vec::new();
                                };
                                let mut rows = Vec::with_capacity(range.len());
                                for index in range {
                                    let Some(row) = layout.row(index, sections) else {
                                        break;
                                    };
                                    let section = &sections[row.section];
                                    let container = div()
                                        .on_scroll(cx.listener(Self::on_list_scroll))
                                        .w_full()
                                        .h(px(height))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .justify_center();
                                    if row.header {
                                        rows.push(
                                            container
                                                .px(px(12.))
                                                .text_xs()
                                                .text_color(text_muted)
                                                .child(SharedString::from(
                                                    section.title.clone().unwrap_or_default(),
                                                )),
                                        );
                                        continue;
                                    }
                                    let Some(item) = section.items.get(row.start) else {
                                        break;
                                    };
                                    let abs_idx = row.absolute;
                                    let selected = *selected_index == Some(abs_idx);
                                    let row_bg = if selected { theme.selection } else { theme.bg };
                                    let row_text = rgb(theme::readable(theme.text, row_bg));
                                    let row_muted = rgb(theme::readable(theme.muted, row_bg));
                                    let syntax = calculator::accent(item);
                                    let badge = vector_icons::backdrop_color(item, &theme, syntax);
                                    let native_icon = detail_pane.as_ref()
                                        .and_then(|pane| view.clipboard_icons.get(pane, &item.id.0))
                                        .or_else(|| view.icons.get_or_load(&item.icon, _window));
                                    let check_state = checklist.as_ref().and_then(|c| {
                                        if c.checked.contains(&item.id) {
                                            Some(true)
                                        } else if c.unchecked.contains(&item.id) {
                                            Some(false)
                                        } else {
                                            None
                                        }
                                    });
                                    let row_icon = match check_state {
                                        Some(on) => render_checkbox(on, &theme, row_bg),
                                        None => vector_icons::render_list_icon(
                                            item,
                                            native_icon,
                                            &theme,
                                            badge,
                                        ),
                                    };
                                    let mb_click = view.mailbox.clone();
                                    let click_item_id = item.id.clone();
                                    let click_action_id =
                                        item.actions.first().map(|a| a.id.clone());
                                    let click_frame = *frame_id;
                                    let click_vgen = *view_gen;

                                    rows.push(container.child(
                                        div()
                                            .id(SharedString::from(format!("row-{abs_idx}")))
                                            .px(px(12.0))
                                            .py(px(theme.padding))
                                            .rounded(px(8.0))
                                            .when(selected, |d| {
                                                d.bg(rgb(row_bg)).child(focus::mark(&theme, row_bg))
                                            })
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
                                                    .child(row_icon)
                                                    .child(
                                                        div()
                                                            .when(detail_pane.is_some(), |d| {
                                                                // Rows without status tags can use the
                                                                // full list column before truncating.
                                                                d.max_w(px(if item.accessories.is_empty() {
                                                                    220.
                                                                } else {
                                                                    175.
                                                                }))
                                                                .truncate()
                                                            })
                                                            .truncate()
                                                            .text_color(row_text)
                                                            .child(SharedString::from(item.title.clone())),
                                                    )
                                                    .when_some(item.subtitle.clone().filter(|_| detail_pane.is_none()), |d, sub| {
                                                        d.child(
                                                            div()
                                                                .truncate()
                                                                .text_color(row_muted)
                                                                .text_sm()
                                                                .child(calculator::expression(sub, syntax, row_bg)),
                                                        )
                                                    }),
                                            )
                                            .child(render_accessories(item, row_muted, &theme)),
                                    ));
                                }
                                rows
                            }),
                        )
                        .track_scroll(&self.scroll.handle)
                        .size_full();
                    list_col = list_col.child(rows);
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
                    .when_some(checklist.as_ref(), |d, c| {
                        let save_key = if cfg!(target_os = "macos") { "⌘↵" } else { "Ctrl+↵" };
                        d.child(
                            div()
                                .px(px(20.0))
                                .py(px(8.0))
                                .border_b_1()
                                .border_color(border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_sm()
                                .child(
                                    div()
                                        .text_color(text_primary)
                                        .child(SharedString::from(format!(
                                            "{} of {} selected",
                                            c.selected, c.total
                                        ))),
                                )
                                .child(div().text_color(text_muted).child(SharedString::from(
                                    if c.selected == 0 {
                                        "↵ Select · choose at least one".to_string()
                                    } else {
                                        format!("↵ Select or unselect · {save_key} Save")
                                    },
                                ))),
                        )
                    })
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
                search_placeholder,
                query,
                columns,
                is_loading,
                sections,
                selected_index,
                empty_state,
                filter,
                ..
            }) => {
                let cols = (*columns).clamp(2, 8) as usize;
                let layout = results::Layout::new(sections, cols, *selected_index);
                self.scroll.follow(*selected_index, layout.selected);
                let search_focused = menu_closed
                    && self.snapshot.action_panel.is_none()
                    && self.snapshot.confirmation.is_none();
                let search_display = render_editable_text(
                    query,
                    search_placeholder,
                    search_focused,
                    self.cursor_visible,
                    text_primary,
                    text_muted,
                    focus::stroke(&theme, theme.bg),
                    18.0,
                );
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
                    .overflow_hidden()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0));

                if layout.rows == 0 && !*is_loading {
                    let (empty_title, empty_desc) = if let Some(empty) = empty_state {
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
                } else if layout.rows != 0 {
                    use adaptive_grid::{Labels, Metrics, GAP, PADDING};
                    let lines = sections
                        .iter()
                        .flat_map(|s| &s.items)
                        .map(|item| {
                            1 + usize::from(item.subtitle.is_some())
                                + usize::from(!item.accessories.is_empty())
                        })
                        .max()
                        .unwrap_or(1);
                    let metrics = Metrics::new(cols, theme.size, lines);
                    // A single section's heading belongs above the virtual list:
                    // uniform_list would repeat its height in every row.
                    let mut populated = sections.iter().filter(|s| !s.items.is_empty());
                    let first = populated.next();
                    let multiple = populated.next().is_some();
                    let heading = first.filter(|_| !multiple).and_then(|s| s.title.clone());
                    let detail = selected_index
                        .and_then(|i| results::item_at(sections, i))
                        .and_then(|item| {
                            let labels = Labels::new(item);
                            Some(format!("{} · {}", labels.subtitle?, labels.detail?))
                        });
                    if heading.is_some() || detail.is_some() {
                        grid_body = grid_body.child(
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(12.))
                                .text_size(px(metrics.font))
                                .line_height(px(metrics.line))
                                .when_some(heading, |d, title| {
                                    d.child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(text_muted)
                                            .child(SharedString::from(title)),
                                    )
                                })
                                .when_some(detail, |d, value| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(text_primary)
                                            .child(SharedString::from(value)),
                                    )
                                }),
                        );
                    }
                    let row_h = metrics.tile + 10. + if multiple && layout.titled {
                        metrics.line + GAP - PADDING
                    } else { 0. };
                    let theme = theme.clone();
                    let rows = gpui::uniform_list(
                        "grid-results",
                        layout.rows,
                        cx.processor(move |view, range: std::ops::Range<usize>, _window, _| {
                            let Some(ViewNode::Grid {
                                sections,
                                frame_id,
                                view_gen,
                                selected_index,
                                ..
                            }) = &view.snapshot.active_view
                            else {
                                return Vec::new();
                            };
                            let mut rows = Vec::with_capacity(range.len());
                            for index in range {
                                let Some(row) = layout.row(index, sections) else {
                                    break;
                                };
                                let sec = &sections[row.section];
                                let header = multiple && row.header;
                                let tile_h = row_h - 10. - if header { metrics.line + GAP } else { 0. };
                                let Some(chunk) = sec
                                    .items
                                    .get(row.start..(row.start + cols).min(sec.items.len()))
                                else {
                                    break;
                                };
                                let mut row_div = div().w_full().flex().gap(px(8.0));
                                for (offset, item) in chunk.iter().enumerate() {
                                    let idx = row.absolute + offset;
                                    let labels = Labels::new(item);
                                    let selected = *selected_index == Some(idx);
                                    let tile_bg = if selected {
                                        theme.selection
                                    } else {
                                        theme.panel
                                    };
                                    let tile_border =
                                        if selected { theme.focus_on(tile_bg) } else { theme.border };
                                    let tile_text = rgb(theme::readable(theme.text, tile_bg));
                                    let tile_muted = rgb(theme::readable(theme.muted, tile_bg));

                                    let native_icon = view.icons.get_or_load(&item.icon, _window);
                                    let grid_badge =
                                        vector_icons::backdrop_color(item, &theme, None);
                                    let visual = vector_icons::render_grid_icon(
                                        item,
                                        native_icon,
                                        &theme,
                                        grid_badge,
                                    );

                                    let mb_click = view.mailbox.clone();
                                    let click_item_id = item.id.clone();
                                    let click_action_id =
                                        item.actions.first().map(|a| a.id.clone());
                                    let click_frame = *frame_id;
                                    let click_vgen = *view_gen;

                                    row_div = row_div.child(
                                        div()
                                            .id(SharedString::from(format!("grid-tile-{idx}")))
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(tile_h))
                                            .px(px(PADDING))
                                            .py(px(if header { PADDING / 2. } else { PADDING }))
                                            .rounded(px(10.0))
                                            .bg(rgb(tile_bg))
                                            .when(selected, |d| d.border_2())
                                            .when(!selected, |d| d.border_1())
                                            .border_color(rgb(tile_border))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .justify_center()
                                            .gap(px(GAP))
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
                                                                        target_item_id:
                                                                            click_item_id.clone(),
                                                                        action_id: aid.clone(),
                                                                    },
                                                                );
                                                            }
                                                        }
                                                    }
                                                },
                                            )
                                            .child(visual)
                                            .child(metrics.label(labels.title, tile_text))
                                            .when(!item.accessories.is_empty(), |d| {
                                                d.child(
                                                    render_accessories(item, tile_muted, &theme)
                                                        .h(px(metrics.line))
                                                        .line_height(px(metrics.line))
                                                        .flex_shrink_0(),
                                                )
                                            })
                                            .when_some(labels.subtitle, |d, sub| {
                                                d.child(metrics.label(sub, tile_muted))
                                            }),
                                    );
                                }
                                for _ in chunk.len()..cols {
                                    row_div = row_div.child(div().flex_1().min_w_0().px(px(PADDING + 1.)));
                                }
                                let mut container = div().w_full().h(px(row_h)).flex().flex_col();
                                if header {
                                    container = container.child(
                                        div().h(px(metrics.line + GAP)).truncate()
                                            .text_size(px(metrics.font)).line_height(px(metrics.line))
                                            .text_color(text_muted).child(
                                            SharedString::from(
                                                sec.title.clone().unwrap_or_default(),
                                            ),
                                        ),
                                    );
                                }
                                rows.push(container.child(row_div));
                            }
                            rows
                        }),
                    )
                    .track_scroll(&self.scroll.handle)
                    .size_full();
                    grid_body = grid_body.child(div().flex_1().min_h_0().child(rows));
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
                frame_id,
                title,
                markdown,
                metadata,
                actions,
                ..
            }) => {
                let fid = *frame_id;
                let mb_back = self.mailbox.clone();
                let header_cta = actions
                    .first()
                    .filter(|a| a.id.0 != "copy")
                    .map(|primary_action| {
                        let mb_act = self.mailbox.clone();
                        let act_id = primary_action.id.clone();
                        let btn_bg = if primary_action.destructive {
                            0xdc2626
                        } else {
                            theme.accent
                        };
                        let btn_fg = theme::readable(0xffffff, btn_bg);
                        div()
                            .id("detail-primary-btn")
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(rgb(btn_bg))
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(rgb(btn_fg))
                            .cursor_pointer()
                            .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                if let Some(sid) = session_id {
                                    mb_act.emit(UiIntent::Activate {
                                        session_id: sid,
                                        frame_id: fid,
                                        target_item_id: cast_protocol::ItemId("detail".into()),
                                        action_id: act_id.clone(),
                                    });
                                }
                            })
                            .child(SharedString::from(primary_action.title.clone()))
                    });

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
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .id("detail-back-btn")
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .text_sm()
                                    .text_color(text_muted)
                                    .cursor_pointer()
                                    .hover({
                                        let hover_bg = rgb(theme.selection);
                                        move |d| d.bg(hover_bg)
                                    })
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        move |_ev, _win, _cx| {
                                            if let Some(sid) = session_id {
                                                mb_back.emit(UiIntent::Escape { session_id: sid });
                                            }
                                        },
                                    )
                                    .child("←"),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(text_primary)
                                    .truncate()
                                    .child(SharedString::from(title.clone())),
                            ),
                    )
                    .when_some(header_cta, |d, btn| d.child(btn));

                let mut body = div()
                    .id("detail-content")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(markdown::render(markdown, &theme));

                if !metadata.is_empty() {
                    let mut meta_card = div()
                        .rounded(px(8.0))
                        .bg(rgb(theme.panel))
                        .border_1()
                        .border_color(border)
                        .px(px(12.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col();
                    for (idx, m) in metadata.iter().enumerate() {
                        meta_card = meta_card.child(
                            div()
                                .py(px(7.0))
                                .when(idx > 0, |d| d.border_t_1().border_color(border))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .text_sm()
                                .child(
                                    div()
                                        .text_color(panel_muted)
                                        .flex_shrink_0()
                                        .child(SharedString::from(m.label.clone())),
                                )
                                .child(
                                    div()
                                        .text_color(panel_text)
                                        .truncate()
                                        .child(SharedString::from(m.value.clone())),
                                ),
                        );
                    }
                    body = body.child(meta_card);
                }

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(header)
                    .child(body)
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
                let calendar = self
                    .snapshot
                    .breadcrumbs
                    .last()
                    .is_some_and(|b| b == "builtin.calendar");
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
                    .when(!calendar, |header| header.child(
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
                    ));

                // Fields are direct scroll children, including expanded pickers.
                // Follow changes without undoing manual scrolling on caret blinks.
                let focus = (
                    *focused_index,
                    self.form_menu,
                    self.open_calendar.is_some(),
                    validation_errors.len(),
                );
                if self.form_focus != Some(focus) && *focused_index < fields.len() {
                    self.form_scroll.scroll_to_item(*focused_index);
                    self.form_focus = Some(focus);
                }
                let mut fields_col = div()
                    .id("form-fields-scroll")
                    .track_scroll(&self.form_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(if calendar { 24. } else { 16. }))
                    .flex()
                    .flex_col()
                    .when(calendar, |d| d.items_center())
                    .gap(px(if calendar { 14.0 } else { 12.0 }));

                let value = |id: &str| fields.iter().find(|f| f.id == id).map_or("", |f| f.value.as_str());
                let all_day = calendar && form_pickers::is_all_day(value("time"));

                for (idx, f) in fields.iter().enumerate() {
                    let is_focused = idx == *focused_index;
                    let err = validation_errors.get(&f.id).cloned();
                    let field_border = if is_focused {
                        rgb(theme.focus_on(theme.panel))
                    } else if err.is_some() {
                        rgb(theme.error)
                    } else {
                        border
                    };

                    let label_row = div()
                        .flex()
                        .items_center()
                        .when(calendar, |d| d.justify_end())
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_xs()
                                .text_color(if is_focused { text_primary } else { text_muted })
                                .child(SharedString::from(f.label.clone())),
                        )
                        .when(f.required && !calendar, |d| {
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
                        FormFieldKind::Dropdown { .. } if all_day && f.id == "duration" => {
                            div().flex().items_center().h(px(36.)).px(px(12.))
                                .text_sm().text_color(panel_muted).child("1 day")
                                .when(is_focused, |d| d.rounded(px(12.)).bg(rgb(theme.panel)).border_2().border_color(field_border))
                                .into_any_element()
                        }
                        FormFieldKind::Dropdown { options } if calendar => {
                            let open = self.form_menu == Some(idx);
                            let duration = f.id == "duration";
                            let selected = options.iter().find(|(v, _)| v == &f.value)
                                .map_or(f.placeholder.as_str(), |(_, label)| label.as_str());
                            let end = duration.then(|| form_pickers::event_end(
                                value("date"), value("time"), &f.value)).flatten();
                            let button = div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .flex().items_center().gap(px(9.)).h(px(36.)).px(px(12.))
                                .rounded(px(12.)).bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm().text_color(panel_text).cursor_pointer()
                                .when(!duration, |d| d.child(div().size(px(10.)).rounded_full()
                                    .bg(rgb(if f.value.starts_with("connected:") || f.value == "google" { 0x4285f4 } else { theme.accent }))))
                                .child(div().flex_1().truncate().child(SharedString::from(selected.to_owned())))
                                .when_some(end, |d, end| d.child(div().text_xs().text_color(panel_muted).child(end)))
                                .child(div().text_color(panel_muted).child(if open { "▴" } else { "▾" }))
                                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |view, _, _, cx| {
                                    cx.stop_propagation();
                                    view.open_calendar = None;
                                    view.form_menu = (!open).then_some(idx);
                                    if let Some(session_id) = view.snapshot.session_id {
                                        view.mailbox.emit(UiIntent::FormFocusField { session_id, frame_id: fid, index: idx });
                                    }
                                    cx.notify();
                                }));
                            let mut wrapper = div().flex().flex_col().gap(px(4.)).child(button);
                            if open {
                                let mut menu = div().id("event-options").max_h(px(180.)).overflow_y_scroll()
                                    .p(px(4.)).rounded(px(12.)).bg(rgb(theme.panel)).border_1().border_color(border);
                                for (i, (key, label)) in options.iter().enumerate() {
                                    let field_id = f.id.clone();
                                    let chosen = key.clone();
                                    let checked = key == &f.value;
                                    menu = menu.child(div().id(("event-option", i)).px(px(9.)).py(px(6.))
                                        .rounded(px(8.)).cursor_pointer().text_sm().text_color(panel_text)
                                        .hover(|d| d.bg(rgb(theme.bg)))
                                        .child(format!("{}  {label}", if checked { "✓" } else { "　" }))
                                        .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.form_menu = None;
                                            if let Some(session_id) = view.snapshot.session_id {
                                                view.mailbox.emit(UiIntent::FormEditField { session_id, frame_id: fid,
                                                    field_id: field_id.clone(), value: chosen.clone() });
                                            }
                                            cx.notify();
                                        })));
                                }
                                wrapper = wrapper.child(menu);
                            }
                            wrapper.into_any_element()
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
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .min_h(px(if calendar { 60. } else { 72. }))
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(if calendar { 12. } else { 6. }))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm()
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
                                .child(render_editable_text(
                                    &f.value,
                                    &f.placeholder,
                                    is_focused,
                                    self.cursor_visible,
                                    panel_text,
                                    panel_muted,
                                    focus::stroke(&theme, theme.panel),
                                    15.0,
                                ))
                                .into_any_element()
                        }
                        FormFieldKind::DatePicker => {
                            let placeholder = if f.placeholder.is_empty() {
                                "YYYY-MM-DD".to_owned()
                            } else {
                                f.placeholder.clone()
                            };
                            let today = form_pickers::local_today();
                            let today_str = form_pickers::format_date(today);
                            let tomorrow_str = form_pickers::step_date(&today_str, 1);
                            let selected_date = form_pickers::parse_date_prefix(&f.value);
                            let open_cal = if self.snapshot.action_panel.is_none()
                                && self.snapshot.confirmation.is_none()
                            {
                                match &self.open_calendar {
                                    Some((cf, cid, cy, cm)) if *cf == fid && cid == &f.id => {
                                        Some((*cy, *cm))
                                    }
                                    _ => None,
                                }
                            } else {
                                None
                            };

                            let date_btn =
                                |cx: &mut Context<Self>,
                                 id_suffix: &str,
                                 label: &str,
                                 next_val: String| {
                                    let field_id = f.id.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "form-date-{idx}-{id_suffix}"
                                        )))
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(rgb(theme.bg))
                                        .border_1()
                                        .border_color(border)
                                        .text_xs()
                                        .text_color(text_primary)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |view, _ev, _win, _cx| {
                                                if let Some(sid) = view.snapshot.session_id {
                                                    view.mailbox.emit(UiIntent::FormFocusField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        index: idx,
                                                    });
                                                    view.mailbox.emit(UiIntent::FormEditField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        field_id: field_id.clone(),
                                                        value: next_val.clone(),
                                                    });
                                                }
                                            }),
                                        )
                                        .child(SharedString::from(label.to_owned()))
                                };

                            let cal_toggle_id = f.id.clone();
                            let cal_init_date = selected_date.unwrap_or(today);
                            let cal_btn_bg = if open_cal.is_some() {
                                theme.accent
                            } else {
                                theme.bg
                            };
                            let cal_btn = div()
                                .id(SharedString::from(format!("form-date-{idx}-cal")))
                                .px(px(if calendar { 2. } else { 7. }))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .when(!calendar, |d| d.bg(rgb(cal_btn_bg)).border_1().border_color(border))
                                .text_xs()
                                .text_color(if calendar { panel_muted } else { rgb(theme::readable(
                                    if open_cal.is_some() {
                                        0xffffff
                                    } else {
                                        theme.text
                                    },
                                    cal_btn_bg,
                                )) })
                                .cursor_pointer()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |view, _ev, _win, cx| {
                                        cx.stop_propagation();
                                        view.form_menu = None;
                                        if let Some(sid) = view.snapshot.session_id {
                                            view.mailbox.emit(UiIntent::FormFocusField {
                                                session_id: sid,
                                                frame_id: fid,
                                                index: idx,
                                            });
                                        }
                                        let is_same = view.open_calendar.as_ref().is_some_and(
                                            |(cf, cid, _, _)| *cf == fid && cid == &cal_toggle_id,
                                        );
                                        if is_same {
                                            view.open_calendar = None;
                                        } else {
                                            view.open_calendar = Some((
                                                fid,
                                                cal_toggle_id.clone(),
                                                cal_init_date.year(),
                                                cal_init_date.month(),
                                            ));
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(if calendar {
                                    if open_cal.is_some() { "▴" } else { "▾" }
                                } else if open_cal.is_some() {
                                    "Calendar ▴"
                                } else {
                                    "Calendar ▾"
                                });

                            let main_row = div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(if calendar { 12. } else { 6. }))
                                .when(calendar, |d| d.h(px(36.)))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |view, _ev, _win, _cx| {
                                        if let Some(sid) = view.snapshot.session_id {
                                            view.mailbox.emit(UiIntent::FormFocusField {
                                                session_id: sid,
                                                frame_id: fid,
                                                index: idx,
                                            });
                                        }
                                    }),
                                )
                                .child(if let Some(date) = selected_date.filter(|_| calendar && !is_focused) {
                                    div().text_sm().text_color(panel_text)
                                        .child(date.strftime("%A, %B %-d, %Y").to_string())
                                } else {
                                    div()
                                        .font_family("monospace")
                                        .text_sm()
                                        .child(render_editable_text(
                                            &f.value,
                                            &placeholder,
                                            is_focused,
                                            self.cursor_visible,
                                            panel_text,
                                            panel_muted,
                                            focus::stroke(&theme, theme.panel),
                                            15.0,
                                        ))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .when(!calendar || is_focused, |d| d
                                            .child(date_btn(cx, "today", "Today", today_str))
                                            .child(date_btn(cx, "tomorrow", "Tomorrow", tomorrow_str)))
                                        .child(cal_btn),
                                );

                            let mut wrapper = div().flex().flex_col().gap(px(6.0)).child(main_row);

                            if let Some((cal_year, cal_month)) = open_cal {
                                let (month_header, cells) =
                                    form_pickers::month_grid(cal_year, cal_month);
                                let prev_m = form_pickers::step_month(cal_year, cal_month, -1);
                                let next_m = form_pickers::step_month(cal_year, cal_month, 1);
                                let prev_cid = f.id.clone();
                                let next_cid = f.id.clone();

                                let mut cal_panel = div()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .id(SharedString::from(format!("form-cal-panel-{idx}")))
                                    .p(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(rgb(theme.panel))
                                    .border_1()
                                    .border_color(border)
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "form-cal-prev-{idx}"
                                                    )))
                                                    .px(px(8.0))
                                                    .py(px(2.0))
                                                    .rounded(px(5.0))
                                                    .bg(rgb(theme.bg))
                                                    .text_xs()
                                                    .text_color(text_primary)
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        cx.listener(move |view, _ev, _win, cx| {
                                                            cx.stop_propagation();
                                                            view.open_calendar = Some((
                                                                fid,
                                                                prev_cid.clone(),
                                                                prev_m.0,
                                                                prev_m.1,
                                                            ));
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child("‹"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(panel_text)
                                                    .child(SharedString::from(month_header)),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "form-cal-next-{idx}"
                                                    )))
                                                    .px(px(8.0))
                                                    .py(px(2.0))
                                                    .rounded(px(5.0))
                                                    .bg(rgb(theme.bg))
                                                    .text_xs()
                                                    .text_color(text_primary)
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        cx.listener(move |view, _ev, _win, cx| {
                                                            cx.stop_propagation();
                                                            view.open_calendar = Some((
                                                                fid,
                                                                next_cid.clone(),
                                                                next_m.0,
                                                                next_m.1,
                                                            ));
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child("›"),
                                            ),
                                    );

                                let mut dow_row = div().w_full().flex().gap(px(2.0));
                                for dow in ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"] {
                                    dow_row = dow_row.child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .justify_center()
                                            .text_xs()
                                            .text_color(panel_muted)
                                            .child(dow),
                                    );
                                }
                                cal_panel = cal_panel.child(dow_row);

                                for (week_i, chunk) in cells.chunks(7).enumerate() {
                                    let mut week_row = div().w_full().flex().gap(px(2.0));
                                    for (col_i, cell) in chunk.iter().enumerate() {
                                        if let Some((date, day_num)) = cell {
                                            let is_sel = selected_date == Some(*date);
                                            let is_today = *date == today;
                                            let day_bg =
                                                if is_sel { theme.accent } else { theme.bg };
                                            let day_fg = theme::readable(
                                                if is_sel { 0xffffff } else { theme.text },
                                                day_bg,
                                            );
                                            let day_str = form_pickers::format_date(*date);
                                            let day_fid = f.id.clone();
                                            week_row = week_row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "form-cal-d-{idx}-{week_i}-{col_i}"
                                                    )))
                                                    .flex_1()
                                                    .py(px(4.0))
                                                    .rounded(px(5.0))
                                                    .bg(rgb(day_bg))
                                                    .when(is_today && !is_sel, |d| {
                                                        d.border_1().border_color(rgb(theme.accent))
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_xs()
                                                    .text_color(rgb(day_fg))
                                                    .cursor_pointer()
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        cx.listener(move |view, _ev, _win, cx| {
                                                            cx.stop_propagation();
                                                            view.open_calendar = None;
                                                            if let Some(sid) =
                                                                view.snapshot.session_id
                                                            {
                                                                view.mailbox.emit(
                                                                    UiIntent::FormFocusField {
                                                                        session_id: sid,
                                                                        frame_id: fid,
                                                                        index: idx,
                                                                    },
                                                                );
                                                                view.mailbox.emit(
                                                                    UiIntent::FormEditField {
                                                                        session_id: sid,
                                                                        frame_id: fid,
                                                                        field_id: day_fid.clone(),
                                                                        value: day_str.clone(),
                                                                    },
                                                                );
                                                            }
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(SharedString::from(format!("{day_num}"))),
                                            );
                                        } else {
                                            week_row = week_row.child(div().flex_1());
                                        }
                                    }
                                    for _ in chunk.len()..7 {
                                        week_row = week_row.child(div().flex_1());
                                    }
                                    cal_panel = cal_panel.child(week_row);
                                }

                                wrapper = wrapper.child(cal_panel);
                            }

                            wrapper.into_any_element()
                        }
                        FormFieldKind::TimePicker => {
                            let placeholder = if f.placeholder.is_empty() {
                                "9:30 AM".to_owned()
                            } else {
                                f.placeholder.clone()
                            };
                            let is_all_day = form_pickers::is_all_day(&f.value);
                            let (clock_display, active_pm) =
                                form_pickers::split_time_display(&f.value);
                            let am_val = form_pickers::set_meridiem(&f.value, false);
                            let pm_val = form_pickers::set_meridiem(&f.value, true);
                            let all_day_toggle_val = if is_all_day {
                                "9:00 AM".to_owned()
                            } else {
                                form_pickers::ALL_DAY_VALUE.to_owned()
                            };

                            let time_btn =
                                |cx: &mut Context<Self>,
                                 id_suffix: &str,
                                 label: &str,
                                 next_val: String,
                                 active: bool| {
                                    let field_id = f.id.clone();
                                    let btn_bg = if active { theme.accent } else { theme.bg };
                                    let btn_fg = theme::readable(
                                        if active { 0xffffff } else { theme.text },
                                        btn_bg,
                                    );
                                    div()
                                        .id(SharedString::from(format!(
                                            "form-time-{idx}-{id_suffix}"
                                        )))
                                        .px(px(7.0))
                                        .py(px(3.0))
                                        .rounded(px(5.0))
                                        .bg(rgb(btn_bg))
                                        .border_1()
                                        .border_color(if active {
                                            rgb(theme.accent)
                                        } else {
                                            border
                                        })
                                        .text_xs()
                                        .text_color(rgb(btn_fg))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            gpui::MouseButton::Left,
                                            cx.listener(move |view, _ev, _win, _cx| {
                                                if let Some(sid) = view.snapshot.session_id {
                                                    view.mailbox.emit(UiIntent::FormFocusField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        index: idx,
                                                    });
                                                    view.mailbox.emit(UiIntent::FormEditField {
                                                        session_id: sid,
                                                        frame_id: fid,
                                                        field_id: field_id.clone(),
                                                        value: next_val.clone(),
                                                    });
                                                }
                                            }),
                                        )
                                        .child(SharedString::from(label.to_owned()))
                                };

                            let main_row = div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(if calendar { 12. } else { 6. }))
                                .when(calendar, |d| d.h(px(36.)))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .cursor_pointer()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |view, _ev, _win, _cx| {
                                        if let Some(sid) = view.snapshot.session_id {
                                            view.mailbox.emit(UiIntent::FormFocusField {
                                                session_id: sid,
                                                frame_id: fid,
                                                index: idx,
                                            });
                                        }
                                    }),
                                )
                                .child(if is_all_day {
                                    div()
                                        .text_sm()
                                        .text_color(panel_text)
                                        .child("All Day")
                                } else if calendar && !is_focused {
                                    div().text_sm().text_color(panel_text).child(f.value.clone())
                                } else {
                                    div()
                                        .font_family("monospace")
                                        .text_sm()
                                        .child(render_editable_text(
                                            &clock_display,
                                            &placeholder,
                                            is_focused,
                                            self.cursor_visible,
                                            panel_text,
                                            panel_muted,
                                            focus::stroke(&theme, theme.panel),
                                            15.0,
                                        ))
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .when(!calendar || (is_focused && !is_all_day), |d| d.child(time_btn(
                                            cx,
                                            "am",
                                            "AM",
                                            am_val,
                                            !is_all_day && active_pm == Some(false),
                                        ))
                                        .child(time_btn(
                                            cx,
                                            "pm",
                                            "PM",
                                            pm_val,
                                            !is_all_day && active_pm == Some(true),
                                        )))
                                        .child(time_btn(
                                            cx,
                                            "allday",
                                            if calendar && is_all_day { "Use time" } else { "All Day" },
                                            all_day_toggle_val,
                                            is_all_day,
                                        )),
                                );

                            main_row.into_any_element()
                        }
                        FormFieldKind::Password => {
                            let mb_focus = self.mailbox.clone();
                            let masked = "•".repeat(f.value.chars().count());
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
                                .child(render_editable_text(
                                    &masked,
                                    &f.placeholder,
                                    is_focused,
                                    self.cursor_visible,
                                    panel_text,
                                    panel_muted,
                                    focus::stroke(&theme, theme.panel),
                                    15.0,
                                ))
                                .into_any_element()
                        }
                        FormFieldKind::Text => {
                            let mb_focus = self.mailbox.clone();
                            div()
                                .id(SharedString::from(format!("form-field-{idx}")))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(if calendar { 12. } else { 6. }))
                                .when(calendar, |d| d.h(px(36.)))
                                .bg(rgb(theme.panel))
                                .when(is_focused, |d| d.border_2())
                                .when(!is_focused, |d| d.border_1())
                                .border_color(field_border)
                                .text_sm()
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
                                .child(render_editable_text(
                                    &f.value,
                                    &f.placeholder,
                                    is_focused,
                                    self.cursor_visible,
                                    panel_text,
                                    panel_muted,
                                    focus::stroke(&theme, theme.panel),
                                    15.0,
                                ))
                                .into_any_element()
                        }
                    };

                    fields_col = fields_col.child(
                        div()
                            .when(calendar, |d| d.w_full().max_w(px(534.)).pr(px(42.)))
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap(px(4.0))
                            .child(if calendar {
                                div()
                                    .flex()
                                    .gap(px(22.))
                                    .child(label_row.w(px(86.)).h(px(36.)).flex_none())
                                    .child(div().flex_1().min_w_0().child(control))
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(label_row)
                                    .child(control)
                            })
                            .when_some(err, |d, e| {
                                d.child(
                                    div()
                                        .text_xs()
                                    .text_color(rgb(theme.error))
                                    .when(calendar, |d| d.ml(px(108.)))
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
                    .when(!calendar, |d| d.child(header))
                    .child(fields_col)
            }
            None => div().flex_1(),
        };

        let footer = self.floating_controls(&theme, cx);
        let loading = matches!(
            self.snapshot.active_view,
            Some(
                ViewNode::List {
                    is_loading: true,
                    ..
                } | ViewNode::Grid {
                    is_loading: true,
                    ..
                } | ViewNode::Detail {
                    is_loading: true,
                    ..
                }
            )
        );

        let trail: Vec<String> = self
            .snapshot
            .breadcrumbs
            .iter()
            .enumerate()
            .filter(|(_, b)| {
                *b != "core.root" && !matches!(b.as_str(), "builtin.calendar" | "builtin.clipboard")
            })
            .filter_map(|(idx, b)| {
                let raw = self
                    .snapshot
                    .breadcrumb_labels
                    .get(idx)
                    .map(String::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(b.as_str());
                humanize_breadcrumb(raw)
            })
            .collect();
        let mut root = footer::root(&self.snapshot)
            .when_some(theme.family.clone(), |d, family| d.font_family(family))
            .text_base()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(bg)
            .overflow_hidden()
            .when(!cfg!(target_os = "macos"), |d| {
                d.border_1().border_color(border).rounded(px(12.0))
            })
            .flex()
            .flex_col()
            .relative()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|view, _ev, _win, cx| {
                    let menu = view.form_menu.take();
                    if view.open_calendar.take().is_some() || view.filter_menu_open || menu.is_some() {
                        view.filter_menu_open = false;
                        cx.notify();
                    }
                }),
            )
            .when(
                !matches!(
                    self.snapshot.active_view,
                    Some(ViewNode::List { settings: true, .. })
                ) && (loading || !trail.is_empty()),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .px(px(16.))
                            .pt(px(6.))
                            .text_xs()
                            .text_color(text_muted)
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .child(SharedString::from(trail.join("  ›  "))),
                            )
                            .when(loading, |d| d.child("Loading…")),
                    )
                },
            )
            .child(content.min_h_0().overflow_hidden())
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
                            .when(is_sel, |d| d.child(focus::mark(&theme, theme.selection)))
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
                root = root.child(motion::menu_open(menu, "filter-entrance"));
            }
        }

        if let (Some(ap), Some(session)) = (&self.snapshot.action_panel, self.snapshot.session_id) {
            root = root.child(motion::menu_open(
                render_action_panel(ap, &theme, self.mailbox.clone(), session)
                    .on_scroll(cx.listener(Self::on_action_panel_scroll)),
                ("actions-entrance", ap.revision),
            ));
        }
        if let (Some(confirm), Some(session)) =
            (&self.snapshot.confirmation, self.snapshot.session_id)
        {
            root = root.child(render_confirmation_dialog(
                confirm,
                &theme,
                self.mailbox.clone(),
                session,
            ));
        }
        if let Some(toast) = &self.snapshot.toast {
            root = root.child(render_toast(toast, &theme));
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
                    .gap(px(6.))
                    .when_some(hud.icon.clone(), |d, icon| {
                        d.child(SharedString::from(icon))
                    })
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

/// Checkbox for multi-select lists: filled accent box with a check when on,
/// an empty outlined box when off.
fn render_checkbox(on: bool, theme: &theme::Theme, row_bg: u32) -> gpui::AnyElement {
    let base = div()
        .size(px(18.))
        .flex_none()
        .mx(px(3.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .justify_center();
    if on {
        base.bg(rgb(theme.accent))
            .child(vector_icons::render_sidebar_icon(
                "check",
                13.,
                theme::readable(0xffffff, theme.accent),
            ))
            .into_any_element()
    } else {
        base.border_2()
            .border_color(rgb(theme::readable(theme.muted, row_bg)))
            .into_any_element()
    }
}

/// Global transient notification component anchored top-right for all confirmations and toasts.
fn render_toast(toast: &cast_protocol::ToastModel, theme: &theme::Theme) -> gpui::AnyElement {
    use cast_protocol::ToastStyle;
    let panel_text = rgb(theme::readable(theme.text, theme.panel));
    let panel_muted = rgb(theme::readable(theme.muted, theme.panel));
    let (mark, color) = match toast.style {
        ToastStyle::Info => ("ⓘ", theme.accent),
        ToastStyle::Success => ("✓", 0x16a34a),
        ToastStyle::Warning => ("⚠", 0xd97706),
        ToastStyle::Failure => ("✕", theme.error),
        ToastStyle::Animated => ("…", theme.accent),
    };
    let anim_id = SharedString::from(format!("toast:{}", toast.id));
    let card = div()
        .absolute()
        .top(px(12.0))
        .right(px(14.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .bg(rgb(theme.panel))
        .text_color(panel_text)
        .text_xs()
        .border_l_2()
        .border_color(rgb(color))
        .max_w(px(480.))
        .flex()
        .flex_col()
        .child(SharedString::from(format!("{mark}  {}", toast.title)))
        .when_some(toast.message.clone(), |d, message| {
            d.child(div().text_color(panel_muted).child(SharedString::from(message)))
        });
    motion::toast(card, anim_id).into_any_element()
}

fn render_accessories(item: &ListItem, muted: gpui::Rgba, theme: &theme::Theme) -> gpui::Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .text_xs()
        .text_color(muted)
        .children(item.accessories.iter().map(|accessory| {
            div()
                .truncate()
                .when(accessory.tag, |d| {
                    d.px(px(5.))
                        .rounded(px(4.))
                        .bg(rgb(theme.panel))
                        .text_color(rgb(theme::readable(theme.text, theme.panel)))
                })
                .child(SharedString::from(accessory.text.clone()))
        }))
}

fn render_action_panel(
    ap: &ActionPanelModel,
    theme: &theme::Theme,
    mailbox: UiMailbox,
    session_id: cast_protocol::SessionId,
) -> gpui::Div {
    if let Some(recorder) = &ap.recorder {
        return shortcut_recorder::render(recorder, ap.revision, session_id, theme, mailbox);
    }
    let themes = ap.theme_picker.is_some();
    let width = if ap.target_item_id.is_none() {
        540.
    } else if themes {
        420.
    } else {
        330.
    };
    let mut col = div()
        .absolute()
        .occlude()
        .bottom(px(footer::HEIGHT))
        .right(px(9.0))
        .w(px(width))
        .p(px(7.0))
        .rounded(px(18.0))
        .shadow_md()
        .bg(rgba((theme.panel << 8) | 0xf4))
        .border_1()
        .border_color(rgb(theme.border))
        .flex()
        .flex_col()
        .gap(px(2.0));
    let current = ap.theme_picker.as_ref().and_then(|picker| picker.current.as_ref());
    if ap.actions.is_empty() {
        col = col.child(div().p(px(9.)).child(if themes {
            "No matching themes"
        } else {
            "No matching actions"
        }));
    }

    // Keep selection visible even for large, filtered system pickers.
    let start = ap.selected_index.unwrap_or(0).saturating_sub(4);
    let visible = navigation::panel_rows(theme.size);
    for (i, act) in ap.actions.iter().enumerate().skip(start).take(visible) {
        if let Some(section) = &act.section
            && (i == start || ap.actions[i - 1].section != act.section)
        {
            col = col.child(
                div()
                    .px(px(9.))
                    .text_xs()
                    .text_color(rgb(theme::readable(theme.muted, theme.panel)))
                    .child(SharedString::from(section.clone())),
            );
        }
        let selected = ap.selected_index == Some(i);
        let surface = if selected {
            theme.selection
        } else {
            theme.panel
        };
        let hover = rgb(theme.selection);
        let mb = mailbox.clone();
        let intent = UiIntent::ActionPanelClick {
            session_id,
            revision: ap.revision,
            index: i,
            action_id: act.id.clone(),
        };
        col = col.child(motion::hover(
            div()
                .id(("action-row", i))
                .when(selected, |d| d.child(focus::mark(theme, surface)))
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Left, move |_, _, _| {
                    mb.emit(intent.clone())
                })
                .flex()
                .justify_between()
                .text_sm()
                .text_color(rgb(theme::readable(
                    if act.destructive {
                        theme.error
                    } else {
                        theme.text
                    },
                    surface,
                )))
                .when(act.destructive, |d| {
                    d.border_l_2().border_color(rgb(theme.error))
                })
                .child(
                    div().flex().items_center().gap(px(8.)).min_w_0()
                        .when_some(["preset:", "light-theme:", "dark-theme:"].iter()
                            .find_map(|prefix| act.id.0.strip_prefix(*prefix)), |d, id| {
                            let colors = cast_protocol::appearance::lookup(id).colors;
                            d.child(div().flex().rounded(px(4.)).overflow_hidden()
                                .border_1().border_color(rgb(theme.border))
                                .children([colors[0], colors[5], colors[6]].map(|color|
                                    div().w(px(11.)).h(px(16.)).bg(rgb(color)))))
                        })
                        .child(div().truncate().child(SharedString::from(act.title.clone()))),
                )
                .child(
                    div().flex().items_center().gap(px(8.)).flex_shrink_0().text_xs()
                        .text_color(rgb(theme::readable(theme.muted, surface)))
                        .when(current == Some(&act.id), |d| {
                            d.child(vector_icons::render_sidebar_icon(
                                "check", 14., theme::readable(theme.accent, surface),
                            )).child("Current")
                        })
                        .when_some(act.shortcut.as_deref(), |d, sc| {
                            d.child(action_labels::shortcut(sc, cfg!(target_os = "macos")))
                        })
                        .when(themes && selected, |d| d.child("Apply ↵")),
                ),
            format!("action-row-{i}"),
            rgb(surface).alpha(if selected { 1.0 } else { 0.0 }),
            hover,
        ));
    }
    col.child(floating::search_line(&ap.filter_query, action_labels::placeholder(themes), theme))
        .when_some(shortcut_recorder::assign(ap, session_id, theme, mailbox), |col, button| col.child(button))
}

fn render_confirmation_dialog(
    c: &ConfirmationDialogModel,
    theme: &theme::Theme,
    mailbox: UiMailbox,
    session_id: cast_protocol::SessionId,
) -> gpui::Div {
    let confirm_gen = c.confirm_gen;
    let is_cancel_focused = c.focus == ConfirmFocus::Cancel;
    let accept_bg = match (c.destructive, is_cancel_focused) {
        (true, true) => 0x3f1d24,
        (true, false) => 0xdc2626,
        (false, true) => theme.bg,
        (false, false) => theme.accent,
    };
    let mb_cancel = mailbox.clone();
    let mb_confirm = mailbox;
    div()
        .occlude()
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
                        .font_weight(gpui::FontWeight::SEMIBOLD)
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
                                .id("confirm-cancel-btn")
                                .when(is_cancel_focused, |d| d.child(focus::mark(theme, theme.accent)))
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .bg(if is_cancel_focused {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.bg)
                                })
                                .text_color(rgb(if is_cancel_focused {
                                    theme::readable(theme.text, theme.accent)
                                } else {
                                    theme.text
                                }))
                                .text_sm()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    mb_cancel.emit(UiIntent::ConfirmationCancel {
                                        session_id,
                                        confirm_gen,
                                    });
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("confirm-accept-btn")
                                .when(!is_cancel_focused, |d| {
                                    d.child(focus::mark(theme, accept_bg))
                                })
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .bg(rgb(accept_bg))
                                .text_color(rgb(if c.destructive {
                                    0xf8fafc
                                } else if is_cancel_focused {
                                    theme.text
                                } else {
                                    theme::readable(theme.text, theme.accent)
                                }))
                                .text_sm()
                                .on_mouse_down(gpui::MouseButton::Left, move |_ev, _win, _cx| {
                                    if is_cancel_focused {
                                        mb_confirm.emit(UiIntent::ConfirmationToggleFocus {
                                            session_id,
                                            confirm_gen,
                                        });
                                    }
                                    mb_confirm.emit(UiIntent::ConfirmationConfirm {
                                        session_id,
                                        confirm_gen,
                                    });
                                })
                                .child(SharedString::from(c.confirm_label.clone())),
                        ),
                ),
        )
}

const LIST_SCROLL_STEP_PX: f32 = 24.0;
const ACTION_PANEL_SCROLL_STEP_PX: f32 = 36.0;

fn accumulate_list_scroll(accum: &mut f32, delta_y_px: f32) -> i32 {
    if !delta_y_px.is_finite() || delta_y_px == 0.0 {
        return 0;
    }
    *accum += -delta_y_px;
    let steps = (*accum / LIST_SCROLL_STEP_PX).trunc() as i32;
    if steps != 0 {
        *accum -= steps as f32 * LIST_SCROLL_STEP_PX;
    }
    steps
}

fn accumulate_action_panel_scroll(accum: &mut f32, delta: gpui::ScrollDelta) -> i32 {
    if !accum.is_finite() {
        *accum = 0.0;
    }
    let (delta_y, step) = match delta {
        gpui::ScrollDelta::Lines(lines) => (lines.y, 1.0),
        gpui::ScrollDelta::Pixels(pixels) => (f32::from(pixels.y), ACTION_PANEL_SCROLL_STEP_PX),
    };
    if !delta_y.is_finite() || delta_y == 0.0 {
        return 0;
    }
    let signed = -delta_y / step;
    if (*accum > 0.0 && signed < 0.0) || (*accum < 0.0 && signed > 0.0) {
        *accum = 0.0;
    }
    let next = *accum + signed;
    if !next.is_finite() || next.abs() >= i32::MAX as f32 {
        *accum = 0.0;
        return if signed > 0.0 { i32::MAX } else { i32::MIN };
    }
    let steps = next.trunc() as i32;
    *accum = next - steps as f32;
    steps
}

fn apply_list_scroll_index(current: Option<usize>, len: usize, steps: i32) -> Option<usize> {
    if len == 0 || steps == 0 {
        return None;
    }
    let cur = current.unwrap_or(0).min(len - 1);
    let next = (cur as isize + steps as isize).clamp(0, (len - 1) as isize) as usize;
    (next != cur).then_some(next)
}

#[cfg(test)]
mod quick_select_tests {
    use super::{
        accumulate_action_panel_scroll, accumulate_list_scroll, apply_list_scroll_index,
        quick_select_index,
    };
    use gpui::{ScrollDelta, point, px};

    #[test]
    fn action_panel_scroll_accumulates_trackpad_pixels_and_resets_on_reversal() {
        let mut accum = 0.0;
        // Fine 120Hz trackpad ticks must not step on every frame.
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Pixels(point(px(0.), px(-4.)))),
            0
        );
        assert_eq!(
            accumulate_action_panel_scroll(
                &mut accum,
                ScrollDelta::Pixels(point(px(0.), px(-20.)))
            ),
            0
        );
        // Reaching 36px threshold steps once.
        assert_eq!(
            accumulate_action_panel_scroll(
                &mut accum,
                ScrollDelta::Pixels(point(px(0.), px(-12.)))
            ),
            1
        );
        // Partial downward travel discarded immediately on upward reversal.
        assert_eq!(
            accumulate_action_panel_scroll(
                &mut accum,
                ScrollDelta::Pixels(point(px(0.), px(-20.)))
            ),
            0
        );
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Pixels(point(px(0.), px(36.)))),
            -1
        );
        // Discrete mouse wheel notches step 1:1.
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Lines(point(0., -1.))),
            1
        );
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Lines(point(0., 1.))),
            -1
        );
        // Zero and NaN are ignored.
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Pixels(point(px(0.), px(0.)))),
            0
        );
        assert_eq!(
            accumulate_action_panel_scroll(&mut accum, ScrollDelta::Lines(point(0., f32::NAN))),
            0
        );
        // Mixed Pixels -> Lines stays in normalized step units (no 25x jump).
        let mut mixed = 0.0;
        assert_eq!(
            accumulate_action_panel_scroll(
                &mut mixed,
                ScrollDelta::Pixels(point(px(0.), px(-24.)))
            ),
            0
        );
        assert_eq!(
            accumulate_action_panel_scroll(&mut mixed, ScrollDelta::Lines(point(0., -1.))),
            1
        );
        // Extreme finite values saturate cleanly without poisoning subsequent events.
        let mut extreme = 0.0;
        assert_eq!(
            accumulate_action_panel_scroll(&mut extreme, ScrollDelta::Lines(point(0., -f32::MAX))),
            i32::MAX
        );
        assert_eq!(extreme, 0.0);
        assert_eq!(
            accumulate_action_panel_scroll(&mut extreme, ScrollDelta::Lines(point(0., -1.))),
            1
        );
    }

    #[test]
    fn list_scroll_accumulates_pixels_and_clamps_bounds() {
        let mut accum = 0.0;
        // Negative delta_y scrolls down (positive steps)
        assert_eq!(accumulate_list_scroll(&mut accum, -12.0), 0);
        assert_eq!(accumulate_list_scroll(&mut accum, -12.0), 1);
        assert_eq!(accumulate_list_scroll(&mut accum, -50.0), 2);
        // Positive delta_y scrolls up (negative steps)
        assert_eq!(accumulate_list_scroll(&mut accum, 30.0), -1);
        // Non-finite or zero deltas are ignored
        assert_eq!(accumulate_list_scroll(&mut accum, 0.0), 0);
        assert_eq!(accumulate_list_scroll(&mut accum, f32::NAN), 0);

        assert_eq!(apply_list_scroll_index(Some(0), 5, 2), Some(2));
        assert_eq!(apply_list_scroll_index(Some(3), 5, 10), Some(4));
        assert_eq!(apply_list_scroll_index(Some(4), 5, 1), None);
        assert_eq!(apply_list_scroll_index(Some(0), 5, -1), None);
        assert_eq!(apply_list_scroll_index(Some(2), 5, -5), Some(0));
        assert_eq!(apply_list_scroll_index(None, 0, 1), None);
    }

    #[test]
    fn quick_select_maps_super_1_through_9() {
        assert_eq!(quick_select_index("1", true, false, false, false, true), Some(0));
        assert_eq!(quick_select_index("2", true, false, false, false, true), Some(1));
        assert_eq!(quick_select_index("9", true, false, false, false, true), Some(8));
        assert_eq!(quick_select_index("0", true, false, false, false, true), None);
        assert_eq!(quick_select_index("a", true, false, false, false, true), None);
    }

    #[test]
    fn quick_select_rejects_unmodified_and_extra_modifiers() {
        assert_eq!(quick_select_index("1", false, false, false, false, true), None);
        assert_eq!(quick_select_index("4", true, false, false, true, true), None);
        assert_eq!(quick_select_index("1", true, false, true, false, true), None);
        assert_eq!(quick_select_index("1", false, true, false, false, true), None);
        assert_eq!(quick_select_index("1", true, true, false, false, true), None);
        // Non-macOS allows Super or Ctrl without Alt/Shift
        assert_eq!(quick_select_index("3", true, false, false, false, false), Some(2));
        assert_eq!(quick_select_index("3", false, true, false, false, false), Some(2));
        assert_eq!(quick_select_index("3", false, true, true, false, false), None);
    }
}
