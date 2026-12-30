use cast_protocol::UiSnapshot;
use gpui::{Div, div, prelude::*, px};

pub(super) const CONTROL: f32 = 36.;
pub(super) const INSET: f32 = 7.;
pub(super) const HEIGHT: f32 = CONTROL + 2. * INSET;

fn visible(snapshot: &UiSnapshot) -> bool {
    snapshot.session_id.is_some() && snapshot.active_view.is_some()
}

// Reserve space in normal flow. The absolute controls and modal dismissal
// layer still use the full window; scroll handles see only the content box.
pub(super) fn root(snapshot: &UiSnapshot) -> Div {
    div().when(visible(snapshot), |d| d.pb(px(HEIGHT)))
}

pub(super) fn compact_height(snapshot: &UiSnapshot, size: f32, rows: usize, row_height: f32) -> f32 {
    let search = 2. * size + 2. * 14. + 1.;
    let results = if rows == 0 {
        0.
    } else {
        2. * 8. + rows as f32 * row_height
    };
    let footer = if visible(snapshot) { HEIGHT } else { 0. };
    search + results + footer + 2. // window borders
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;
    use cast_protocol::{FrameId, ListSection, SessionId, ViewGen, ViewNode};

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
