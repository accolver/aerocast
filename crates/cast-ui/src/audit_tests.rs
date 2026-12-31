use super::*;
use cast_protocol::{FormField, SessionId, ViewGen};

fn form(value: &str) -> UiSnapshot {
    let mut snap = UiSnapshot::hidden(1);
    snap.session_id = Some(SessionId(1));
    snap.visible = true;
    snap.active_view = Some(ViewNode::Form {
        frame_id: FrameId(3),
        view_gen: ViewGen(1),
        fields: vec![FormField {
            id: "name".into(),
            label: "Name".into(),
            placeholder: String::new(),
            kind: FormFieldKind::Text,
            value: value.into(),
            required: false,
        }],
        title: String::new(),
        submit_label: String::new(),
        focused_index: 0,
        validation_errors: Default::default(),
    });
    snap
}

fn value(m: &UiMailbox) -> String {
    let Some(ViewNode::Form { fields, .. }) = m.read_latest().1.active_view else {
        panic!()
    };
    fields[0].value.clone()
}

#[test]
fn rapid_edits_survive_delayed_echo_but_not_session_change() {
    let m = UiMailbox::new(form(""), |_| {});
    for ch in ['a', 'b', 'c'] {
        let mut next = value(&m);
        next.push(ch);
        m.emit(UiIntent::FormEditField {
            session_id: SessionId(1),
            frame_id: FrameId(3),
            field_id: "name".into(),
            value: next,
        });
    }
    assert_eq!(value(&m), "abc");
    m.publish(BrainToUi::Snapshot(form("a")));
    assert_eq!(value(&m), "abc");
    let mut next = form("");
    next.session_id = Some(SessionId(2));
    m.publish(BrainToUi::Snapshot(next));
    assert_eq!(value(&m), "");
}

#[test]
fn rapid_tab_and_click_focus_survive_intermediate_echoes() {
    let snapshot = |focus| {
        let mut snap = form("");
        let Some(ViewNode::Form {
            fields,
            focused_index,
            ..
        }) = &mut snap.active_view
        else {
            unreachable!()
        };
        for id in ["email", "phone"] {
            fields.push(FormField {
                id: id.into(),
                ..fields[0].clone()
            });
        }
        *focused_index = focus;
        snap
    };
    let m = UiMailbox::new(snapshot(0), |_| {});
    let focused = || {
        let Some(ViewNode::Form {
            fields,
            focused_index,
            ..
        }) = m.read_latest().1.active_view
        else {
            unreachable!()
        };
        fields[focused_index].id.clone()
    };
    let tab = |delta| {
        m.emit(UiIntent::FormMoveFocus {
            session_id: SessionId(1),
            frame_id: FrameId(3),
            delta,
        })
    };
    tab(1);
    assert_eq!(focused(), "email");
    let mut painted = snapshot(0);
    m.sync_form_input(&mut painted);
    let Some(ViewNode::Form {
        fields,
        focused_index,
        ..
    }) = &painted.active_view
    else {
        unreachable!()
    };
    assert_eq!(fields[*focused_index].id, "email");
    tab(1);
    m.publish(BrainToUi::Snapshot(snapshot(1)));
    assert_eq!(focused(), "phone");
    m.publish(BrainToUi::Snapshot(snapshot(2)));
    tab(1);
    assert_eq!(focused(), "name");
    tab(-1);
    assert_eq!(focused(), "phone");
    m.emit(UiIntent::FormFocusField {
        session_id: SessionId(1),
        frame_id: FrameId(3),
        index: 1,
    });
    assert_eq!(focused(), "email");
    let mut new_session = snapshot(0);
    new_session.session_id = Some(SessionId(2));
    m.publish(BrainToUi::Snapshot(new_session));
    assert_eq!(focused(), "name");
}

#[test]
fn list_and_grid_key_handlers_do_not_materialize_the_result_set() {
    let keyboard = include_str!("keyboard.rs");
    assert!(!keyboard.contains("Vec<&ListItem>") && !keyboard.contains(".flat_map("));
}

// Platform wiring checks: the CI build has no display or AppKit.
const UI: &str = include_str!("lib.rs");
fn between(start: &str, end: &str) -> &'static str {
    UI.split_once(start).unwrap().1.split_once(end).unwrap().0
}

#[test]
fn confirmation_buttons_dispatch_both_generation_scoped_intents() {
    let dialog = between("fn render_confirmation_dialog", "#[cfg(test)]");
    assert!(dialog.contains("ConfirmationCancel") && dialog.contains("ConfirmationConfirm"));
    assert!(dialog.contains("confirm_gen") && dialog.matches(".on_mouse_down(").count() >= 2);
}

