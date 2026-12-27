use cast_config::AeroCastConfig;
use cast_core::{CoreEffect, LauncherState};
use cast_platform::{OsProfile, SimInstant, SimWallTime, system::*};
use cast_protocol::{ConfirmFocus, UiIntent};

#[test]
fn delayed_enter_cannot_activate_replacement_or_moved_selection() {
    let mut s = state();
    let session_id = s.snapshot().session_id.unwrap();
    let ticket = s.active_root_query().unwrap().0;
    s.system_choices(ticket, choices());
    let old = enter(&s);
    s.handle_intent(
        UiIntent::Escape { session_id },
        SimInstant(0),
        SimWallTime(0),
    );
    s.system_choices(
        ticket,
        vec![
            ("new".into(), SystemAction::Volume(99)),
            ("other".into(), SystemAction::Volume(25)),
        ],
    );
    assert!(
        s.handle_intent(old, SimInstant(1), SimWallTime(0))
            .is_empty(),
        "queued Enter ran replacement"
    );
    let before_move = enter(&s);
    s.handle_intent(
        UiIntent::ActionPanelMove {
            session_id,
            delta: 1,
        },
        SimInstant(2),
        SimWallTime(0),
    );
    assert!(
        s.handle_intent(before_move, SimInstant(3), SimWallTime(0))
            .is_empty()
    );
    assert_eq!(s.snapshot().action_panel.unwrap().selected_index, Some(1));
}

#[test]
fn live_refresh_pins_signal_identity_through_reorder_and_closes_on_pid_reuse() {
    let mut s = state();
    let t = s.active_root_query().unwrap().0;
    let row = |pid, start: &str| {
        (
            format!("PID {pid}"),
            SystemAction::Signal(
                ProcessId {
                    pid,
                    start: start.into(),
                },
                Signal::Term,
            ),
        )
    };
    s.system_choices(t, vec![row(11, "a"), row(12, "b")]);
    let token = s.process_panel().unwrap();
    let queued = enter(&s);
    s.refresh_processes(token, vec![row(12, "b"), row(11, "a")]);
    assert_eq!(queued, enter(&s));
    assert_eq!(s.snapshot().action_panel.unwrap().selected_index, Some(1));
    s.refresh_processes(token, vec![row(11, "reused")]);
    assert!(s.snapshot().action_panel.is_none());
    s.system_choices(t, vec![row(13, "c")]);
    assert!(
        s.handle_intent(queued, SimInstant(2), SimWallTime(0))
            .is_empty()
    );
    assert!(s.snapshot().confirmation.is_none());
    assert_ne!(s.process_panel(), Some(token));
    s.refresh_processes(token, vec![]);
    assert!(s.snapshot().action_panel.is_some());
}

fn enter(s: &LauncherState) -> UiIntent {
    let snap = s.snapshot();
    snap.action_panel
        .unwrap()
        .run_selected(snap.session_id.unwrap())
        .unwrap()
}
fn state() -> LauncherState {
    let mut s = LauncherState::new(
        AeroCastConfig::default_for_profile(OsProfile::Macos),
        cast_platform::BackendCapabilities::empty(),
    );
    s.show(None, SimInstant(0), SimWallTime(0));
    s
}
fn choices() -> Vec<(String, SystemAction)> {
    vec![
        ("Output".into(), SystemAction::Volume(70)),
        (
            "SIGKILL 123 demo".into(),
            SystemAction::Signal(
                ProcessId {
                    pid: 123,
                    start: "abc".into(),
                },
                Signal::Kill,
            ),
        ),
    ]
}
#[test]
fn filtered_process_requires_specific_focused_dwelled_confirmation_once() {
    let mut s = state();
    let ticket = s.active_root_query().unwrap().0;
    let session_id = s.snapshot().session_id.unwrap();
    s.system_choices(ticket, choices());
    s.handle_intent(
        UiIntent::ActionPanelQueryChanged {
            session_id,
            query: "DEMO".into(),
        },
        SimInstant(1),
        SimWallTime(0),
    );
    assert!(
        s.handle_intent(enter(&s), SimInstant(10), SimWallTime(0))
            .is_empty()
    );
    let c = s.snapshot().confirmation.unwrap();
    assert_eq!(c.focus, ConfirmFocus::Cancel);
    assert!(format!("{} {}", c.title, c.message).contains("SIGKILL 123 demo"));
    let confirm_gen = c.confirm_gen;
    let accept = UiIntent::ConfirmationConfirm {
        session_id,
        confirm_gen,
    };
    s.handle_intent(
        UiIntent::ConfirmationToggleFocus {
            session_id,
            confirm_gen,
        },
        SimInstant(20),
        SimWallTime(0),
    );
    assert!(
        s.handle_intent(accept.clone(), SimInstant(509), SimWallTime(0))
            .is_empty()
    );
    assert!(
        matches!(s.handle_intent(accept.clone(),SimInstant(510),SimWallTime(0)).as_slice(),[CoreEffect::System(SystemAction::Signal(p,Signal::Kill))] if p.pid==123 && p.start=="abc")
    );
    assert!(
        s.handle_intent(accept, SimInstant(511), SimWallTime(0))
            .is_empty()
    );
}
#[test]
fn stale_picker_cannot_replace_current_or_locked_view() {
    let mut s = state();
    let old = s.active_root_query().unwrap().0;
    let Some(cast_protocol::ViewNode::List { frame_id, .. }) = s.snapshot().active_view else {
        panic!()
    };
    s.handle_intent(
        UiIntent::QueryChanged {
            session_id: s.snapshot().session_id.unwrap(),
            frame_id,
            query: "other".into(),
        },
        SimInstant(1),
        SimWallTime(0),
    );
    s.system_choices(old, choices());
    assert!(s.snapshot().action_panel.is_none());
    let fresh = s.active_root_query().unwrap().0;
    s.system_choices(fresh, choices());
    assert!(s.snapshot().action_panel.is_some());
    s.on_session_locked();
    s.system_choices(fresh, choices());
    assert!(s.snapshot().action_panel.is_none());
}
#[test]
fn empty_filter_and_duplicate_activation_never_dispatch() {
    let mut s = state();
    let t = s.active_root_query().unwrap().0;
    let session_id = s.snapshot().session_id.unwrap();
    s.system_choices(t, choices());
    let old = enter(&s);
    s.handle_intent(
        UiIntent::ActionPanelQueryChanged {
            session_id,
            query: "absent".into(),
        },
        SimInstant(1),
        SimWallTime(0),
    );
    assert!(
        s.snapshot()
            .action_panel
            .unwrap()
            .run_selected(session_id)
            .is_none()
    );
    assert!(
        s.handle_intent(old, SimInstant(2), SimWallTime(0))
            .is_empty()
    );
    s.handle_intent(
        UiIntent::Escape { session_id },
        SimInstant(2),
        SimWallTime(0),
    );
    s.system_choices(t, choices());
    let run = enter(&s);
    assert!(matches!(
        s.handle_intent(run.clone(), SimInstant(3), SimWallTime(0))
            .as_slice(),
        [CoreEffect::System(SystemAction::Volume(70))]
    ));
    assert!(
        s.handle_intent(run, SimInstant(4), SimWallTime(0))
            .is_empty()
    );
}
