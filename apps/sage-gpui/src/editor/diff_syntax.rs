//! Code colors of a diff: each side is highlighted once as one text, then looked up by line.

use std::collections::HashMap;
use std::ops::Range;

use gpui::HighlightStyle;
use gpui_component::highlighter::HighlightTheme;
use sage_domain::editor::{DiffLine, FileDiff};

use crate::mermaid::highlight::highlight_code_lines;

type LineColors = Vec<(Range<usize>, HighlightStyle)>;

#[derive(Default)]
pub(crate) struct DiffSyntax {
    old: HashMap<u32, LineColors>,
    new: HashMap<u32, LineColors>,
}

impl DiffSyntax {
    pub(super) fn of(diff: &FileDiff, path: &str, theme: &HighlightTheme) -> Self {
        let language = path.rsplit_once('.').map_or("", |(_, extension)| extension);
        let colors = |line_number: fn(&DiffLine) -> Option<u32>| {
            let (numbers, texts): (Vec<u32>, Vec<&str>) = diff
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter_map(|line| Some((line_number(line)?, line.text.as_str())))
                .unzip();
            let (lines, ..) = highlight_code_lines(&texts.join("\n"), language, theme);
            numbers
                .into_iter()
                .zip(lines)
                .filter(|(_, line)| !line.highlights.is_empty())
                .map(|(number, line)| (number, line.highlights))
                .collect()
        };
        Self {
            old: colors(|line| line.old_line),
            new: colors(|line| line.new_line),
        }
    }

    pub(super) fn old_line(&self, number: Option<u32>) -> &[(Range<usize>, HighlightStyle)] {
        colors_at(&self.old, number)
    }

    pub(super) fn new_line(&self, number: Option<u32>) -> &[(Range<usize>, HighlightStyle)] {
        colors_at(&self.new, number)
    }
}

fn colors_at(
    side: &HashMap<u32, LineColors>,
    number: Option<u32>,
) -> &[(Range<usize>, HighlightStyle)] {
    number
        .and_then(|number| side.get(&number))
        .map_or(&[], Vec::as_slice)
}
