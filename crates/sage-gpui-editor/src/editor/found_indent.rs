//! The indentation a file already uses.

use gpui_component::Rope;
use gpui_component::input::RopeExt as _;

use super::code_document::CodeDocument;

const LINES_READ: usize = 5_000;
const WIDTHS: [usize; 7] = [2, 4, 6, 8, 3, 5, 7];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FoundIndent {
    Tabs,
    Spaces(usize),
}

impl CodeDocument {
    pub(super) fn note_found_indent(&mut self) {
        let found = found_indent(&self.text.0);
        if self.chosen.found_indent != found {
            self.chosen.found_indent = found;
            self.chosen.revision += 1;
        }
    }
}

/// None when the lines do not tell. Counts by how much one line is indented more or less than the
/// line before it.
fn found_indent(text: &Rope) -> Option<FoundIndent> {
    let (mut with_tabs, mut with_spaces, mut before) = (0, 0, 0_usize);
    let mut steps = [0_usize; 9];
    for row in 0..text.lines_len().min(LINES_READ) {
        let line = text.slice_line(row);
        let mut chars = line.chars().peekable();
        if chars.next_if_eq(&'\t').is_some() {
            with_tabs += 1;
            before = 0;
            continue;
        }
        let mut width = 0_usize;
        while chars.next_if_eq(&' ').is_some() {
            width += 1;
        }
        if chars.next().is_none_or(char::is_whitespace) {
            continue;
        }
        with_spaces += usize::from(width > 1);
        if let Some(count) = steps.get_mut(width.abs_diff(before)) {
            *count += 1;
        }
        before = width;
    }
    if with_tabs > with_spaces {
        return Some(FoundIndent::Tabs);
    }
    let most = WIDTHS.iter().map(|width| steps[*width]).max()?;
    let width = WIDTHS.into_iter().find(|width| steps[*width] == most)?;
    let nests_by_two = width == 4 && steps[2] * 2 >= steps[4];
    (most > 0).then_some(FoundIndent::Spaces(if nests_by_two { 2 } else { width }))
}
