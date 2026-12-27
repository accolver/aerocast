use cast_platform::{
    OsProfile,
    clipboard::{Policy, Watch, choose, decode},
};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;
mod wayland;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(super) fn watch(profile: OsProfile, watch: &dyn Watch) {
    loop {
        if let Some(policy) = watch.policy() {
            match profile {
                OsProfile::LinuxX11 => {
                    if x11(watch, &policy).is_err() {
                        watch.status("X11 clipboard unavailable: check DISPLAY and XFixes");
                    }
                }
                OsProfile::LinuxWaylandLayerShell => {
                    if !policy.unknown {
                        watch.status("Wayland source unknown: capture disabled by policy");
                    } else if wayland::run(watch, &policy).is_err() {
                        watch.status("Wayland clipboard unavailable: requires ext-data-control-v1 or wlr-data-control");
                    }
                }
                _ => {
                    watch.status("GNOME Wayland capture unavailable: requires an opt-in private Shell bridge; no bridge connected");
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn current(watch: &dyn Watch, p: &Policy) -> bool {
    watch
        .policy()
        .is_some_and(|c| c.epoch == p.epoch && c.revision == p.revision)
}

#[test]
fn interrupted_transfer_retains_replacement_owner() {
    use x11rb::protocol::{Event, xfixes::SelectionNotifyEvent};
    let mut pending = None;
    for owner in [7, 12] {
        let event = Event::XfixesSelectionNotify(SelectionNotifyEvent {
            owner,
            ..Default::default()
        });
        assert!(interrupted(event, &mut pending).is_none());
    }
    assert!(matches!(pending,Some(Event::XfixesSelectionNotify(e)) if e.owner==12));
}

fn interrupted(
    event: x11rb::protocol::Event,
    pending: &mut Option<x11rb::protocol::Event>,
) -> Option<x11rb::protocol::Event> {
    if matches!(event, x11rb::protocol::Event::XfixesSelectionNotify(_)) {
        *pending = Some(event);
        None
    } else {
        Some(event)
    }
}

fn x11(watch: &dyn Watch, p: &Policy) -> Result<()> {
    use x11rb::{
        connection::Connection,
        protocol::{
            Event,
            xfixes::{ConnectionExt as _, SelectionEventMask},
            xproto::*,
        },
    };
    let (c, screen) = x11rb::connect(None)?;
    let win = c.generate_id()?;
    c.create_window(
        0,
        win,
        c.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::default(),
    )?
    .check()?;
    let atom = |name: &[u8]| -> Result<u32> { Ok(c.intern_atom(false, name)?.reply()?.atom) };
    let clip = atom(b"CLIPBOARD")?;
    let targets = atom(b"TARGETS")?;
    let prop = atom(b"AEROCAST_SELECTION")?;
    c.xfixes_query_version(5, 0)?.reply()?;
    c.xfixes_select_selection_input(win, clip, SelectionEventMask::SET_SELECTION_OWNER)?
        .check()?;
    watch.status("X11 XFixes; source via owner WM_CLASS when available");
    let mut pending = None;
    while current(watch, p) {
        let event = match pending.take() {
            Some(event) => Some(event),
            None => c.poll_for_event()?,
        };
        let Some(event) = event else {
            std::thread::sleep(Duration::from_millis(80));
            continue;
        };
        let Event::XfixesSelectionNotify(change) = event else {
            continue;
        };
        if change.owner == 0 {
            continue;
        }
        let Ok(class) = c
            .get_property(
                false,
                change.owner,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                0,
                256,
            )?
            .reply()
        else {
            continue;
        };
        if class.bytes_after != 0 {
            continue;
        }
        let Ok(class) = std::str::from_utf8(&class.value) else {
            continue;
        };
        let ids = class
            .split('\0')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let source = ids.last().copied();
        if !p.allows(source) || ids.iter().any(|id| !p.allows(Some(id))) {
            continue;
        }
        let mut read = |target, cap: usize| -> Result<GetPropertyReply> {
            if c.get_selection_owner(clip)?.reply()?.owner != change.owner {
                return Err("owner changed".into());
            }
            c.convert_selection(win, clip, target, prop, change.selection_timestamp)?;
            c.flush()?;
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(1) && current(watch, p) {
                let event = match c.poll_for_event()? {
                    Some(e) => interrupted(e, &mut pending).ok_or("selection changed")?,
                    None => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                };
                match event {
                    Event::SelectionNotify(e)
                        if e.requestor == win
                            && e.time == change.selection_timestamp
                            && e.target == target
                            && e.selection == clip
                            && e.property == prop =>
                    {
                        let reply = c
                            .get_property(
                                true,
                                win,
                                prop,
                                AtomEnum::ANY,
                                0,
                                cap.div_ceil(4) as u32,
                            )?
                            .reply()?;
                        if reply.bytes_after != 0
                            || reply.value.len() > cap
                            || c.get_selection_owner(clip)?.reply()?.owner != change.owner
                        {
                            return Err("invalid transfer".into());
                        }
                        return Ok(reply);
                    }
                    _ => std::thread::sleep(Duration::from_millis(5)),
                }
            }
            Err("selection timeout".into())
        };
        let Ok(offered) = read(targets, 4096) else {
            continue;
        };
        if offered.type_ != u32::from(AtomEnum::ATOM) {
            continue;
        }
        let Some(atoms) = offered.value32() else {
            continue;
        };
        let Ok(types) = atoms
            .map(|id| -> Result<String> {
                Ok(String::from_utf8(c.get_atom_name(id)?.reply()?.name)?)
            })
            .collect::<Result<Vec<_>>>()
        else {
            continue;
        };
        let Some(mime) = choose(&types) else { continue };
        let target = atom(mime.as_bytes())?;
        let Ok(data) = read(target, p.cap) else {
            continue;
        };
        let raw = Zeroizing::new(data.value);
        if data.type_ == target
            && data.format == 8
            && let Some(text) = decode(mime, &raw, p.cap)
        {
            watch.submit(p, source.map(str::to_owned), Zeroizing::new(text));
        }
    }
    Ok(())
}
