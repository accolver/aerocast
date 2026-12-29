//! Best-effort X11 identity for exclusions. Client-supplied properties are
//! not proof of ownership and must not authorize synthetic input.
use cast_platform::FrontmostApp;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::sync_channel,
};
use std::time::Duration;
use x11rb::{
    connection::Connection,
    protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window},
    rust_connection::RustConnection,
};

const MAX_CLASS: u32 = 1024;

pub(super) fn query() -> Option<FrontmostApp> {
    // Both connection setup and synchronous replies can stall. Limit the
    // entire backend to one in-flight probe, even after the caller times out.
    static BUSY: AtomicBool = AtomicBool::new(false);
    struct Permit;
    impl Drop for Permit {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    let permit = Permit;
    let (tx, rx) = sync_channel(1);
    std::thread::Builder::new()
        .name("frontmost-x11".into())
        .spawn(move || {
            let result = probe();
            drop(permit);
            let _ = tx.try_send(result);
        })
        .ok()?;
    rx.recv_timeout(Duration::from_millis(75)).ok()?
}

fn scalar(conn: &RustConnection, window: Window, property: Atom, kind: AtomEnum) -> Option<u32> {
    let reply = conn
        .get_property(false, window, property, kind, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    if reply.type_ != Atom::from(kind) || reply.bytes_after != 0 || reply.value_len != 1 {
        return None;
    }
    reply.value32()?.next().filter(|&value| value != 0)
}

fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Use the same kernel start ticks as the system process identity checks.
    let process = super::system::parse_stat(&stat, 1, 1, 0.)?;
    if process.id.pid != pid {
        return None;
    }
    process.id.start.parse().ok().filter(|&start| start != 0)
}

fn class_pair(bytes: &[u8]) -> Option<(&str, &str)> {
    let raw = std::str::from_utf8(bytes).ok()?.strip_suffix('\0')?;
    let (instance, class) = raw.split_once('\0')?;
    for part in [instance, class] {
        if part.trim().is_empty() || !part.is_ascii() || part.chars().any(char::is_control) {
            return None;
        }
    }
    Some((instance.trim(), class.trim()))
}

fn probe() -> Option<FrontmostApp> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let active = conn.intern_atom(true, b"_NET_ACTIVE_WINDOW").ok()?;
    let owner = conn.intern_atom(true, b"_NET_WM_PID").ok()?;
    let active = active.reply().ok()?.atom;
    let owner = owner.reply().ok()?.atom;
    if active == 0 || owner == 0 {
        return None;
    }
    let focused = || scalar(&conn, root, active, AtomEnum::WINDOW);
    let window = focused().filter(|&w| w != root)?;
    let pid_for_window = || scalar(&conn, window, owner, AtomEnum::CARDINAL);
    let pid = pid_for_window()?;
    let process_start_time = start_time(pid)?;
    let reply = conn
        .get_property(
            false,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            0,
            MAX_CLASS / 4,
        )
        .ok()?
        .reply()
        .ok()?;
    if reply.type_ != Atom::from(AtomEnum::STRING)
        || reply.format != 8
        || reply.bytes_after != 0
        || reply.value_len as usize != reply.value.len()
    {
        return None;
    }
    let (instance, class) = class_pair(&reply.value)?;
    if pid_for_window()? != pid || start_time(pid)? != process_start_time || focused()? != window {
        return None;
    }
    Some(FrontmostApp {
        pid,
        process_start_time,
        app_id: class.into(),
        name: instance.into(),
    })
}

#[cfg(test)]
mod tests {
    use crate::{BackendCapabilities, LinuxBackend, OsProfile, PlatformBackend};
    use std::time::{Duration, Instant};
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, PropMode, WindowClass},
        wrapper::ConnectionExt as _,
    };

    #[test]
    fn wm_class_preserves_both_exclusion_keys_and_rejects_ambiguous_values() {
        assert_eq!(
            super::class_pair(b" vault\0Bitwarden\0"),
            Some(("vault", "Bitwarden"))
        );
        for raw in [
            b"vault\0".as_slice(),
            b"vault\0app",
            b"a\0b\0c\0",
            b"a\0 \0",
            b"\xff\0app\0",
        ] {
            assert_eq!(super::class_pair(raw), None);
        }
    }

    #[test]
    fn wayland_does_not_attribute_xwayland_windows() {
        for profile in [
            OsProfile::LinuxWaylandGnome,
            OsProfile::LinuxWaylandLayerShell,
        ] {
            assert!(
                LinuxBackend::with_profile(profile)
                    .frontmost_app()
                    .is_none()
            );
        }
    }

    #[test]
    #[expect(clippy::disallowed_types, reason = "Measure a real X11 server stall")]
    #[ignore = "sets root properties and grabs the server; requires a disposable Xvfb display"]
    fn x11_active_window_and_stalled_server() {
        assert_eq!(
            std::env::var("DISPLAY").unwrap(),
            std::env::var("CAST_TEST_XVFB_DISPLAY").unwrap()
        );
        let backend = LinuxBackend::with_profile(OsProfile::LinuxX11);
        assert!(
            !backend
                .capabilities()
                .contains(BackendCapabilities::SYNTHETIC_PASTE)
        );
        let (conn, screen) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id().unwrap();
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )
        .unwrap()
        .check()
        .unwrap();
        let atom = |name: &[u8]| conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
        let active = atom(b"_NET_ACTIVE_WINDOW");
        let pid = atom(b"_NET_WM_PID");
        let set_pid = |pids: &[u32]| {
            conn.change_property32(PropMode::REPLACE, window, pid, AtomEnum::CARDINAL, pids)
                .unwrap()
                .check()
                .unwrap();
        };
        let set_class = |bytes: &[u8]| {
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                bytes,
            )
            .unwrap()
            .check()
            .unwrap();
        };
        conn.change_property32(PropMode::REPLACE, root, active, AtomEnum::WINDOW, &[window])
            .unwrap()
            .check()
            .unwrap();
        assert!(backend.frontmost_app().is_none());
        let me = std::process::id();
        set_pid(&[me]);
        set_class(b"keepassxc\0org.keepassxc.KeePassXC\0");
        let app = backend.frontmost_app().expect("active X11 app");
        assert_eq!(app.pid, me);
        assert_eq!(app.app_id, "org.keepassxc.KeePassXC");
        assert_eq!(app.name, "keepassxc");
        let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
        let start = stat
            .rsplit_once(") ")
            .unwrap()
            .1
            .split_whitespace()
            .nth(19)
            .unwrap();
        assert_eq!(app.process_start_time, start.parse::<u64>().unwrap());
        for ids in [&[0][..], &[u32::MAX], &[me, me]] {
            set_pid(ids);
            assert!(backend.frontmost_app().is_none());
        }
        set_pid(&[me]);
        for bytes in [
            b"bad\0".as_slice(),
            b"a\0b\0c\0",
            b"\0b\0",
            b"a\0b\n\0",
            &[b'x'; 4096],
        ] {
            set_class(bytes);
            assert!(backend.frontmost_app().is_none());
        }
        conn.grab_server().unwrap().check().unwrap();
        let before = Instant::now();
        for _ in 0..10 {
            assert!(backend.frontmost_app().is_none());
        }
        assert!(before.elapsed() < Duration::from_millis(500));
        conn.ungrab_server().unwrap().check().unwrap();
    }
}
