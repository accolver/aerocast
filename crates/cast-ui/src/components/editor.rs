//! Single source of selection, preedit and geometry for native launcher inputs.
//! Byte offsets internally; UTF-16 only at the platform boundary.
use crate::*;
use gpui::{EntityInputHandler, Point, ShapedLine, UTF16Selection};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

fn byte(s: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        n += c.len_utf16();
        if n > units {
            return i;
        }
    }
    s.len()
}

fn bytes(s: &str, r: Range<usize>) -> Range<usize> {
    byte(s, r.start)..byte(s, r.end.max(r.start))
}

fn units(s: &str, r: Range<usize>) -> Range<usize> {
    s[..r.start].encode_utf16().count()..s[..r.end].encode_utf16().count()
}

#[derive(Default)]
struct Buffer {
    text: String,
    revision: u64,
    preferred_x: Option<Pixels>,
    head: usize,
    anchor: usize,
    marked: Option<Range<usize>>,
    before_mark: Option<(usize, usize, Zeroizing<String>)>,
    multiline: bool,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.text.zeroize();
    }
}

impl Buffer {
    fn boundary_after(&self, pos: usize) -> usize {
        if pos >= self.text.len() {
            return self.text.len();
        }
        self.text
            .grapheme_indices(true)
            .find(|(i, _)| *i >= pos)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn native_range(&self, range: Range<usize>) -> Range<usize> {
        let r = bytes(&self.text, range);
        if self.marked.is_some() {
            return r;
        }
        let end = self.boundary_after(r.end);
        let start = if r.is_empty() {
            end
        } else {
            self.text
                .grapheme_indices(true)
                .rev()
                .find(|(i, _)| *i <= r.start)
                .map_or(0, |(i, _)| i)
        };
        start..end
    }

    fn normalize(&mut self) {
        if self.marked.is_none() {
            self.head = self.boundary_after(self.head);
            self.anchor = self.boundary_after(self.anchor);
        }
    }

    fn selection(&self) -> Range<usize> {
        self.head.min(self.anchor)..self.head.max(self.anchor)
    }

    fn jump(&mut self, pos: usize, extend: bool) {
        self.preferred_x = None;
        self.head = pos;
        if !extend {
            self.anchor = pos;
        }
    }

    fn replace(&mut self, text: &str) {
        self.insert(None, text, false, None);
    }

    fn insert(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        mark: bool,
        selected: Option<Range<usize>>,
    ) {
        // Some input methods send an empty preedit after a commit. It is
        // not a request to delete the next selection.
        if mark && text.is_empty() && self.marked.is_none() {
            return;
        }
        let target = range
            .map(|r| {
                if mark {
                    bytes(&self.text, r)
                } else {
                    self.native_range(r)
                }
            })
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection());
        let start = target.start;
        self.revision = self.revision.wrapping_add(1);
        self.preferred_x = None;
        if text.is_empty()
            && self.marked.as_ref() == Some(&target)
            && let Some((anchor, head, original)) = self.before_mark.take()
        {
            self.text.replace_range(target, &original);
            self.anchor = anchor;
            self.head = head;
            self.marked = None;
            self.normalize();
            return;
        }
        if mark && self.marked.as_ref() != Some(&target) {
            self.before_mark = Some((
                self.anchor,
                self.head,
                Zeroizing::new(self.text[target.clone()].to_owned()),
            ));
        } else if !mark {
            self.before_mark = None;
        }
        let mut clean = Zeroizing::new(String::new());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' if chars.peek() == Some(&'\n') => continue,
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                    clean.push(if self.multiline { '\n' } else { ' ' })
                }
                '\t' => clean.push(' '),
                c if !c.is_control() => clean.push(c),
                _ => {}
            }
        }
        self.text.replace_range(target, &clean);
        let end = start + clean.len();
        self.marked = (mark && start != end).then_some(start..end);
        self.jump(end, false);
        if mark && let Some(r) = selected {
            let r = bytes(&clean, r);
            self.anchor = start + r.start;
            self.head = start + r.end;
        }
        self.normalize();
    }

    fn step(&mut self, forward: bool, word: bool, extend: bool) {
        let r = self.selection();
        let pos = if !extend && !r.is_empty() {
            if forward { r.end } else { r.start }
        } else if forward && word {
            self.text
                .unicode_word_indices()
                .map(|(i, w)| i + w.len())
                .find(|i| *i > self.head)
                .unwrap_or(self.text.len())
        } else if word {
            self.text
                .unicode_word_indices()
                .rev()
                .find(|(i, _)| *i < self.head)
                .map_or(0, |(i, _)| i)
        } else if forward {
            self.text
                .grapheme_indices(true)
                .find(|(i, _)| *i > self.head)
                .map_or(self.text.len(), |(i, _)| i)
        } else {
            self.text
                .grapheme_indices(true)
                .rev()
                .find(|(i, _)| *i < self.head)
                .map_or(0, |(i, _)| i)
        };
        self.jump(pos, extend);
    }

    fn delete(&mut self, forward: bool, word: bool) {
        if self.selection().is_empty() {
            self.step(forward, word, true);
        }
        self.replace("");
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Field {
    Search,
    Panel(u64),
    Menu,
    Form {
        id: String,
        password: bool,
        multiline: bool,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    session: cast_protocol::SessionId,
    frame: FrameId,
    epoch: u64,
    field: Field,
}

fn target<'a>(s: &'a UiSnapshot, menu: Option<&'a floating::Menu>) -> Option<(Target, &'a str)> {
    if !s.visible || s.confirmation.is_some() {
        return None;
    }
    let view = s.active_view.as_ref()?;
    if script_editor::footer(view).is_some() {
        return None;
    }
    let frame = match view {
        ViewNode::List { frame_id, .. }
        | ViewNode::Grid { frame_id, .. }
        | ViewNode::Form { frame_id, .. }
        | ViewNode::Detail { frame_id, .. } => *frame_id,
    };
    let (field, text) = if let Some(ap) = &s.action_panel {
        if ap.recorder.is_some() {
            return None;
        }
        (Field::Panel(ap.revision), &ap.filter_query)
    } else if let Some(menu) = menu {
        (Field::Menu, &menu.query)
    } else {
        match view {
            ViewNode::List { query, .. } | ViewNode::Grid { query, .. } => (Field::Search, query),
            ViewNode::Form {
                fields,
                focused_index,
                ..
            } => {
                let f = fields.get(*focused_index)?;
                if !matches!(
                    f.kind,
                    FormFieldKind::Text | FormFieldKind::Password | FormFieldKind::TextArea
                ) {
                    return None;
                }
                (
                    Field::Form {
                        id: f.id.clone(),
                        password: matches!(f.kind, FormFieldKind::Password),
                        multiline: matches!(f.kind, FormFieldKind::TextArea),
                    },
                    &f.value,
                )
            }
            _ => return None,
        }
    };
    Some((
        Target {
            session: s.session_id?,
            frame,
            epoch: s.lock_epoch,
            field,
        },
        text,
    ))
}

#[derive(Default)]
pub(crate) struct Editor {
    target: Option<Target>,
    buffer: Buffer,
    committed: Zeroizing<String>,
    serial: u64,
    last_query_edit: u64,
    query_started: Option<Instant>,
    layout: Option<std::rc::Rc<Layout>>,
    dragging: bool,
    pub(crate) results: bool,
    pub(crate) search_requested: bool,
    scroll: Pixels,
    focused_field: Option<(FrameId, usize)>,
    suspended: Option<Suspended>,
}

struct Suspended {
    target: Target,
    text: Zeroizing<String>,
    anchor: usize,
    head: usize,
    results: bool,
}

impl Editor {
    pub(crate) fn acknowledges_search(&self, snapshot: &UiSnapshot) -> bool {
        snapshot.edit_ack == self.last_query_edit
            && target(snapshot, None).is_some_and(|(t, text)| {
                t.field == Field::Search
                    && Some(&t) == self.target.as_ref()
                    && text == *self.committed
            })
    }

    // Skip optimistic editor redraws: only measure a frame containing the
    // latest acknowledged search. A newer edit replaces an unpainted one.
    pub(crate) fn take_query_start(&mut self, ack: u64) -> Option<Instant> {
        if ack != self.last_query_edit {
            return None;
        }
        self.query_started.take()
    }

    pub(crate) fn request_search(&mut self) {
        self.results = false;
        self.search_requested = true;
    }

    pub(crate) fn navigate_results(&mut self) {
        self.search_requested = false;
    }

    pub(crate) fn search_text<'a>(&'a self, fallback: &'a str) -> &'a str {
        match self.target.as_ref().map(|t| &t.field) {
            Some(Field::Search | Field::Menu | Field::Panel(_)) => &self.buffer.text,
            _ => fallback,
        }
    }

    // The synthetic run has one entry per Unicode scalar. AccessKit offsets
    // are neither UTF-8 bytes nor the UTF-16 units of EntityInputHandler.
    pub(crate) fn select_search(
        &mut self,
        text: &str,
        run: gpui::accesskit::NodeId,
        selection: gpui::accesskit::TextSelection,
    ) -> bool {
        if !matches!(
            self.target.as_ref().map(|t| &t.field),
            Some(Field::Search | Field::Menu | Field::Panel(_))
        ) || text != self.buffer.text
            || selection.anchor.node != run
            || selection.focus.node != run
        {
            return false;
        }
        let offset = |i| {
            text.char_indices()
                .map(|(byte, _)| byte)
                .chain(std::iter::once(text.len()))
                .nth(i)
        };
        let (Some(anchor), Some(head)) = (
            offset(selection.anchor.character_index),
            offset(selection.focus.character_index),
        ) else {
            return false;
        };
        self.buffer.anchor = anchor;
        self.buffer.head = head;
        self.buffer.normalize();
        self.request_search();
        true
    }

    pub(crate) fn selection(&self, query: &str) -> (usize, usize) {
        if self.buffer.text.as_str() == query {
            (self.buffer.anchor, self.buffer.head)
        } else {
            (query.len(), query.len())
        }
    }

    // Routing is based on the latest published target, not the last paint.
    // Never route a key from a hidden or replaced session into another one.
    fn prepare_input(
        &mut self,
        mailbox: &UiMailbox,
        painted: &UiSnapshot,
        menu: Option<&floating::Menu>,
    ) -> Option<(UiSnapshot, u64, Option<u64>)> {
        let state = mailbox.latest.lock().expect("mailbox lock");
        let latest = &state.snapshot;
        if !state.purged
            && painted.visible
            && painted.session_id == latest.session_id
            && painted.lock_epoch == latest.lock_epoch
        {
            let input = target(latest, menu);
            let changed =
                input.as_ref().map(|(t, _)| t) != target(painted, menu).as_ref().map(|(t, _)| t);
            self.sync(input, latest.edit_ack);
            // Advance the painted identity too: a blink or selection redraw
            // must not rebind the editor to the previous frame.
            if changed && latest.visible {
                return Some((latest.clone(), state.confetti_seq, state.confetti_epoch));
            }
        } else {
            self.sync(None, painted.edit_ack);
        }
        None
    }

    fn sync(&mut self, input: Option<(Target, &str)>, ack: u64) {
        self.serial = self.serial.max(ack);
        let Some((target, text)) = input else {
            *self = Self {
                serial: self.serial,
                ..Self::default()
            };
            return;
        };
        let same_target = Some(&target) == self.target.as_ref();
        if same_target {
            // Keep the high-water mark even after a matching echo. A delayed
            // provider snapshot can arrive after the acknowledged edit.
            if self.last_query_edit > ack {
                return;
            }
            if *self.committed == text {
                return;
            }
        }
        let overlay = matches!(target.field, Field::Menu | Field::Panel(_));
        let mut suspended = self.suspended.take().filter(|s| {
            s.target.session == target.session
                && s.target.frame == target.frame
                && s.target.epoch == target.epoch
        });
        if overlay
            && let Some(old) = self.target.as_ref()
            && old.session == target.session
            && old.frame == target.frame
            && old.epoch == target.epoch
            && !matches!(old.field, Field::Panel(_) | Field::Menu)
            && self.buffer.marked.is_none()
            && !self.password()
        {
            suspended = Some(Suspended {
                target: old.clone(),
                text: self.committed.clone(),
                anchor: self.buffer.anchor,
                head: self.buffer.head,
                results: self.results,
            });
        }
        let multiline = matches!(
            target.field,
            Field::Form {
                multiline: true,
                ..
            }
        );
        *self = Self {
            target: Some(target),
            search_requested: same_target && self.search_requested,
            serial: self.serial,
            last_query_edit: ack,
            ..Self::default()
        };
        self.committed.push_str(text);
        self.buffer.multiline = multiline;
        self.buffer.text.push_str(text);
        self.buffer.jump(text.len(), false);
        if overlay {
            self.suspended = suspended;
        } else if let Some(saved) = suspended
            && self.target.as_ref() == Some(&saved.target)
            && *saved.text == text
        {
            self.buffer.anchor = saved.anchor;
            self.buffer.head = saved.head;
            self.results = saved.results;
        }
    }

    fn password(&self) -> bool {
        matches!(
            self.target.as_ref().map(|t| &t.field),
            Some(Field::Form { password: true, .. })
        )
    }
}

impl LauncherView {
    /// Register once on the launcher, including while focus is on a picker.
    /// The next Tab can move into an input before GPUI repaints the field.
    pub(crate) fn input_surface(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let view = cx.entity();
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let handle = view.read(cx).focus_handle.clone();
                window.handle_input(&handle, gpui::ElementInputHandler::new(bounds, view), cx);
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    pub(crate) fn prepare_dispatch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((snapshot, seq, epoch)) =
            self.editor
                .prepare_input(&self.mailbox, &self.snapshot, self.app_menu.as_ref())
        {
            self.apply_snapshot(snapshot, window, seq, epoch);
            cx.notify();
        }
    }

    pub(crate) fn sync_editor(&mut self) {
        self.mailbox.sync_form_input(&mut self.snapshot);
        self.editor.sync(
            target(&self.snapshot, self.app_menu.as_ref()),
            self.snapshot.edit_ack,
        );
        if let Some(ViewNode::Form {
            frame_id,
            focused_index,
            ..
        }) = &self.snapshot.active_view
            && self.editor.focused_field != Some((*frame_id, *focused_index))
        {
            self.form_scroll.scroll_to_item(*focused_index);
            self.editor.focused_field = Some((*frame_id, *focused_index));
        }
    }

    // Reject callbacks from a previous surface, including a composition
    // delivered between a focus change and the next native paint.
    pub(crate) fn current_input(&self) -> bool {
        let state = self.mailbox.latest.lock().expect("mailbox lock");
        !state.purged
            && self.editor.target.is_some()
            && target(&state.snapshot, self.app_menu.as_ref()).map(|(t, _)| t) == self.editor.target
    }

    fn edited(&mut self, typed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_cursor();
        let editor = &mut self.editor;
        editor.results = false;
        if let Some((_, index)) = editor.focused_field {
            self.form_scroll.scroll_to_item(index);
        }
        cx.notify();
        let Some(Target {
            session: session_id,
            frame: frame_id,
            field,
            ..
        }) = editor.target.clone()
        else {
            return;
        };
        let text = &editor.buffer.text;
        if editor.buffer.marked.is_none() && *editor.committed == *text {
            window.notify_text_selection_changed(&self.focus_handle);
            return;
        }
        // Wayland may ask for the candidate rect synchronously, before
        // repaint. Keep the last painted viewport; Row::x clamps stale indices.
        window.notify_text_input_changed(&self.focus_handle);
        if editor.buffer.marked.is_some() {
            return;
        }
        let expected = std::mem::replace(&mut editor.committed, Zeroizing::new(text.clone()));
        match field {
            Field::Menu => {
                if let Some(m) = &mut self.app_menu {
                    m.search(text.clone());
                }
            }
            Field::Form { id, .. } => self.mailbox.emit(UiIntent::FormEditField {
                session_id,
                frame_id,
                field_id: id,
                value: text.clone(),
            }),
            Field::Search | Field::Panel(_) => {
                editor.serial += 1;
                editor.last_query_edit = editor.serial;
                editor.query_started = (matches!(field, Field::Search)
                    && tracing::enabled!(target: "aerocast_latency", tracing::Level::TRACE))
                .then(Instant::now);
                self.mailbox.emit(UiIntent::ReplaceQuery {
                    session_id,
                    frame_id,
                    serial: editor.serial,
                    expected: expected.to_string(),
                    panel_revision: if let Field::Panel(r) = field {
                        Some(r)
                    } else {
                        None
                    },
                    query: text.clone(),
                    typed,
                });
            }
        }
    }

    pub(crate) fn editor_key(
        &mut self,
        event: &KeyDownEvent,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.current_input() {
            return false;
        }
        let m = event.keystroke.modifiers;
        let mac = cfg!(target_os = "macos");
        let primary = if mac { m.platform } else { m.control };
        let word = (m.alt || (!mac && m.control)) && event.keystroke.key.as_str() == key;
        let line = mac && m.platform;
        let grid = self.snapshot.action_panel.is_none()
            && self.app_menu.is_none()
            && matches!(self.snapshot.active_view, Some(ViewNode::Grid { .. }));
        let e = &mut self.editor;
        let b = &mut e.buffer;
        if b.marked.is_some() {
            // The input method owns navigation and candidate acceptance.
            return true;
        }
        if grid && matches!(key, "down" | "up" | "pageup" | "pagedown") {
            e.results = true;
            cx.notify();
            return false;
        }
        if matches!(key, "left" | "right")
            && !m.shift
            && !word
            && !line
            && ((grid && (e.results || b.text.is_empty()))
                || (b.text.is_empty()
                    && self.app_menu.is_none()
                    && self.snapshot.action_panel.is_none()
                    && matches!(
                        self.snapshot.active_view,
                        Some(ViewNode::List { settings: true, .. })
                    )))
        {
            return false;
        }
        let shortcut = primary && !m.alt && !m.shift;
        match key {
            "a" if shortcut => {
                b.anchor = 0;
                b.head = b.text.len();
            }
            "c" | "x" if shortcut => {
                if e.password() || e.buffer.selection().is_empty() {
                    return true;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(
                    e.buffer.text[e.buffer.selection()].to_owned(),
                ));
                if key == "x" {
                    e.buffer.replace("");
                }
            }
            "v" if shortcut => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    b.replace(&text);
                }
            }
            "home" | "end" | "left" | "right" if line || matches!(key, "home" | "end") => {
                let end = matches!(key, "end" | "right");
                let range = line_range(&b.text, b.head);
                b.jump(if end { range.end } else { range.start }, m.shift);
            }
            "left" | "right" => b.step(key == "right", word, m.shift),
            "up" | "down" if b.multiline => {
                let layout = e
                    .layout
                    .as_deref()
                    .filter(|l| l.revision == b.revision && !b.text.is_empty());
                b.vertical(
                    key == "down",
                    m.shift,
                    layout.map_or(&[], |l| l.spans.as_slice()),
                    layout,
                );
            }
            "backspace" | "delete" => {
                let forward = key == "delete";
                if line && b.selection().is_empty() {
                    let r = line_range(&b.text, b.head);
                    b.jump(if forward { r.end } else { r.start }, true);
                    b.replace("");
                } else {
                    b.delete(forward, word);
                }
            }
            "enter" if b.multiline && !m.platform && !m.control => b.replace("\n"),
            _ => return false,
        }
        cx.stop_propagation();
        self.edited(false, window, cx);
        true
    }
}

