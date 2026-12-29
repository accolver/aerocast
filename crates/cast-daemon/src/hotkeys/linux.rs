//! Native desktop shortcuts. Only compositor-approved or passively grabbed chords are delivered.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::watch;

static PLAN: OnceLock<watch::Sender<Vec<Binding>>> = OnceLock::new();
static STATUS: Mutex<(bool, String)> = Mutex::new((false, String::new()));
const FALLBACK: &str =
    "Bind `aerocast toggle` or `aerocast run hotkey:<chord>` in desktop shortcuts";
type NativeResult<T> = Result<T, Box<dyn std::error::Error>>;

pub(crate) fn status() -> String {
    let guard = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if guard.1.is_empty() {
        "Not started".into()
    } else {
        guard.1.clone()
    }
}

pub(crate) fn active() -> bool {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).0
}

fn report(active: bool, message: String) {
    tracing::info!("Linux hotkeys: {message}");
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = (active, message);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Binding {
    chord: String,
    command: Option<String>,
}

fn bindings(cfg: &AeroCastConfig, available: impl Fn(&str) -> bool) -> Vec<Binding> {
    let mut seen = BTreeSet::new();
    std::iter::once((None, &cfg.general.hotkey))
        .chain(
            cfg.hotkeys
                .iter()
                .filter(|(k, _)| available(k))
                .map(|(k, v)| (Some(k.clone()), v)),
        )
        .filter_map(|(command, raw)| {
            let chord = canonical(raw).ok()?;
            if cast_platform::hotkey::is_double_tap(&chord) || !seen.insert(chord.clone()) {
                tracing::warn!("Skipping unsupported or duplicate shortcut {chord}. {FALLBACK}");
                return None;
            }
            Some(Binding { chord, command })
        })
        .collect()
}

fn plan(state: &LauncherState) -> Vec<Binding> {
    bindings(state.config(), |key| state.hotkey_available(key))
}

fn trigger(chord: &str) -> String {
    chord
        .split('-')
        .map(|part| match part {
            "mod" => "LOGO",
            "ctrl" => "CTRL",
            "alt" => "ALT",
            "shift" => "SHIFT",
            "enter" => "Return",
            "tab" => "Tab",
            key => key,
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn session_kind(profile: OsProfile, wayland: bool, display: bool) -> Option<&'static str> {
    if wayland {
        Some("portal")
    } else if display && profile == OsProfile::LinuxX11 {
        Some("X11")
    } else {
        None
    }
}

fn activate(binding: &Binding, config: &AeroCastConfig) -> Option<IpcRequest> {
    let (raw, req) = match &binding.command {
        None => (&config.general.hotkey, IpcRequest::Toggle),
        Some(key) => (
            config.hotkeys.get(key)?,
            IpcRequest::RunCommand {
                stable_key: key.clone(),
                args: vec![],
            },
        ),
    };
    (canonical(raw).ok()? == binding.chord).then_some(req)
}

pub(crate) fn refresh(state: &LauncherState) {
    if let Some(tx) = PLAN.get() {
        let next = plan(state);
        tx.send_if_modified(|old| {
            if *old == next {
                return false;
            }
            *old = next;
            true
        });
    }
}

pub(crate) fn start(state: &LauncherState, sender: BrainSender, backend: Arc<dyn PlatformBackend>) {
    let diag = cast_backend_linux::LinuxBackend::with_profile(backend.profile()).diagnostics();
    let Some(kind) = session_kind(
        diag.profile,
        diag.wayland_display.is_some() || diag.session_type.eq_ignore_ascii_case("wayland"),
        diag.x11_display.is_some(),
    ) else {
        report(false, format!("No native desktop session. {FALLBACK}"));
        return;
    };
    let (tx, mut rx) = watch::channel(plan(state));
    if PLAN.set(tx).is_err() {
        return;
    }
    let dispatch = move |binding: &Binding| {
        let epoch = sender.epoch();
        if epoch % 2 != 0 || backend.is_session_locked() {
            return;
        }
        let origin = backend.frontmost_app();
        let profile = backend.profile();
        let binding = binding.clone();
        let result = sender.request(move |brain| {
            if brain.state.lock_epoch() != epoch {
                return error("session_changed", "Session changed");
            }
            let Some(request) = activate(&binding, brain.state.config()) else {
                return error("invalid_hotkey", "Binding changed");
            };
            if brain.state.capture_registered_shortcut(&binding.chord) {
                brain.publish_snapshot();
                return IpcResponse::Ok { message: None, data: None };
            }
            brain.handle_ipc(request, origin, profile)
        });
        if let IpcResponse::Error { message, .. } = result {
            tracing::warn!("Hotkey: {message}");
        }
    };
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                report(false, format!("{kind} unavailable: {e}. {FALLBACK}"));
                return;
            }
        };
        runtime.block_on(async {
            loop {
                let bindings = rx.borrow_and_update().clone();
                report(
                    false,
                    format!("{kind}: registering {} shortcut(s)", bindings.len()),
                );
                let result = if bindings.is_empty() {
                    Err("no supported active bindings".into())
                } else if kind == "X11" {
                    tokio::select! {
                        _ = rx.changed() => continue,
                        result = x11(&bindings, &dispatch) => result,
                    }
                } else {
                    portal(&bindings, &dispatch, &mut rx).await
                };
                if let Err(e) = result {
                    report(false, format!("{kind} unavailable: {e}. {FALLBACK}"));
                    // Don't repeatedly prompt after denial. Retry on a binding change.
                    if rx.changed().await.is_err() {
                        break;
                    }
                }
            }
        });
    });
}