#[test]
fn virtual_list_wheel_moves_selection_and_consumes_native_scroll() {
    let list = between("impl Render for LauncherView", "\"grid-results\"");
    assert_eq!(
        list.matches(".on_scroll(cx.listener(Self::on_list_scroll))")
            .count(),
        2
    );
    let handler = between("fn on_list_scroll(", "fn reset_cursor(");
    assert!(handler.contains("cx.stop_propagation()") && handler.contains("UiIntent::SelectIndex"));
    let mut accum = 0.;
    let mut current = Some(5);
    for delta in [-10., -14., -48., 96.] {
        let steps = accumulate_list_scroll(&mut accum, delta);
        current = apply_list_scroll_index(current, 8, steps).or(current);
    }
    assert_eq!(current, Some(3));
}

#[test]
fn both_result_surfaces_have_lazy_wheel_scrolling_and_selection_tracking() {
    let render = between("impl Render for LauncherView", "\"detail-content\"");
    assert_eq!(render.matches("uniform_list(").count(), 2);
    assert_eq!(render.matches(".track_scroll(").count(), 2);
    let mut scroll = results::Scroll::default();
    let pending = || scroll.handle.0.borrow_mut().deferred_scroll_to_item.take();
    assert!(pending().is_none());
    scroll.follow(Some(80), Some(20));
    assert_eq!(
        scroll
            .handle
            .0
            .borrow_mut()
            .deferred_scroll_to_item
            .take()
            .unwrap()
            .item_index,
        20
    );
    // A caret redraw after wheel scrolling must not navigate to the selection again.
    scroll.follow(Some(80), Some(20));
    assert!(scroll.handle.0.borrow().deferred_scroll_to_item.is_none());
    scroll.follow(Some(84), Some(21));
    assert_eq!(
        scroll
            .handle
            .0
            .borrow()
            .deferred_scroll_to_item
            .unwrap()
            .item_index,
        21
    );
}

#[test]
fn partial_grid_rows_and_list_headers_keep_absolute_indices() {
    let item = ListItem {
        id: cast_protocol::ItemId("id".into()),
        stable_key: cast_protocol::StableCommandKey::new("plugin", "command"),
        title: String::new(),
        subtitle: None,
        icon: IconSpec::Emoji("x".into()),
        accessories: vec![],
        actions: vec![],
    };
    let sections = [5, 0, 10_000].map(|n| cast_protocol::ListSection {
        title: Some("Section".into()),
        items: vec![item.clone(); n],
    });
    for (index, section, offset) in [(0, 0, 0), (4, 0, 4), (5, 2, 0), (10_004, 2, 9_999)] {
        assert!(std::ptr::eq(
            results::item_at(&sections, index).unwrap(),
            &sections[section].items[offset],
        ));
    }
    assert!(results::item_at(&sections, 10_005).is_none());
    assert!(results::item_at(&sections, usize::MAX).is_none());
    let list = results::Layout::new(&sections, 1, Some(5));
    assert_eq!(list.rows, 10_007);
    assert_eq!(list.selected, Some(7));
    assert!(list.row(6, &sections).unwrap().header);
    assert_eq!(list.row(7, &sections).unwrap().absolute, 5);
    let grid = results::Layout::new(&sections, 4, Some(10_004));
    assert_eq!(grid.rows, 2502);
    assert_eq!(grid.selected, Some(2501));
    let last = grid.row(2501, &sections).unwrap();
    assert_eq!((last.section, last.start, last.absolute), (2, 9996, 10_001));
}