impl Buffer {
    fn vertical(
        &mut self,
        down: bool,
        extend: bool,
        spans: &[Range<usize>],
        layout: Option<&Layout>,
    ) {
        let row = spans
            .partition_point(|r| r.start <= self.head)
            .saturating_sub(1);
        let (r, next, soft_end) = if spans.is_empty() {
            // Between a mutation and its paint, old byte ranges are invalid.
            let r = line_range(&self.text, self.head);
            let dest = if down {
                (r.end + 1).min(self.text.len())
            } else {
                r.start.saturating_sub(1)
            };
            (r, line_range(&self.text, dest), false)
        } else {
            let target = if down { row + 1 } else { row.wrapping_sub(1) };
            let Some(next) = spans.get(target) else {
                return;
            };
            (
                spans[row].clone(),
                next.clone(),
                spans.get(target + 1).is_some_and(|r| r.start == next.end),
            )
        };
        // A mouse-down can reuse the last paint just as a form refreshes.
        // Do not slice the new text at obsolete UTF-8 boundaries.
        let (Some(prefix), Some(destination)) = (
            self.text.get(r.start..self.head),
            self.text.get(next.clone()),
        ) else {
            return;
        };
        let mut preferred_x = self.preferred_x;
        let pos = if let Some(layout) = layout
            && let Some(from) = layout.visual_row(&r)
            && let Some(to) = layout.visual_row(&next)
        {
            let x = *preferred_x.get_or_insert_with(|| from.x(self.head) - from.origin.x);
            let offset = to.line.closest_index_for_x(x);
            self.boundary_after((next.start + offset).min(next.end))
        } else {
            let col = prefix.graphemes(true).count();
            destination
                .grapheme_indices(true)
                .nth(col)
                .map_or(next.end, |(i, _)| next.start + i)
        };
        // A soft boundary belongs to the following row, unlike a newline.
        let pos = if soft_end && pos == next.end {
            destination
                .grapheme_indices(true)
                .next_back()
                .map_or(next.start, |(i, _)| next.start + i)
        } else {
            pos
        };
        self.jump(pos, extend);
        self.preferred_x = preferred_x;
    }
}