async fn portal(
    bindings: &[Binding],
    dispatch: &impl Fn(&Binding),
    rx: &mut watch::Receiver<Vec<Binding>>,
) -> NativeResult<()> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use futures_util::StreamExt;
    let proxy = tokio::time::timeout(Duration::from_secs(5), GlobalShortcuts::new()).await??;
    let session = tokio::time::timeout(
        Duration::from_secs(10),
        proxy.create_session(Default::default()),
    )
    .await??;
    let run = async {
        // A portal connection may carry signals for more than one session.
        let path = serde_json::to_value(&session)?;
        let mut activated = Box::pin(proxy.receive_activated().await?);
        let mut changed = Box::pin(proxy.receive_shortcuts_changed().await?);
        let mut closed = Box::pin(session.receive_closed().await?);
        let mut ids = BTreeMap::new();
        let requested: Vec<_> = bindings
            .iter()
            .map(|binding| {
                let (id, label) = match &binding.command {
                    Some(key) => (format!("command-{key}"), format!("Run {key}")),
                    None => ("launcher".into(), "Toggle AeroCast".into()),
                };
                ids.insert(id.clone(), binding);
                NewShortcut::new(id, label).preferred_trigger(trigger(&binding.chord).as_str())
            })
            .collect();
        report(
            false,
            format!("Waiting for desktop shortcut approval. {FALLBACK}"),
        );
        let response = tokio::time::timeout(
            Duration::from_secs(120),
            proxy.bind_shortcuts(&session, &requested, None, Default::default()),
        )
        .await??
        .response()?;
        let approved = |shortcuts: &[ashpd::desktop::global_shortcuts::Shortcut]| {
            let mut enabled = BTreeSet::new();
            let mut actual = Vec::new();
            for shortcut in shortcuts {
                if ids.contains_key(shortcut.id()) && !shortcut.trigger_description().is_empty() {
                    enabled.insert(shortcut.id().to_owned());
                    actual.push(format!(
                        "{}: {}",
                        shortcut.id(),
                        shortcut.trigger_description()
                    ));
                }
            }
            let fallback = if enabled.len() < ids.len() {
                FALLBACK
            } else {
                ""
            };
            report(
                !enabled.is_empty(),
                format!(
                    "Desktop portal: {}/{} active ({}). {fallback}",
                    enabled.len(),
                    ids.len(),
                    actual.join(", ")
                ),
            );
            enabled
        };
        let mut enabled = approved(response.shortcuts());
        loop {
            tokio::select! {
                _ = closed.next() => return Err("desktop portal session closed".into()),
                signal = changed.next() => {
                    let Some(event) = signal else { return Err("portal disconnected".into()); };
                    if path == event.session_handle().as_str() { enabled = approved(event.shortcuts()); }
                }
                signal = activated.next() => {
                    let Some(event) = signal else { return Err("portal disconnected".into()); };
                    if path == event.session_handle().as_str() && enabled.contains(event.shortcut_id())
                        && let Some(binding) = ids.get(event.shortcut_id()) { dispatch(binding); }
                }
            }
        }
    };
    let result = tokio::select! {
        _ = rx.changed() => Ok(()),
        result = run => result,
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), session.close()).await;
    result
}