#[test]
fn idle_loop_waits_for_mailbox_work() {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Wake(AtomicBool);
    impl std::task::Wake for Wake {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    for msg in [
        BrainToUi::Snapshot(form("x")),
        BrainToUi::WriteClipboard {
            text: "y".into(),
            lock_epoch: 1,
        },
        BrainToUi::SessionLockedPurge { lock_epoch: 2 },
    ] {
        let m = UiMailbox::new(form(""), |_| {});
        let wake = Arc::new(Wake(AtomicBool::new(false)));
        let waker = std::task::Waker::from(wake.clone());
        let mut cx = std::task::Context::from_waker(&waker);
        let mut wait = std::pin::pin!(m.wait_for_work(0, None::<std::future::Pending<()>>));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        m.publish(msg);
        assert!(wake.0.load(Ordering::SeqCst));
        assert!(wait.as_mut().poll(&mut cx).is_ready());
    }
}

#[test]
fn calendar_dismisses_on_tab_and_outside_click() {
    let form = include_str!("keyboard.rs")
        .split_once("// 3b.").unwrap().1
        .split_once("let cycle_filter_mod").unwrap().0;
    let root = between("let mut root =", ".child(content)");
    assert!(form.contains("if key == \"tab\"") && root.contains("open_calendar"));
}

#[test]
fn linux_and_persistent_windows_share_snapshot_resets() {
    let watcher = between("let mut last_gen", "async fn open_overlay_window");
    assert_eq!(watcher.matches("view.receive_snapshot(").count(), 2);
    assert!(between("fn receive_snapshot(", "fn apply_snapshot(").contains("self.apply_snapshot("));
}

#[test]
fn blur_during_grace_is_rechecked() {
    let observer = between(
        "cx.observe_window_activation",
        "let (confetti_seq, confetti_epoch)",
    );
    assert!(observer.contains(".timer(") && observer.matches("is_window_active()").count() >= 2);
}

#[test]
fn protocol_fields_reach_renderers() {
    let render = UI.split_once("impl Render for LauncherView").unwrap().1;
    for field in [
        "toast.message",
        "toast.style",
        "breadcrumbs",
        "hud.icon",
        "act.section",
        "act.destructive",
        "c.destructive",
        "accessory.tag",
    ] {
        assert!(render.contains(field), "{field} not rendered");
    }
    let status = between("let loading =", "let mut root =");
    assert!(status.contains("ViewNode::Detail") && status.matches("is_loading").count() == 3);
}

#[test]
fn native_icon_exceptions_are_contained_even_during_draw() {
    let icons = include_str!("icons.rs");
    assert!(icons.matches("exception::catch").count() >= 2);
}

#[test]
fn root_clips_overflow_and_defers_outer_corners_to_macos() {
    let root = between("let mut root =", ".child(content)");
    assert!(root.contains(".overflow_hidden()"), "root must clip child overflow");
    let (before_guard, after_guard) = root
        .split_once("!cfg!(target_os = \"macos\")")
        .expect("root must guard outer rounded border with !cfg!(target_os = \"macos\")");
    assert!(
        !before_guard.contains(".border_1()") && !before_guard.contains(".rounded(px(12.0))"),
        "root must not apply border_1 or rounded(12) unconditionally on macOS"
    );
    assert!(
        after_guard.contains(".border_1()") && after_guard.contains(".rounded(px(12.0))"),
        "non-macOS platforms must keep the 12px rounded border"
    );
    let floating = include_str!("floating.rs");
    assert!(
        floating.contains("fn pill_surface(") && !floating.contains("linear_gradient"),
        "floating controls must use translucent floating pills without a docked bottom gradient"
    );
}

#[test]
fn root_omits_core_root_breadcrumb_and_bottom_spacer() {
    let root = between("let trail:", "if self.filter_menu_open");
    assert!(
        root.contains("!= \"core.root\""),
        "synthetic core.root breadcrumb must be hidden"
    );
    assert!(
        !root.contains(".child(div().h(px(44.0)).flex_shrink_0())"),
        "root must not reserve a 44px docked bottom spacer behind floating controls"
    );
}

#[test]
fn action_panel_scroll_accumulates_deltas_instead_of_stepping_every_event() {
    let panel = between("fn render_action_panel(", "fn render_confirmation_dialog(");
    assert!(
        !panel.contains("if y != px(0.)"),
        "action panel must accumulate scroll deltas instead of stepping on every non-zero pixel event"
    );
    let call_site = between("if let (Some(ap), Some(session))", "if let (Some(confirm)");
    assert!(
        call_site.contains(".on_scroll(cx.listener(Self::on_action_panel_scroll))"),
        "render_action_panel must be wired to LauncherView::on_action_panel_scroll"
    );
}

#[test]
fn hover_motion_preserves_glass_and_has_a_static_end_state() {
    let base = gpui::rgba(0x18203366);
    let hover = gpui::rgba(0x445577aa);
    assert_eq!(super::motion::hover_fill(base, hover, 0.0), base);
    assert_eq!(super::motion::hover_fill(base, hover, 1.0), hover);
    let mid = super::motion::hover_fill(base, hover, 0.5);
    assert!(base.a < mid.a && mid.a < hover.a);
}

#[test]
fn settings_surfaces_stay_translucent_when_glass_enabled() {
    let settings = include_str!("settings.rs");
    assert!(
        settings.contains(".bg(t.translucent_panel())"),
        "settings sidebar must use translucent panel surface so glass blur is visible"
    );
    assert!(
        !settings.contains(".bg(rgb(t.panel))"),
        "settings sidebar must not paint an opaque wall over the glass backdrop"
    );
}

#[test]
fn breadcrumbs_never_render_dot_references() {
    for (input, expected) in [
        ("builtin.themes", Some("Themes")),
        ("builtin.calc-history", Some("Calc History")),
        ("builtin.ai", Some("AI")),
        ("ext.github", Some("Github")),
        ("com.acme.my_tool", Some("My Tool")),
        ("author.cool-ext", Some("Cool Ext")),
        ("Themes", Some("Themes")),
        ("AeroCast Settings", Some("AeroCast Settings")),
        ("Emoji & Symbols", Some("Emoji & Symbols")),
        ("Node.js", Some("Node.js")),
        ("", None),
    ] {
        assert_eq!(
            super::humanize_breadcrumb(input).as_deref(),
            expected,
            "breadcrumb formatting mismatch for {input:?}"
        );
    }
    let root = between("let trail:", "if self.filter_menu_open");
    assert!(
        root.contains("breadcrumb_labels") && root.contains("humanize_breadcrumb"),
        "breadcrumb trail must resolve human-readable labels and humanize any fallback IDs"
    );
}