fn line_range(text: &str, pos: usize) -> Range<usize> {
    text[..pos].rfind('\n').map_or(0, |i| i + 1)
        ..text[pos..].find('\n').map_or(text.len(), |i| pos + i)
}

impl EntityInputHandler for LauncherView {
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        let state = self.mailbox.latest.lock().expect("mailbox lock");
        !state.purged
            && state.snapshot.session_id == self.snapshot.session_id
            && state.snapshot.lock_epoch == self.snapshot.lock_epoch
            && target(&state.snapshot, self.app_menu.as_ref()).is_some()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if !self.current_input() || self.editor.password() {
            return None;
        }
        let s = &self.editor.buffer.text;
        let r = bytes(s, range);
        *adjusted = Some(units(s, r.clone()));
        Some(s[r].to_owned())
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.current_input()
            .then(|| self.editor.buffer.text.encode_utf16().count())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let b = &self.editor.buffer;
        self.current_input().then(|| UTF16Selection {
            range: units(&b.text, b.selection()),
            reversed: b.head < b.anchor,
        })
    }
    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.current_input() {
            return;
        }
        let b = &mut self.editor.buffer;
        let r = b.native_range(range);
        b.preferred_x = None;
        b.anchor = r.start;
        b.head = r.end;
        self.reset_cursor();
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if !self.current_input() {
            return None;
        }
        let b = &self.editor.buffer;
        b.marked.clone().map(|r| units(&b.text, r))
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_input() && self.editor.buffer.marked.take().is_some() {
            self.editor.buffer.before_mark = None;
            self.editor.buffer.normalize();
            self.edited(false, window, cx);
        }
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_none() && self.editor.buffer.marked.is_none() {
            self.prepare_dispatch(window, cx);
        }
        if !self.current_input() {
            return;
        }
        let typed = range.is_none() && self.editor.buffer.marked.is_none();
        self.editor.buffer.insert(range, text, false, None);
        self.edited(typed, window, cx);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if range.is_none() && self.editor.buffer.marked.is_none() {
            self.prepare_dispatch(window, cx);
        }
        if !self.current_input() {
            return;
        }
        self.editor.buffer.insert(range, text, true, selected);
        self.edited(false, window, cx);
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.buffer.marked.is_none() {
            self.prepare_dispatch(window, cx);
        }
        if self.current_input()
            && let Some(text) = item.text()
        {
            self.editor.buffer.replace(&text);
            self.edited(false, window, cx);
        }
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if !self.current_input() {
            return None;
        }
        let layout = self.editor.layout.as_ref()?;
        let r = bytes(&self.editor.buffer.text, range);
        let row = layout
            .rows
            .iter()
            .rev()
            .find(|row| row.range.start <= r.start)?;
        Some(row.bounds(r, layout.bounds))
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        if !self.current_input() {
            return None;
        }
        let s = &self.editor.buffer.text;
        let index = self.editor.layout.as_ref()?.hit(point, s);
        Some(s[..index].encode_utf16().count())
    }
}

