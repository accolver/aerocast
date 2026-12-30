use cast_protocol::ListSection;
use gpui::{ScrollStrategy, UniformListScrollHandle};

pub(super) fn item_at(
    sections: &[ListSection],
    mut index: usize,
) -> Option<&cast_protocol::ListItem> {
    for section in sections {
        if index < section.items.len() {
            return section.items.get(index);
        }
        index -= section.items.len();
    }
    None
}

struct Section {
    first_row: usize,
    first_item: usize,
    index: usize,
}

/// Only index section boundaries. A grid's final partial row never spills
/// into the next section; list titles occupy their own virtual row.
pub(super) struct Layout {
    sections: Vec<Section>,
    cols: usize,
    pub rows: usize,
    pub selected: Option<usize>,
    pub titled: bool,
}

pub(super) struct Row {
    pub section: usize,
    pub start: usize,
    pub absolute: usize,
    pub header: bool,
}

impl Layout {
    pub fn new(sections: &[ListSection], cols: usize, selection: Option<usize>) -> Self {
        let mut result = Self {
            sections: Vec::new(),
            cols,
            rows: 0,
            selected: None,
            titled: false,
        };
        let mut first_item = 0;
        for (index, section) in sections.iter().enumerate() {
            let count = section.items.len();
            if count == 0 {
                continue;
            }
            result.sections.push(Section {
                index,
                first_item,
                first_row: result.rows,
            });
            result.titled |= section.title.is_some();
            result.rows += usize::from(cols == 1 && section.title.is_some());
            if let Some(i) = selection.filter(|i| (first_item..first_item + count).contains(i)) {
                result.selected = Some(result.rows + (i - first_item) / cols);
            }
            result.rows += count.div_ceil(cols);
            first_item += count;
        }
        result
    }

    pub fn row(&self, row: usize, sections: &[ListSection]) -> Option<Row> {
        let idx = self
            .sections
            .partition_point(|s| s.first_row <= row)
            .checked_sub(1)?;
        let section = &self.sections[idx];
        let title = sections.get(section.index)?.title.is_some();
        let relative = row - section.first_row;
        let start = relative.saturating_sub(usize::from(self.cols == 1 && title)) * self.cols;
        Some(Row {
            section: section.index,
            start,
            absolute: section.first_item + start,
            header: title && relative == 0,
        })
    }
}

#[derive(Default)]
pub(super) struct Scroll {
    pub handle: UniformListScrollHandle,
    last: Option<(Option<usize>, Option<usize>)>,
}

impl Scroll {
    pub fn viewport_changed(&mut self) {
        self.last = None;
    }

    pub fn follow(&mut self, index: Option<usize>, row: Option<usize>) {
        // Never snap a wheel-scrolled viewport back on caret redraws.
        if self.last != Some((index, row)) {
            self.last = Some((index, row));
            self.handle
                .scroll_to_item(row.unwrap_or(0), ScrollStrategy::Nearest);
        }
    }
}

#[test]
fn footer_refollows_selection_after_compact_resize_but_not_on_redraw() {
    let mut scroll = Scroll::default();
    let handle = scroll.handle.clone();
    let pending = || {
        handle
            .0
            .borrow_mut()
            .deferred_scroll_to_item
            .take()
            .map(|s| s.item_index)
    };
    scroll.follow(Some(9), Some(10));
    assert_eq!(pending(), Some(10));
    scroll.follow(Some(9), Some(10));
    assert_eq!(pending(), None);
    scroll.viewport_changed();
    scroll.follow(Some(9), Some(10));
    assert_eq!(pending(), Some(10));
}
