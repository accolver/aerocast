//! Session-based shortcuts: an X11 connection or compositor approval owns
//! the entire set, so a reload starts a fresh session rather than individual grabs.
use super::*;
use cast_backend_linux::hotkeys::{Event, Session, Shortcut};
use std::sync::OnceLock;
use tokio::sync::watch;

static PLAN: OnceLock<watch::Sender<Plan>> = OnceLock::new();
const FALLBACK: &str =
    "Bind `aerocast toggle` or `aerocast run hotkey:<chord>` in desktop shortcuts";

fn report(status: Status) {
    tracing::info!("Linux hotkeys: {}", status.summary);
    status::publish(status);
}

pub(super) fn refresh(next: Plan) {
    if let Some(tx) = PLAN.get() {
        tx.send_if_modified(|old| {
            if old.bindings() == next.bindings() {
                return false;
            }
            *old = next;
            true
        });
    }
}

pub(crate) fn start(state: &LauncherState, sender: BrainSender, backend: Arc<dyn PlatformBackend>) {
    let Some(session) = Session::detect(backend.profile()) else {
        report(Status::empty(
            Phase::Unavailable,
            format!("No native desktop session. {FALLBACK}"),
        ));
        return;
    };
    let (tx, mut rx) = watch::channel(state.hotkey_plan());
    if PLAN.set(tx).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                return report(Status::empty(
                    Phase::Unavailable,
                    format!("{session:?} unavailable: {e}. {FALLBACK}"),
                ));
            }
        };
        runtime.block_on(async {
            loop {
                let plan = rx.borrow_and_update().clone();
                let shortcuts: Vec<_> = plan
                    .bindings()
                    .iter()
                    .map(|binding| {
                        let (id, label) = match &binding.command {
                            Some(key) => (format!("command-{key}"), format!("Run {key}")),
                            None => ("launcher".into(), "Toggle AeroCast".into()),
                        };
                        Shortcut {
                            chord: &binding.chord,
                            id,
                            label,
                        }
                    })
                    .collect();
                report(Status::empty(
                    Phase::Pending,
                    format!("{session:?}: registering {} shortcut(s)", shortcuts.len()),
                ));
                let result = session
                    .listen(&shortcuts, rx.changed(), |event| match event {
                        Event::Press(chord) => {
                            if let Some(press) = Press::capture(&sender, chord) {
                                press.dispatch(&sender, backend.as_ref());
                            }
                        }
                        Event::WaitingForApproval => report(Status::empty(
                            Phase::Approval,
                            format!("Waiting for desktop shortcut approval. {FALLBACK}"),
                        )),
                        Event::Registered {
                            active,
                            mut summary,
                        } => {
                            let registration = plan
                                .resolve(&Registration::default(), |chord| active.contains(chord));
                            if !registration.failed.is_empty() {
                                summary.push_str(&format!(
                                    "; unavailable: {}. {FALLBACK}",
                                    registration.failed.join(", ")
                                ));
                            }
                            report(Status {
                                phase: if session == Session::Portal {
                                    Phase::Portal
                                } else {
                                    Phase::Registered
                                },
                                errors: registration
                                    .failed
                                    .iter()
                                    .map(|chord| format!("{chord}: unavailable on {session:?}"))
                                    .collect(),
                                summary,
                                registration,
                            });
                        }
                    })
                    .await;
                if let Err(e) = result {
                    let mut failed = Status::empty(
                        Phase::Unavailable,
                        format!("{session:?} unavailable: {e}. {FALLBACK}"),
                    );
                    failed.registration = plan.resolve(&Registration::default(), |_| false);
                    report(failed);
                    // Don't repeatedly prompt after denial. Retry on a binding change.
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        });
    });
}