fn lock_variants(mask: u16) -> Vec<u16> {
    (0..=255).filter(|bits| bits & !mask == 0).collect()
}

fn grab<'a>(
    conn: &x11rb::rust_connection::RustConnection,
    root: u32,
    bindings: &'a [Binding],
) -> NativeResult<BTreeMap<(u8, u16), &'a Binding>> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt, GrabMode},
    };
    let setup = conn.setup();
    let min = setup.min_keycode;
    let keys = conn
        .get_keyboard_mapping(min, setup.max_keycode - min + 1)?
        .reply()?;
    let width = usize::from(keys.keysyms_per_keycode);
    if width == 0 {
        return Err("empty X11 keyboard map".into());
    }
    let code = |symbol| {
        keys.keysyms
            .chunks_exact(width)
            .position(|group| group[0] == symbol)
            .map(|index| min + index as u8)
    };
    let modifiers = conn.get_modifier_mapping()?.reply()?;
    let per_modifier = modifiers.keycodes.len() / 8;
    if per_modifier == 0 {
        return Err("empty X11 modifier map".into());
    }
    let modifier = |symbols: &[u32]| {
        modifiers
            .keycodes
            .chunks_exact(per_modifier)
            .position(|group| {
                symbols
                    .iter()
                    .filter_map(|sym| code(*sym))
                    .any(|key| group.contains(&key))
            })
            .map(|index| 1u16 << index)
    };
    let locks = 2 | modifier(&[0xff7f]).unwrap_or(0) | modifier(&[0xff14]).unwrap_or(0);
    let mut registered = BTreeMap::new();
    let mut missing = vec![];
    for binding in bindings {
        // Resolve names from the server map, not a US keycode table. Never use AnyKey or AnyModifier.
        let mut parts = binding.chord.rsplit('-');
        let symbol = match parts.next().unwrap_or_default() {
            "space" => 0x20,
            "enter" => 0xff0d,
            "tab" => 0xff09,
            key if key.len() == 1 => u32::from(key.as_bytes()[0]),
            _ => return Err("invalid X11 key".into()),
        };
        let mask = parts.try_fold(0u16, |mask, name| {
            Some(
                mask | match name {
                    "mod" => modifier(&[0xffeb, 0xffec])?,
                    "alt" => modifier(&[0xffe9, 0xffea])?,
                    "ctrl" => 4,
                    "shift" => 1,
                    _ => return None,
                },
            )
        });
        let (Some(key), Some(mask)) = (code(symbol), mask.filter(|m| m & locks == 0)) else {
            missing.push(binding.chord.as_str());
            continue;
        };
        let mut acquired: Vec<u16> = Vec::new();
        for variant in lock_variants(locks) {
            let exact = mask | variant;
            if registered.contains_key(&(key, exact))
                || conn
                    .grab_key(
                        false,
                        root,
                        exact.into(),
                        key,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )?
                    .check()
                    .is_err()
            {
                // A conflict with even one lock state must not leave a partial grab.
                for prior in acquired.drain(..) {
                    conn.ungrab_key(key, root, prior.into())?.check()?;
                }
                missing.push(binding.chord.as_str());
                break;
            }
            acquired.push(exact);
        }
        for exact in acquired {
            registered.insert((key, exact), binding);
        }
    }
    if registered.is_empty() {
        return Err(format!("no available X11 shortcuts: {}", missing.join(", ")).into());
    }
    let mut message = format!(
        "X11: {}/{} registered",
        bindings.len() - missing.len(),
        bindings.len()
    );
    if !missing.is_empty() {
        message.push_str(&format!(
            "; unavailable: {}. {FALLBACK}",
            missing.join(", ")
        ));
    }
    report(true, message);
    Ok(registered)
}