struct Layout {
    bounds: Bounds<Pixels>,
    revision: u64,
    spans: Vec<Range<usize>>,
    adjacent: Vec<Row>,
    rows: Vec<Row>,
}

struct Row {
    range: Range<usize>,
    line: ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    // Byte offsets in the original string, one per password bullet.
    mask: Option<Vec<usize>>,
}

impl Row {
    fn x(&self, i: usize) -> Pixels {
        let i = i.clamp(self.range.start, self.range.end);
        let offset = self.mask.as_ref().map_or(i - self.range.start, |stops| {
            stops.partition_point(|pos| *pos < i) * '•'.len_utf8()
        });
        self.origin.x + self.line.x_for_index(offset)
    }
    fn bounds(&self, r: Range<usize>, viewport: Bounds<Pixels>) -> Bounds<Pixels> {
        let x = self.x(r.start).max(viewport.left()).min(viewport.right());
        let end = self.x(r.end).min(viewport.right());
        Bounds::new(
            point(x, self.origin.y),
            size((end - x).max(px(1.)), self.height),
        )
    }
}

impl Layout {
    fn visual_row(&self, span: &Range<usize>) -> Option<&Row> {
        self.rows
            .iter()
            .chain(&self.adjacent)
            .find(|r| &r.range == span)
    }

