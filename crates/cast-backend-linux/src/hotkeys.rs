//! Native desktop shortcuts. Only compositor-approved or passively grabbed chords are delivered.
use cast_platform::OsProfile;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

pub type NativeResult<T> = Result<T, Box<dyn std::error::Error>>;

pub struct Shortcut<'a> {
    pub chord: &'a str,
    pub id: String,
    pub label: String,
}

pub enum Event<'a> {
    WaitingForApproval,
    Registered {
        active: BTreeSet<&'a str>,
        summary: String,
    },
    Press(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Portal,
    X11,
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

fn session_kind(profile: OsProfile, wayland: bool, display: bool) -> Option<Session> {
    if wayland {
        Some(Session::Portal)
    } else if display && profile == OsProfile::LinuxX11 {
        Some(Session::X11)
    } else {
        None
    }
}

impl Session {
    pub fn detect(profile: OsProfile) -> Option<Self> {
        let diag = crate::LinuxBackend::with_profile(profile).diagnostics();
        session_kind(
            diag.profile,
            diag.wayland_display.is_some() || diag.session_type.eq_ignore_ascii_case("wayland"),
            diag.x11_display.is_some(),
        )
    }

    /// Grabs belong to a single session. Release them together on reload.
    pub async fn listen(
        self,
        shortcuts: &[Shortcut<'_>],
        changed: impl Future,
        emit: impl Fn(Event<'_>),
    ) -> NativeResult<()> {
        if shortcuts.is_empty() {
            return Err("no supported active bindings".into());
        }
        match self {
            Self::X11 => tokio::select! {
                _ = changed => Ok(()),
                result = x11(shortcuts, &emit) => result,
            },
            Self::Portal => portal(shortcuts, changed, &emit).await,
        }
    }
}

async fn portal(
    shortcuts: &[Shortcut<'_>],
    changed_plan: impl Future,
    emit: &impl Fn(Event<'_>),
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
        let requested: Vec<_> = shortcuts
            .iter()
            .map(|binding| {
                ids.insert(binding.id.clone(), binding.chord);
                NewShortcut::new(binding.id.clone(), binding.label.clone())
                    .preferred_trigger(trigger(binding.chord).as_str())
            })
            .collect();
        emit(Event::WaitingForApproval);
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
            emit(Event::Registered {
                active: enabled.iter().map(|id| ids[id]).collect(),
                summary: format!(
                    "Desktop portal: {}/{} active ({}).",
                    enabled.len(),
                    ids.len(),
                    actual.join(", ")
                ),
            });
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
                        && let Some(chord) = ids.get(event.shortcut_id()) { emit(Event::Press(chord)); }
                }
            }
        }
    };
    let result = tokio::select! {
        _ = changed_plan => Ok(()),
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
    bindings: &[Shortcut<'a>],
) -> NativeResult<BTreeMap<(u8, u16), &'a str>> {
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
            missing.push(binding.chord);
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
                missing.push(binding.chord);
                break;
            }
            acquired.push(exact);
        }
        for exact in acquired {
            registered.insert((key, exact), binding.chord);
        }
    }
    if registered.is_empty() {
        return Err(format!("no available X11 shortcuts: {}", missing.join(", ")).into());
    }
    Ok(registered)
}

async fn x11(shortcuts: &[Shortcut<'_>], emit: &impl Fn(Event<'_>)) -> NativeResult<()> {
    use std::os::fd::AsFd;
    use x11rb::{
        connection::Connection,
        protocol::{Event as XEvent, xproto::Mapping},
    };
    // The connection owns all grabs; dropping it on reload releases them together.
    let (conn, screen) = x11rb::connect(None)?;
    let registered = grab(&conn, conn.setup().roots[screen].root, shortcuts)?;
    let active: BTreeSet<_> = registered.values().copied().collect();
    emit(Event::Registered {
        summary: format!("X11: {}/{} registered", active.len(), shortcuts.len()),
        active,
    });
    let fd = async_io::Async::new(conn.stream().as_fd())?;
    let mut last_release = None;
    loop {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                XEvent::KeyPress(key) => {
                    let chord = (key.detail, u16::from(key.state) & 0xff);
                    if key.response_type & 0x80 == 0
                        && last_release != Some((key.detail, key.time))
                        && let Some(binding) = registered.get(&chord)
                    {
                        emit(Event::Press(binding));
                    }
                }
                XEvent::KeyRelease(key) => last_release = Some((key.detail, key.time)),
                XEvent::MappingNotify(change) if change.request != Mapping::POINTER => {
                    return Ok(());
                }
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
    fn portal_uses_xdg_accelerator_names() {
        assert_eq!(trigger("mod-ctrl-alt-shift-e"), "LOGO+CTRL+ALT+SHIFT+e");
        assert_eq!(trigger("alt-space"), "ALT+space");
        assert_eq!(trigger("ctrl-enter"), "CTRL+Return");
    }

    #[test]
    fn never_grab_xwayland_or_claim_headless_support() {
        assert_eq!(
            session_kind(OsProfile::LinuxX11, false, true),
            Some(Session::X11)
        );
        assert_eq!(
            session_kind(OsProfile::LinuxWaylandGnome, true, true),
            Some(Session::Portal)
        );
        assert_eq!(
            session_kind(OsProfile::LinuxX11, true, true),
            Some(Session::Portal)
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
        let bindings = ["alt-space", "ctrl-shift-e"].map(|chord| Shortcut {
            chord,
            id: chord.into(),
            label: chord.into(),
        });
        let keys = grab(&owner, root, &bindings).unwrap();
        let &(space, _) = keys.iter().find(|(_, b)| **b == "alt-space").unwrap().0;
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
        assert!(remaining.values().all(|b| *b == "ctrl-shift-e"));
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