async fn x11(bindings: &[Binding], dispatch: &impl Fn(&Binding)) -> NativeResult<()> {
    use std::os::fd::AsFd;
    use x11rb::{
        connection::Connection,
        protocol::{Event, xproto::Mapping},
    };
    // The connection owns all grabs; dropping it on reload releases them together.
    let (conn, screen) = x11rb::connect(None)?;
    let registered = grab(&conn, conn.setup().roots[screen].root, bindings)?;
    let fd = async_io::Async::new(conn.stream().as_fd())?;
    let mut last_release = None;
    loop {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::KeyPress(key) => {
                    let chord = (key.detail, u16::from(key.state) & 0xff);
                    if key.response_type & 0x80 == 0
                        && last_release != Some((key.detail, key.time))
                        && let Some(binding) = registered.get(&chord)
                    {
                        dispatch(binding);
                    }
                }
                Event::KeyRelease(key) => last_release = Some((key.detail, key.time)),
                Event::MappingNotify(change) if change.request != Mapping::POINTER => return Ok(()),
                _ => {}
            }
        }
        fd.readable().await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_wins_conflicts_and_only_live_commands_get_native_bindings() {
        let mut cfg = AeroCastConfig::default_for_profile(OsProfile::LinuxX11);
        cfg.general.hotkey = "Alt+Space".into();
        cfg.hotkeys = BTreeMap::from([
            ("missing".into(), "ctrl-p".into()),
            ("conflict".into(), "alt-space".into()),
            ("picker".into(), "hyper-e".into()),
            ("unsupported".into(), "double-alt".into()),
        ]);
        let plan = bindings(&cfg, |key| key != "missing");
        assert_eq!(plan.len(), 2);
        assert!(matches!(activate(&plan[0], &cfg), Some(IpcRequest::Toggle)));
        assert!(
            matches!(activate(&plan[1], &cfg), Some(IpcRequest::RunCommand { stable_key, .. }) if stable_key == "picker")
        );
        cfg.hotkeys.insert("picker".into(), "ctrl-p".into());
        cfg.general.hotkey = "super-tab".into();
        assert!(activate(&plan[0], &cfg).is_none());
        assert!(activate(&plan[1], &cfg).is_none());
    }

    #[test]
    fn portal_uses_xdg_accelerator_names() {
        assert_eq!(trigger("mod-ctrl-alt-shift-e"), "LOGO+CTRL+ALT+SHIFT+e");
        assert_eq!(trigger("alt-space"), "ALT+space");
        assert_eq!(trigger("ctrl-enter"), "CTRL+Return");
    }

    #[test]
    fn never_grab_xwayland_or_claim_headless_support() {
        assert_eq!(session_kind(OsProfile::LinuxX11, false, true), Some("X11"));
        assert_eq!(
            session_kind(OsProfile::LinuxWaylandGnome, true, true),
            Some("portal")
        );
        assert_eq!(
            session_kind(OsProfile::LinuxX11, true, true),
            Some("portal")
        );
        assert_eq!(session_kind(OsProfile::LinuxX11, false, false), None);
    }

    #[test]
    fn passive_grabs_cover_only_lock_variations() {
        assert_eq!(lock_variants(2 | 16), vec![0, 2, 16, 18]);
        assert_eq!(lock_variants(2), vec![0, 2]);
    }

    #[test]
    fn isolated_x11_conflicts_release_partial_grabs_and_preserve_other_chords() {
        use x11rb::{
            connection::Connection,
            protocol::xproto::{ConnectionExt, GrabMode},
        };
        // Never touch the user's display. Run this check only on an explicit test X server.
        let Ok(display) = std::env::var("AEROCAST_TEST_XVFB") else {
            return;
        };
        let (owner, screen) = x11rb::connect(Some(&display)).unwrap();
        let root = owner.setup().roots[screen].root;
        let bindings = [
            Binding {
                chord: "alt-space".into(),
                command: None,
            },
            Binding {
                chord: "ctrl-shift-e".into(),
                command: Some("picker".into()),
            },
        ];
        let keys = grab(&owner, root, &bindings).unwrap();
        let &(space, _) = keys.iter().find(|(_, b)| b.command.is_none()).unwrap().0;
        let (other, _) = x11rb::connect(Some(&display)).unwrap();
        assert!(grab(&other, root, &bindings).is_err());
        drop(owner);
        let (blocker, _) = x11rb::connect(Some(&display)).unwrap();
        blocker
            .grab_key(
                false,
                root,
                10u16.into(),
                space,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .unwrap()
            .check()
            .unwrap();
        let remaining = grab(&other, root, &bindings).unwrap();
        assert!(remaining.values().all(|b| b.command.is_some()));
        // The failed registration must have rolled back its first, unlocked variant.
        blocker
            .grab_key(
                false,
                root,
                8u16.into(),
                space,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .unwrap()
            .check()
            .unwrap();
    }
}
