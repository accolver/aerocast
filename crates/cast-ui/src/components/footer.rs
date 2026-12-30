use cast_protocol::UiSnapshot;
use gpui::{Div, Pixels, ScrollHandle, div, prelude::*, px};
use std::{cell::Cell, rc::Rc};

pub(crate) const CONTROL: f32 = 36.;
pub(crate) const INSET: f32 = 7.;
pub(crate) const HEIGHT: f32 = CONTROL + 2. * INSET;

fn visible(snapshot: &UiSnapshot) -> bool {
    snapshot.session_id.is_some() && snapshot.active_view.is_some()
}

// Reserve space in normal flow. The absolute controls and modal dismissal
// layer still use the full window; scroll handles see only the content box.
pub(crate) fn root(snapshot: &UiSnapshot) -> Div {
    div().when(visible(snapshot), |d| d.pb(px(HEIGHT)))
}

pub(crate) fn compact_height(snapshot: &UiSnapshot, size: f32, rows: usize, row_height: f32) -> f32 {
    let search = 2. * size + 2. * 14. + 1.;
    let results = if rows == 0 {
        0.
    } else {
        2. * 8. + rows as f32 * row_height
    };
    let footer = if visible(snapshot) { HEIGHT } else { 0. };
    search + results + footer + 2. // window borders
}

#[derive(Clone, Copy, PartialEq)]
struct FieldLayout {
    top: Pixels,
    bottom: Pixels,
    height: Pixels,
}

impl FieldLayout {
    fn reveal_end(self, previous: Option<Self>, offset: Pixels) -> Option<Pixels> {
        if previous == Some(self) || self.height <= px(0.) {
            return None;
        }
        // For a field taller than the viewport, prefer the editing end.
        let bottom = self.height - self.bottom;
        let target = offset.max(-self.top).min(bottom);
        (target != offset).then_some(target)
    }
}

#[derive(Default)]
pub(crate) struct FieldFollower(Rc<Cell<Option<FieldLayout>>>);

impl FieldFollower {
    pub fn reset(&self) {
        self.0.set(None);
    }

    // Measure actual wraps instead of retaining field values or estimating
    // a line count. Handle bounds exclude the wheel offset, so blinks and
    // manual scrolling alone never trigger a correction.
    pub fn watch(&self, handle: &ScrollHandle, index: usize, multiline: bool) -> Div {
        let previous = self.0.clone();
        let handle = handle.clone();
        div().on_children_prepainted(move |_, window, _| {
            let Some(field) = handle.bounds_for_item(index) else {
                return;
            };
            let viewport = handle.bounds();
            let layout = FieldLayout {
                top: field.top() - viewport.top(),
                bottom: field.bottom() - viewport.top(),
                height: viewport.size.height,
            };
            let last = previous.replace(Some(layout));
            // Keep GPUI's top alignment for oversized pickers.
            if !multiline && field.size.height > layout.height {
                return;
            }
            let mut offset = handle.offset();
            if let Some(y) = layout.reveal_end(last, offset.y) {
                offset.y = y;
                handle.set_offset(offset);
                window.request_animation_frame();
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use cast_protocol::{FrameId, ListSection, SessionId, ViewGen, ViewNode};

    #[test]
    fn footer_follows_wrapped_field_end_without_recapturing_manual_scroll() {
        let notes = FieldLayout { top: px(300.), bottom: px(400.), height: px(300.) };
        let wrapped = FieldLayout { bottom: px(420.), ..notes };
        assert_eq!(wrapped.reveal_end(Some(notes), px(-100.)), Some(px(-120.)));
        assert_eq!(wrapped.reveal_end(Some(notes), px(-120.)), None);
        assert_eq!(wrapped.reveal_end(Some(wrapped), px(-80.)), None);
    }

    #[test]
    fn footer_follows_oversized_notes_and_viewport_shrinks() {
        let notes = FieldLayout { top: px(50.), bottom: px(500.), height: px(300.) };
        assert_eq!(notes.reveal_end(None, px(-50.)), Some(px(-200.)));
        let smaller = FieldLayout { height: px(240.), ..notes };
        assert_eq!(smaller.reveal_end(Some(notes), px(-200.)), Some(px(-260.)));
    }

    fn launcher() -> UiSnapshot {
        let mut snapshot = UiSnapshot::hidden(1);
        snapshot.visible = true;
        snapshot.session_id = Some(SessionId(7));
        snapshot.breadcrumbs = vec!["core.root".into()];
        snapshot.active_view = Some(ViewNode::List {
            settings: false,
            frame_id: FrameId(4),
            view_gen: ViewGen(8),
            search_placeholder: String::new(),
            query: String::new(),
            is_loading: false,
            sections: vec![],
            selected_index: None,
            detail_pane: None,
            empty_state: None,
            filter: None,
            checklist: None,
        });
        snapshot
    }

    #[test]
    fn footer_reserves_controls_and_insets_only_for_active_frames() {
        let mut snapshot = launcher();
        assert_eq!(root(&snapshot).style().padding.bottom, Some(px(50.).into()));
        snapshot.active_view = Some(ViewNode::Form {
            frame_id: FrameId(1 << 63),
            view_gen: ViewGen(1),
            fields: vec![],
            title: String::new(),
            submit_label: String::new(),
            focused_index: 0,
            validation_errors: Default::default(),
        });
        assert_eq!(root(&snapshot).style().padding.bottom, Some(px(50.).into()));
        snapshot.session_id = None;
        assert!(root(&snapshot).style().padding.bottom.is_none());
        snapshot.session_id = Some(SessionId(1));
        snapshot.active_view = None;
        assert!(root(&snapshot).style().padding.bottom.is_none());
    }

    #[test]
    fn compact_idle_fits_search_and_footer_without_phantom_rows() {
        let mut theme = Theme::resolve("dark", None);
        theme.compact = true;
        let mut snapshot = launcher();
        let idle = theme.overlay_size(&snapshot, false).height;
        assert!(idle >= px(100.) && idle <= px(124.), "{idle:?}");
        if let Some(ViewNode::List { sections, .. }) = &mut snapshot.active_view {
            sections.push(ListSection {
                title: Some("Empty".into()),
                items: vec![],
            });
        }
        assert_eq!(theme.overlay_size(&snapshot, false).height, idle);
        assert!(theme.overlay_size(&snapshot, true).height > idle);
    }
}
