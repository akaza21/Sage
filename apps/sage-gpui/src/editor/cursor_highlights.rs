//! Marks the bracket pair at the cursor and every use of the word under it.

use std::ops::Range;
use std::time::Duration;

use gpui::{AppContext as _, Context};
use gpui_component::input::{RangeDecoration, RangeDecorationStyle};
use sage_workbench_store::EditorValue;

use super::code_tab::CodeTabView;

const CURSOR_REST: Duration = Duration::from_millis(120);
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_OCCURRENCES: usize = 1_000;
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

impl CodeTabView {
    pub(super) fn mark_around_cursor_soon(&mut self, cx: &mut Context<Self>) {
        if self.large_file.plain_text || self.editor.read(cx).text().len() > MAX_TEXT_BYTES {
            self.cursor_marks_task = None;
            self.cursor_marks.set(Vec::new(), cx);
            return;
        }
        let settings = &self.state.read(cx).editor_settings;
        let is_on = |key| settings.get(key) == Some(&EditorValue::Bool(true));
        let brackets = is_on("editor.matchBrackets");
        let words = is_on("editor.occurrencesHighlight");
        self.cursor_marks_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CURSOR_REST).await;
            let Ok(Some((rope, selected))) = this.read_with(cx, |view, cx| {
                if view.large_file.plain_text {
                    return None;
                }
                let editor = view.editor.read(cx);
                let rope = editor.text();
                if rope.len() > MAX_TEXT_BYTES {
                    return None;
                }
                Some((rope.clone(), editor.selected_range()))
            }) else {
                return;
            };
            let found = cx
                .background_spawn(async move {
                    let text = rope.to_string();
                    let pair = brackets.then(|| matching_brackets(&text, selected.end));
                    let uses = words.then(|| uses_of_word(&text, &selected));
                    (pair.flatten(), uses.unwrap_or_default())
                })
                .await;
            let _ = this.update(cx, |view, cx| view.mark_around_cursor(found, cx));
        }));
    }

    fn mark_around_cursor(
        &mut self,
        (pair, uses): (Option<[usize; 2]>, Vec<Range<usize>>),
        cx: &mut Context<Self>,
    ) {
        let palette = self.state.read(cx).palette();
        let uses = uses.into_iter().map(|word| {
            RangeDecoration::new(word)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(palette.fill_active)
        });
        let pair = pair.into_iter().flatten().map(|bracket| {
            RangeDecoration::new(bracket..bracket + 1)
                .with_style(RangeDecorationStyle::Frame)
                .with_color(palette.text_muted)
        });
        self.cursor_marks.set(uses.chain(pair).collect(), cx);
    }
}

pub fn matching_brackets(text: &str, cursor: usize) -> Option<[usize; 2]> {
    let after = text[cursor..]
        .chars()
        .next()
        .map(|bracket| (cursor, bracket));
    let before = text[..cursor].char_indices().next_back();
    after.into_iter().chain(before).find_map(|(at, bracket)| {
        PAIRS.iter().find_map(|&(open, close)| {
            let mut depth = 0_usize;
            let mut closes = |same: char, other: char, found: char| {
                if found == same {
                    depth += 1;
                } else if found == other {
                    depth -= 1;
                }
                depth == 0
            };
            if bracket == open {
                let mut ahead = text[at..].char_indices();
                let (offset, _) = ahead.find(|(_, found)| closes(open, close, *found))?;
                Some([at, at + offset])
            } else if bracket == close {
                let mut behind = text[..=at].char_indices().rev();
                let (offset, _) = behind.find(|(_, found)| closes(close, open, *found))?;
                Some([offset, at])
            } else {
                None
            }
        })
    })
}

/// Empty when the word is used once, or when something other than one whole word is selected.
pub fn uses_of_word(text: &str, selected: &Range<usize>) -> Vec<Range<usize>> {
    let in_word = |letter: char| letter.is_alphanumeric() || letter == '_';
    let start = text[..selected.start].trim_end_matches(in_word).len();
    let after = &text[selected.start..];
    let end = selected.start + after.find(|letter| !in_word(letter)).unwrap_or(after.len());
    if start == end || !(selected.is_empty() || *selected == (start..end)) {
        return Vec::new();
    }
    let is_whole = |at: usize, len: usize| {
        !text[..at].ends_with(in_word) && !text[at + len..].starts_with(in_word)
    };
    let uses: Vec<_> = text
        .match_indices(&text[start..end])
        .filter(|(at, word)| is_whole(*at, word.len()))
        .map(|(at, word)| at..at + word.len())
        .take(MAX_OCCURRENCES)
        .collect();
    if uses.len() > 1 { uses } else { Vec::new() }
}
