use gpui::{DefiniteLength, Pixels};
use gpui_component::text::TextViewStyle;

use super::md_preprocess::{is_closing_fence, parse_opening_fence};

const MIN_PART_LEN: usize = 1_500;
const HTML_ACROSS_BLANK_LINES: [&str; 6] = ["<!", "<?", "<script", "<pre", "<style", "<textarea"];
const SECTION_LEVELS: [(&str, f32); 3] = [("# ", 1.98), ("## ", 32.0 / 15.0), ("### ", 1.587)];

/// Cuts a long answer where a new block starts at the left edge, so that each part can be drawn
/// without the others. The parts before the last stay the same while the answer grows.
pub(crate) fn split_long_prose(text: String) -> Vec<String> {
    if text.len() < 2 * MIN_PART_LEN {
        return vec![text];
    }
    let (mut parts, mut start, mut at) = (Vec::new(), 0, 0);
    let (mut fence, mut after_blank, mut after_heading) = (None, false, false);
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some((mark, len)) = fence {
            fence = fence.filter(|_| !is_closing_fence(trimmed, mark, len));
        } else if reaches_other_parts(trimmed) {
            return vec![text];
        } else {
            if after_blank && !after_heading && at - start >= MIN_PART_LEN && starts_block(line) {
                parts.push(text[start..at].to_owned());
                start = at;
            }
            fence = parse_opening_fence(trimmed);
            after_blank = trimmed.is_empty();
            after_heading = after_heading && after_blank || trimmed.starts_with('#');
        }
        at += line.len();
    }
    parts.push(text[start..].to_owned());
    parts
}

/// Whether a line outside code defines a link for the whole text or opens HTML that blank lines
/// do not end.
fn reaches_other_parts(line: &str) -> bool {
    let opens = |tag: &&str| {
        let start = line.get(..tag.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(tag))
    };
    line.starts_with('[') && line.contains("]:") || HTML_ACROSS_BLANK_LINES.iter().any(opens)
}

fn starts_block(line: &str) -> bool {
    line.starts_with(|c: char| c.is_alphabetic() || c == '`' || c == '|')
        || line.starts_with("**")
        || section_gap(line).is_some()
}

fn section_gap(text: &str) -> Option<f32> {
    let section = SECTION_LEVELS.iter();
    let mut section = section.filter(|(mark, _)| text.starts_with(mark));
    section.next().map(|(_, gap)| *gap)
}

/// The space `TextView` leaves above the first block of `part` when the parts are one text.
pub(crate) fn gap_above_part(part: &str, body_size: Pixels) -> DefiniteLength {
    section_gap(part).map_or_else(
        || TextViewStyle::default().paragraph_gap.into(),
        |section| (body_size * section).into(),
    )
}
