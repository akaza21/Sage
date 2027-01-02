use gpui_component::Rope;
use lsp_types::{
    CompletionItem, CompletionResponse, CompletionTextEdit, Documentation, Range, TextEdit,
};

use super::definitions::{
    offset_to_utf16_position, utf16_position_to_offset, utf16_range_to_char_range,
};

const MAX_MERGED_BYTES: usize = 64 * 1024;

pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(crate) fn fitting_completions(
    rope: &Rope,
    caret: usize,
    resp: Option<CompletionResponse>,
) -> CompletionResponse {
    let items = match resp {
        Some(CompletionResponse::Array(items)) => items,
        Some(CompletionResponse::List(list)) => list.items,
        None => Vec::new(),
    };
    let before = rope.chars_at(caret).reversed();
    let word_len: usize = before
        .take_while(|c| is_word_char(*c))
        .map(char::len_utf8)
        .sum();
    let word_start = caret - word_len;
    let word = Range::new(
        offset_to_utf16_position(rope, word_start),
        offset_to_utf16_position(rope, caret),
    );
    let mut fitting: Vec<_> = items
        .into_iter()
        .filter_map(|mut item| {
            let replaced = match &item.text_edit {
                Some(CompletionTextEdit::Edit(edit)) => edit.range,
                Some(CompletionTextEdit::InsertAndReplace(edit)) => edit.insert,
                None => word,
            };
            let start = utf16_position_to_offset(rope, &replaced.start);
            let typed = if replaced.start.line == word.end.line && start <= caret {
                rope.slice(start..caret).to_string()
            } else {
                String::new()
            };
            let order = fit(&typed, item.filter_text.as_deref().unwrap_or(&item.label))?;
            take_edits_above(rope, word, &mut item);
            take_char_ranges(rope, word, &mut item);
            item.documentation = item.documentation.and_then(shown_documentation);
            Some((order, item))
        })
        .collect();
    fitting.sort_by_cached_key(|(order, item)| {
        let name = item.sort_text.as_ref().unwrap_or(&item.label);
        (*order, name.clone())
    });
    CompletionResponse::Array(fitting.into_iter().map(|(_, item)| item).collect())
}

fn fit(typed: &str, name: &str) -> Option<u8> {
    if name.starts_with(typed) {
        return Some(0);
    }
    let mut rest = name.chars().flat_map(char::to_lowercase);
    let typed: Vec<char> = typed.chars().flat_map(char::to_lowercase).collect();
    if rest.clone().take(typed.len()).eq(typed.iter().copied()) {
        return Some(1);
    }
    let is_same_start = rest.clone().next() == typed.first().copied();
    (is_same_start && typed.iter().all(|c| rest.any(|other| other == *c))).then_some(2)
}

fn shown_documentation(mut documentation: Documentation) -> Option<Documentation> {
    let text = match &mut documentation {
        Documentation::String(text) => text,
        Documentation::MarkupContent(content) => &mut content.value,
    };
    *text = text.trim().to_owned();
    (!text.is_empty()).then_some(documentation)
}

fn take_edits_above(rope: &Rope, word: Range, item: &mut CompletionItem) {
    let (range, new_text) = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => (edit.range, &edit.new_text),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => (edit.replace, &edit.new_text),
        None => (word, item.insert_text.as_ref().unwrap_or(&item.label)),
    };
    let main = TextEdit::new(range, new_text.clone());
    let mut edits = item.additional_text_edits.clone().unwrap_or_default();
    if edits.is_empty() {
        return;
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    edits.push(main);
    let offset = |position| utf16_position_to_offset(rope, &position);
    let first = offset(edits[0].range.start);
    let (mut done, mut merged) = (first, String::new());
    for edit in &edits {
        let (start, end) = (offset(edit.range.start), offset(edit.range.end));
        if start < done || end < start || end - first > MAX_MERGED_BYTES {
            return;
        }
        merged.push_str(&rope.slice(done..start).to_string());
        merged.push_str(&edit.new_text);
        done = end;
    }
    let whole = Range::new(edits[0].range.start, range.end);
    item.text_edit = Some(CompletionTextEdit::Edit(TextEdit::new(whole, merged)));
    item.additional_text_edits = None;
}

fn take_char_ranges(rope: &Rope, word: Range, item: &mut CompletionItem) {
    match &mut item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => {
            edit.range = utf16_range_to_char_range(rope, edit.range);
        }
        Some(CompletionTextEdit::InsertAndReplace(edit)) => {
            edit.insert = utf16_range_to_char_range(rope, edit.insert);
            edit.replace = utf16_range_to_char_range(rope, edit.replace);
        }
        None => {
            let new_text = item.insert_text.clone().unwrap_or(item.label.clone());
            let range = utf16_range_to_char_range(rope, word);
            item.text_edit = Some(CompletionTextEdit::Edit(TextEdit { range, new_text }));
        }
    }
}
