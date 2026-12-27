use super::{MAX_CLASS, MAX_TARGETS, Transport};
use std::time::{Duration, Instant};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::*,
    },
    rust_connection::RustConnection,
};

pub(super) struct Selection {
    conn: RustConnection,
    requestor: Window,
    clipboard: Atom,
    targets: Atom,
    property: Atom,
    owner: Option<Window>,
    deadline: Instant,
}

impl Selection {
    pub(super) fn open(deadline: Instant) -> Option<Self> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        if Instant::now() >= deadline {
            return None;
        }
        let requestor = conn.generate_id().ok()?;
        conn.create_window(
            0,
            requestor,
            conn.setup().roots.get(screen)?.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::default(),
        )
        .ok()?
        .check()
        .ok()?;
        let atom = |name: &[u8]| {
            if Instant::now() >= deadline {
                return None;
            }
            Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
        };
        let clipboard = atom(b"CLIPBOARD")?;
        let targets = atom(b"TARGETS")?;
        let property = atom(b"AEROCAST_SNIPPET_SELECTION")?;
        // Ordinary GetSelectionOwner comparisons miss A -> B -> A and
        // same-window reassertions. Subscribe before taking the first sample.
        conn.xfixes_query_version(5, 0).ok()?.reply().ok()?;
        conn.xfixes_select_selection_input(
            requestor,
            clipboard,
            SelectionEventMask::SET_SELECTION_OWNER
                | SelectionEventMask::SELECTION_WINDOW_DESTROY
                | SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )
        .ok()?
        .check()
        .ok()?;
        Some(Self {
            conn,
            requestor,
            clipboard,
            targets,
            property,
            owner: None,
            deadline,
        })
    }

    fn live(&self) -> Option<()> {
        (Instant::now() < self.deadline).then_some(())
    }

    // This private connection receives only the requested selection events.
    // A round trip before polling drains changes already sent by the server.
    fn stable_owner(&self) -> Option<Window> {
        self.live()?;
        let owner = self
            .conn
            .get_selection_owner(self.clipboard)
            .ok()?
            .reply()
            .ok()?
            .owner;
        if owner == NONE
            || self.owner.is_some_and(|old| old != owner)
            || self.conn.poll_for_event().ok()?.is_some()
        {
            return None;
        }
        self.live()?;
        Some(owner)
    }

    fn convert(&self, target: Atom, cap: usize) -> Option<GetPropertyReply> {
        self.stable_owner()?;
        self.conn
            .convert_selection(
                self.requestor,
                self.clipboard,
                target,
                self.property,
                CURRENT_TIME,
            )
            .ok()?;
        self.conn.flush().ok()?;
        loop {
            self.live()?;
            match self.conn.poll_for_event().ok()? {
                Some(Event::SelectionNotify(event))
                    if event.requestor == self.requestor
                        && event.selection == self.clipboard
                        && event.target == target
                        && event.property == self.property =>
                {
                    break;
                }
                // Includes conversion refusals (property NONE), XFixes changes
                // and mismatched notifications. Never retry a different type.
                Some(_) => return None,
                None => std::thread::sleep(
                    Duration::from_millis(3)
                        .min(self.deadline.saturating_duration_since(Instant::now())),
                ),
            }
        }
        self.stable_owner()?;
        // X11 lengths are in 32-bit words. The policy layer checks the exact
        // byte count, type, format and bytes_after; never follow INCR.
        self.conn
            .get_property(
                true,
                self.requestor,
                self.property,
                AtomEnum::ANY,
                0,
                u32::try_from(cap.div_ceil(4)).ok()?,
            )
            .ok()?
            .reply()
            .ok()
    }
}

impl Transport for Selection {
    fn owner(&mut self) -> Option<(Window, GetPropertyReply)> {
        let owner = self.stable_owner()?;
        self.owner = Some(owner);
        let class = self
            .conn
            .get_property(
                false,
                owner,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                0,
                (MAX_CLASS / 4) as u32,
            )
            .ok()?
            .reply()
            .ok()?;
        self.stable_owner()?;
        Some((owner, class))
    }

    fn targets(&mut self) -> Option<GetPropertyReply> {
        self.convert(self.targets, MAX_TARGETS * 4)
    }

    fn name(&mut self, atom: Atom) -> Option<String> {
        self.live()?;
        let bytes = self.conn.get_atom_name(atom).ok()?.reply().ok()?.name;
        if bytes.len() > 128 {
            return None;
        }
        String::from_utf8(bytes).ok()
    }

    fn data(&mut self, target: Atom, cap: usize) -> Option<GetPropertyReply> {
        self.convert(target, cap)
    }
}