    fn hit(&self, p: Point<Pixels>, text: &str) -> usize {
        let Some(row) = self
            .rows
            .iter()
            .rev()
            .find(|row| p.y >= row.origin.y)
            .or(self.rows.first())
        else {
            return 0;
        };
        let offset = row.line.closest_index_for_x(p.x - row.origin.x);
        let i = if let Some(stops) = &row.mask {
            stops
                .get(offset / '•'.len_utf8())
                .copied()
                .unwrap_or(row.range.end)
        } else {
            (row.range.start + offset).min(row.range.end)
        };
        text.grapheme_indices(true)
            .find(|(j, _)| *j >= i)
            .map_or(text.len(), |(j, _)| j)
    }
}

fn scroll_x(width: Pixels, caret: Pixels, content: Pixels, previous: Pixels) -> Pixels {
    let visible = (width - px(3.)).max(px(0.));
    previous
        .min(caret)
        .min((content - visible).max(px(0.)))
        .max(caret - visible)
}

/// Prefer whole addresses/words. Split a token only if it exceeds an entire
/// row, at the last measured grapheme boundary that fits.
fn ranges(
    text: &str,
    addresses: bool,
    width: Pixels,
    measure: impl Fn(&str) -> Pixels,
) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        let mut next = start;
        for token in line.split_inclusive(|c: char| {
            if addresses {
                c == ','
            } else {
                c.is_whitespace()
            }
        }) {
            let token_end = next + token.len();
            if next > start && measure(&text[start..token_end]) > width {
                rows.push(start..next);
                start = next;
            }
            if start == next && measure(token) > width {
                let mut ends: Vec<_> = token
                    .grapheme_indices(true)
                    .map(|(i, g)| next + i + g.len())
                    .collect();
                let mut remaining = ends.as_mut_slice();
                while !remaining.is_empty() {
                    // Bound the amount of text shaped per probe for large pastes.
                    let mut n = 16.min(remaining.len());
                    while n < remaining.len() && measure(&text[start..remaining[n - 1]]) <= width {
                        n = (n * 2).min(remaining.len());
                    }
                    let fit = remaining[..n]
                        .partition_point(|end| measure(&text[start..*end]) <= width)
                        .max(1);
                    if fit == remaining.len() {
                        break;
                    }
                    let split = remaining[fit - 1];
                    rows.push(start..split);
                    start = split;
                    remaining = &mut remaining[fit..];
                }
            }
            next = token_end;
        }
        rows.push(start..end);
        start = end + 1;
    }
    rows
}

// Let the form grow with its content up to a bounded viewport. Measurement
// and paint use the same font, available width, and break algorithm.
struct WrappedHeight {
    text: String,
    addresses: bool,
    line_height: f32,
}

impl gpui::Element for WrappedHeight {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<gpui::ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.).into();
        let text = std::mem::take(&mut self.text);
        let addresses = self.addresses;
        let font = window.text_style();
        let font_size = font.font_size.to_pixels(window.rem_size());
        let height = px(self.line_height).max(font_size * 1.25);
        let id = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.unwrap_or_else(|| match available.width {
                gpui::AvailableSpace::Definite(width) => width,
                _ => px(0.),
            });
            let min = if addresses { 1 } else { 2 };
            let count = if width <= px(3.) {
                min
            } else {
                ranges(&text, addresses, width - px(3.), |s| {
                    let run = gpui::TextRun {
                        len: s.len(),
                        font: font.font(),
                        color: font.color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    window
                        .text_system()
                        .shape_line(s.to_owned().into(), font_size, &[run], None)
                        .width
                })
                .len()
                .clamp(min, 6)
            };
            size(width, height * count as f32)
        });
        (id, ())
    }
    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

impl LauncherView {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn input_line(
        &self,
        cx: &mut Context<Self>,
        field: Option<(usize, &cast_protocol::FormField)>,
        value: &str,
        placeholder: &str,
        focused: bool,
        fg: gpui::Rgba,
        muted: gpui::Rgba,
        accent: u32,
        height: f32,
    ) -> gpui::Div {
        let password = field.is_some_and(|(_, f)| matches!(f.kind, FormFieldKind::Password));
        let addresses = field.is_some_and(|(_, f)| f.id == "attendees");
        let multiline = field.is_some_and(|(_, f)| matches!(f.kind, FormFieldKind::TextArea));
        let active = focused
            && self.editor.target.is_some()
            && (field.is_none()
                || matches!(
                    self.editor.target.as_ref().map(|t| &t.field),
                    Some(Field::Form { .. })
                ));
        let b = &self.editor.buffer;
        let s = if active { b.text.as_str() } else { value };
        let length = s.len();
        let mask = password.then(|| s.grapheme_indices(true).map(|(i, _)| i).collect::<Vec<_>>());
        let empty = s.is_empty();
        let display = if empty {
            placeholder.to_owned()
        } else if let Some(stops) = &mask {
            "•".repeat(stops.len())
        } else {
            s.to_owned()
        };
        let index = field.map(|(i, _)| i);
        let head = if active { b.head } else { 0 };
        let revision = b.revision;
        let selected = b.selection();
        let marked = b.marked.clone();
        let cursor = active && self.cursor_visible && !self.editor.results;
        let previous = self.editor.scroll;
        let view = cx.entity();
        let layout = std::rc::Rc::new(std::cell::RefCell::new(None::<std::rc::Rc<Layout>>));
        let cached = layout.clone();
        let line_height = height + 4.;
        let wrap = multiline || addresses;
        let measured = wrap.then(|| WrappedHeight {
            text: display.clone(),
            addresses,
            line_height,
        });
        let canvas = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let style = window.text_style();
                let font_size = style.font_size.to_pixels(window.rem_size());
                let shape = |text: &str| {
                    let run = gpui::TextRun {
                        len: text.len(),
                        font: style.font(),
                        color: if empty { muted } else { fg }.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    window
                        .text_system()
                        .shape_line(text.to_owned().into(), font_size, &[run], None)
                };
                let width = bounds.size.width;
                let line_height = if wrap {
                    line_height.max(f32::from(font_size) * 1.25)
                } else {
                    line_height
                };
                let rows = ((f32::from(bounds.size.height) / line_height).round() as usize).max(1);
                let spans = if wrap {
                    ranges(&display, addresses, width - px(3.), |t| shape(t).width)
                } else {
                    std::iter::once(0..display.len()).collect()
                };
                let current = spans.partition_point(|r| r.start <= head).saturating_sub(1);
                let first = (current + 1).saturating_sub(rows);
                let mut scroll = px(0.);
                let mut visible = Vec::new();
                // Measure a neighbor on either side so crossing the viewport
                // edge uses the same glyph positions as movement within it.
                let mut adjacent = Vec::new();
                let begin = first.saturating_sub(1);
                for (i, span) in spans
                    .iter()
                    .cloned()
                    .enumerate()
                    .take(first + rows + 1)
                    .skip(begin)
                {
                    let line = shape(&display[span.clone()]);
                    let range = if empty {
                        0..0
                    } else if mask.is_some() {
                        0..length
                    } else {
                        span
                    };
                    let mut row = Row {
                        line,
                        range,
                        mask: mask.clone(),
                        height: px(line_height),
                        origin: point(
                            bounds.left(),
                            bounds.top() + px(line_height * (i as f32 - first as f32)),
                        ),
                    };
                    if i == current && active {
                        scroll =
                            scroll_x(width, row.x(head) - bounds.left(), row.line.width, previous);
                        row.origin.x -= scroll;
                    }
                    if i < first || i >= first + rows {
                        adjacent.push(row);
                    } else {
                        visible.push(row);
                    }
                }
                let layout = std::rc::Rc::new(Layout {
                    bounds,
                    revision,
                    spans,
                    adjacent,
                    rows: visible,
                });
                *cached.borrow_mut() = Some(layout.clone());
                if active {
                    view.update(cx, |v, _| {
                        v.editor.layout = Some(layout.clone());
                        v.editor.scroll = scroll;
                    });
                }
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    for (i, row) in layout.rows.iter().enumerate() {
                        let overlaps =
                            |r: &Range<usize>| r.start < row.range.end && r.end > row.range.start;
                        if active && !selected.is_empty() && overlaps(&selected) {
                            window.paint_quad(gpui::fill(
                                row.bounds(selected.clone(), bounds),
                                rgba((accent << 8) | 0x55),
                            ));
                        }
                        let _ = row.line.paint(
                            row.origin,
                            row.height,
                            gpui::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                        if active
                            && let Some(r) = &marked
                            && overlaps(r)
                        {
                            let mut rect = row.bounds(r.clone(), bounds);
                            rect.origin.y += rect.size.height - px(2.);
                            rect.size.height = px(1.);
                            window.paint_quad(gpui::fill(rect, rgb(accent)));
                        }
                        if cursor && i + first == current {
                            window.paint_quad(gpui::fill(
                                Bounds::new(
                                    point(row.x(head), row.origin.y + px(2.)),
                                    size(px(1.5), px(height)),
                                ),
                                rgb(accent),
                            ));
                        }
                    }
                });
            },
        )
        .w_full()
        .when(wrap, |c| c.absolute().inset_0().h_full())
        .when(!wrap, |c| c.h(px(line_height)));
        div()
            .relative()
            .when_some(measured, |d, m| d.child(m))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .cursor_text()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |v, ev: &gpui::MouseDownEvent, w, cx| {
                    if let Some(index) = index
                        && let (Some(session_id), Some(frame_id)) =
                            (v.snapshot.session_id, v.active_frame_id())
                    {
                        v.mailbox.emit(UiIntent::FormFocusField {
                            session_id,
                            frame_id,
                            index,
                        });
                        cx.stop_propagation();
                    }
                    v.sync_editor();
                    if !v.current_input() {
                        return;
                    }
                    let e = &mut v.editor;
                    let b = &mut e.buffer;
                    if let Some(layout) = layout.borrow().as_ref() {
                        let pos = layout.hit(ev.position, &b.text);
                        b.jump(pos, ev.modifiers.shift);
                        if ev.click_count >= 3 {
                            b.anchor = 0;
                            b.head = b.text.len();
                        } else if ev.click_count == 2
                            && let Some((i, word)) = b
                                .text
                                .unicode_word_indices()
                                .find(|(i, s)| *i <= pos && pos <= *i + s.len())
                        {
                            b.anchor = i;
                            b.head = i + word.len();
                        }
                        e.layout = Some(layout.clone());
                        e.dragging = true;
                        e.results = false;
                        v.reset_cursor();
                        w.notify_text_selection_changed(&v.focus_handle);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|v, ev: &gpui::MouseMoveEvent, w, cx| {
                if v.editor.dragging
                    && ev.dragging()
                    && let Some(layout) = &v.editor.layout
                {
                    let b = &mut v.editor.buffer;
                    b.jump(layout.hit(ev.position, &b.text), true);
                    w.notify_text_selection_changed(&v.focus_handle);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|v, _, _, _| v.editor.dragging = false),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|v, _, _, _| v.editor.dragging = false),
            )
            .child(canvas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessibility_selection_edits_the_requested_unicode_range() {
        use gpui::accesskit::{NodeId, TextPosition, TextSelection};
        let run = NodeId(42);
        let pos = |character_index| TextPosition {
            node: run,
            character_index,
        };
        let text = "é🦀文z";
        let mut editor = Editor::default();
        editor.sync(
            Some((
                Target {
                    session: cast_protocol::SessionId(1),
                    frame: FrameId(2),
                    epoch: 1,
                    field: Field::Search,
                },
                text,
            )),
            0,
        );
        let range = TextSelection {
            anchor: pos(3),
            focus: pos(1),
        };
        assert!(editor.select_search(text, run, range));
        assert_eq!(editor.selection(text), (9, 2));
        assert!(!editor.select_search("stale", run, range));
        assert!(!editor.select_search(text, NodeId(99), range));
        assert!(!editor.select_search(
            text,
            run,
            TextSelection {
                anchor: pos(5),
                focus: pos(0)
            }
        ));
        editor.buffer.replace("x");
        assert_eq!(editor.buffer.text, "éxz");
        assert!(editor.select_search(
            "éxz",
            run,
            TextSelection {
                anchor: pos(3),
                focus: pos(3)
            }
        ));
        editor.buffer.replace("!");
        assert_eq!(editor.buffer.text, "éxz!");
    }

    #[test]
    fn accessibility_search_focus_survives_typing_and_echo_until_navigation_or_target_change() {
        let root = Target {
            session: cast_protocol::SessionId(1),
            frame: FrameId(2),
            epoch: 1,
            field: Field::Search,
        };
        for field in [Field::Search, Field::Menu, Field::Panel(4)] {
            let target = Target {
                field,
                ..root.clone()
            };
            let mut e = Editor::default();
            e.sync(Some((target.clone(), "a")), 0);
            e.results = true;
            e.request_search();
            assert!(!e.results);
            e.buffer.replace("b");
            e.sync(Some((target.clone(), "ab")), 1);
            assert!(e.search_requested);
            e.sync(Some((target.clone(), "ab")), 1);
            assert!(e.search_requested);
            e.navigate_results();
            assert!(!e.search_requested);
            e.request_search();
            e.sync(
                Some((
                    Target {
                        frame: FrameId(3),
                        ..target
                    },
                    "ab",
                )),
                1,
            );
            assert!(!e.search_requested);
        }
    }

    #[test]
    fn committed_joiner_and_native_replacement_respect_graphemes() {
        let mut b = Buffer::default();
        b.replace("👩👩");
        b.step(false, false, false);
        b.replace("\u{200d}");
        b.delete(false, false);
        assert_eq!(b.text, "");
        b.replace("e\u{301}x");
        b.insert(Some(1..2), "é", false, None);
        assert_eq!(b.text, "éx");
    }

    #[test]
    fn panel_roundtrip_restores_only_the_same_underlying_selection() {
        let root = Target {
            session: cast_protocol::SessionId(1),
            frame: FrameId(2),
            epoch: 1,
            field: Field::Search,
        };
        for (field, epoch, value, expected) in [
            (Field::Menu, 1, "ab", "axb"),
            (Field::Panel(1), 1, "ab", "axb"),
            (Field::Panel(1), 2, "ab", "abx"),
            (Field::Menu, 1, "cd", "cdx"),
        ] {
            let mut e = Editor::default();
            e.sync(Some((root.clone(), "ab")), 0);
            e.buffer.step(false, false, false);
            e.sync(
                Some((
                    Target {
                        field,
                        ..root.clone()
                    },
                    "",
                )),
                0,
            );
            e.sync(
                Some((
                    Target {
                        epoch,
                        ..root.clone()
                    },
                    value,
                )),
                0,
            );
            e.buffer.replace("x");
            assert_eq!(e.buffer.text, expected);
        }
    }

    #[test]
    fn native_dispatch_uses_latest_field_or_search_before_repaint() {
        use cast_protocol::{FormField, SessionId, ViewGen};
        let mut painted = UiSnapshot::hidden(1);
        painted.visible = true;
        painted.session_id = Some(SessionId(1));
        let field = |id: &str, kind| FormField {
            id: id.into(),
            kind,
            label: String::new(),
            placeholder: String::new(),
            value: String::new(),
            required: false,
        };
        painted.active_view = Some(ViewNode::Form {
            frame_id: FrameId(1),
            view_gen: ViewGen(1),
            title: String::new(),
            submit_label: String::new(),
            fields: vec![
                field("date", FormFieldKind::DatePicker),
                field("name", FormFieldKind::Text),
            ],
            focused_index: 0,
            validation_errors: Default::default(),
        });
        let mailbox = UiMailbox::new(painted.clone(), |_| {});
        let mut e = Editor::default();
        assert!(e.prepare_input(&mailbox, &painted, None).is_none());
        assert!(e.target.is_none());
        mailbox.emit(UiIntent::FormMoveFocus {
            session_id: SessionId(1),
            frame_id: FrameId(1),
            delta: 1,
        });
        painted = e.prepare_input(&mailbox, &painted, None).unwrap().0;
        assert!(
            matches!(e.target.as_ref().map(|t| &t.field), Some(Field::Form {id,..}) if id=="name")
        );
        let mut next = painted.clone();
        next.active_view = Some(ViewNode::List {
            frame_id: FrameId(2),
            view_gen: ViewGen(2),
            query: "ab".into(),
            search_placeholder: String::new(),
            settings: false,
            sections: vec![],
            selected_index: None,
            is_loading: false,
            empty_state: None,
            filter: None,
            checklist: None,
            detail_pane: None,
        });
        mailbox.publish(BrainToUi::Snapshot(next));
        painted = e.prepare_input(&mailbox, &painted, None).unwrap().0;
        assert!(matches!(
            painted.active_view,
            Some(ViewNode::List {
                frame_id: FrameId(2),
                ..
            })
        ));
        e.buffer.replace("x");
        assert_eq!(e.buffer.text, "abx");
        e.last_query_edit = 1;
        e.committed.push('x');
        e.query_started = Some(Instant::now());
        assert!(!e.acknowledges_search(&painted));
        assert!(e.take_query_start(painted.edit_ack).is_none());
        painted.edit_ack = 1;
        assert!(!e.acknowledges_search(&painted));
        if let Some(ViewNode::List { query, .. }) = &mut painted.active_view {
            query.push('x');
        }
        assert!(e.acknowledges_search(&painted));
        painted.session_id = Some(SessionId(2));
        assert!(!e.acknowledges_search(&painted));
        assert!(e.prepare_input(&mailbox, &painted, None).is_none());
        assert!(e.target.is_none());
        assert!(e.take_query_start(painted.edit_ack).is_none());
    }

    #[test]
    fn spacious_attendees_wrap_each_oversized_address_before_clipping() {
        let text = "averylongaddressfromdesign@ourcompany.example, reviewer@example.org";
        let measure = |s: &str| px(s.len() as f32 * 19. * 0.52);
        let spans = ranges(text, true, px(357.), measure);
        assert!(spans.iter().all(|r| measure(&text[r.clone()]) <= px(357.)));
        assert_eq!(
            spans.into_iter().map(|r| &text[r]).collect::<String>(),
            text
        );
    }

    #[test]
    fn arrows_move_between_measured_note_rows_and_extend_selection() {
        let mut b = Buffer::default();
        b.multiline = true;
        b.replace("one two\n文abcde");
        let rows = ranges(&b.text, false, px(4.), |s| {
            px(s.graphemes(true).count() as f32)
        });
        b.jump(2, false);
        b.vertical(true, false, &rows, None);
        assert_eq!(b.head, 6);
        b.vertical(true, true, &rows, None);
        assert_eq!(&b.text[b.selection()], "o\n文a");
        b.vertical(false, true, &rows, None);
        assert_eq!(b.selection(), 6..6);
        b.vertical(false, false, &rows, None);
        assert_eq!(b.head, 2);
    }

    #[test]
    fn notes_soft_wrap_at_measured_words_and_graphemes() {
        let text = "one two\n👩🏽‍💻abcd";
        let rows = ranges(text, false, px(5.), |s| {
            px(s.graphemes(true)
                .map(|g| if g.is_ascii() { 1. } else { 3. })
                .sum())
        });
        let lines: Vec<_> = rows.into_iter().map(|r| &text[r]).collect();
        assert_eq!(lines, ["one ", "two", "👩🏽‍💻ab", "cd"]);
    }

    #[test]
    fn correction_and_reverse_selection_before_echo() {
        let mut b = Buffer::default();
        b.replace("ab");
        b.step(false, false, false);
        b.replace("x");
        assert_eq!(b.text, "axb");
        b.step(false, false, true);
        b.step(false, false, true);
        b.replace("文");
        assert_eq!(b.text, "文b");
    }

    #[test]
    fn forward_and_backward_delete_whole_graphemes() {
        let mut b = Buffer::default();
        b.replace("e\u{301}👩🏽‍💻!");
        b.step(false, false, false);
        b.delete(false, false);
        assert_eq!(b.text, "e\u{301}!");
        b.delete(true, false);
        assert_eq!(b.text, "e\u{301}");
    }

    #[test]
    fn word_motion_and_paste_preserve_suffix() {
        let mut b = Buffer::default();
        b.replace("one two");
        b.step(false, true, false);
        b.replace("a\nb ");
        assert_eq!(b.text, "one a b two");
    }

    #[test]
    fn word_delete_removes_trailing_punctuation_then_word() {
        let mut b = Buffer::default();
        b.replace("hello world   ");
        b.delete(false, true);
        assert_eq!(b.text, "hello ");
        b.delete(false, true);
        assert_eq!(b.text, "");
    }

    #[test]
    fn cancelled_composition_restores_selected_text_and_direction() {
        let mut b = Buffer::default();
        b.replace("a😀b");
        b.jump(5, false);
        b.jump(1, true);
        b.insert(None, "か", true, None);
        b.insert(None, "かな", true, None);
        b.insert(Some(1..3), "", false, None);
        assert_eq!(b.text, "a😀b");
        assert_eq!((b.anchor, b.head), (5, 1));
    }

    #[test]
    fn ime_replaces_marked_utf16_range_and_commits_once() {
        let mut b = Buffer::default();
        b.replace("😀ab");
        b.insert(Some(2..3), "に", true, Some(0..1));
        assert_eq!(b.text, "😀にb");
        assert_eq!(units(&b.text, b.selection()), 2..3);
        b.insert(None, "日本", true, Some(2..2));
        assert_eq!(b.text, "😀日本b");
        b.replace("日");
        assert_eq!(b.text, "😀日b");
        assert_eq!(b.marked, None);
        assert_eq!(bytes(&b.text, 1..usize::MAX), 0..b.text.len());
    }

    #[test]
    fn coalesced_snapshots_do_not_clobber_input_or_pin_rejected_text() {
        let mut e = Editor::default();
        let t = Target {
            session: cast_protocol::SessionId(1),
            frame: FrameId(2),
            epoch: 1,
            field: Field::Search,
        };
        e.sync(Some((t.clone(), "ab")), 0);
        e.buffer.step(false, false, false);
        e.buffer.replace("x");
        e.last_query_edit = 2;
        e.committed = Zeroizing::new("axb".into());
        e.sync(Some((t.clone(), "a")), 1);
        assert_eq!(e.buffer.text, "axb");
        e.sync(Some((t.clone(), "axb")), 2);
        assert_eq!(e.buffer.head, 2);
        e.sync(Some((t.clone(), "stale")), 1);
        assert_eq!(e.buffer.text, "axb");
        e.last_query_edit = 3;
        e.sync(Some((t.clone(), "authoritative")), 3);
        assert_eq!(e.buffer.text, "authoritative");
        e.buffer.insert(None, "か", true, None);
        e.sync(Some((Target { epoch: 2, ..t }, "")), 3);
        assert!(e.buffer.marked.is_none() && e.buffer.text.is_empty());
    }

    #[test]
    fn bounded_long_url_and_addresses_follow_caret() {
        for pos in [0., 10., 198., 5000.] {
            let x = px(pos) - scroll_x(px(200.), px(pos), px(5000.), px(0.));
            assert!(x >= px(0.) && x <= px(197.));
        }
        assert_eq!(
            scroll_x(px(200.), px(4900.), px(5000.), px(4803.)),
            px(4803.)
        );
        assert_eq!(scroll_x(px(200.), px(0.), px(5000.), px(4803.)), px(0.));
        let text = "a@example.com, other@example.com";
        let rows = ranges(text, true, px(20.), |s| px(s.len() as f32));
        assert_eq!(rows, [0..14, 14..text.len()]);
        assert_eq!(
            ranges("abc\n\n文", false, px(50.), |_| px(0.)),
            [0..3, 4..4, 5..8]
        );
    }
}
