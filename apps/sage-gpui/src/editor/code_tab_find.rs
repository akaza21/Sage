//! Floating Find & Replace (`Ctrl+F`) and Go-to-Line (`Ctrl+G`) for `CodeTabView`.

use std::ops::Range;

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Position, RangeDecoration, RangeDecorationStyle};
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

use crate::theme::SagePalette;

use super::code_tab::CodeTabView;

const MAX_FIND_MATCHES: usize = 5_000;

impl CodeTabView {
    pub(super) fn toggle_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = !self.find_open;
        if self.find_open {
            self.focus_find_pending = true;
            self.recompute_matches(cx);
        } else {
            self.find_matches.clear();
            self.match_decorations.set(Vec::new(), cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_goto(&mut self, cx: &mut Context<Self>) {
        self.goto_open = !self.goto_open;
        if self.goto_open {
            self.focus_goto_pending = true;
        }
        cx.notify();
    }

    pub(super) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        self.find_open = false;
        self.goto_open = false;
        self.find_matches.clear();
        self.match_decorations.set(Vec::new(), cx);
        cx.notify();
    }

    pub(super) fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        let content = self.editor.read(cx).value().to_string();
        self.find_matches = find_all_matches(&content, &query);
        if self.find_matches.is_empty() || self.active_match_idx >= self.find_matches.len() {
            self.active_match_idx = 0;
        }
        let palette = SagePalette::for_ui_theme(self.state.read(cx).theme);
        let decs = build_match_decorations(&self.find_matches, self.active_match_idx, palette);
        self.match_decorations.set(decs, cx);
    }

    pub(super) fn step_match(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len();
        self.active_match_idx = if forward {
            (self.active_match_idx + 1) % len
        } else {
            (self.active_match_idx + len - 1) % len
        };
        let target_start = self.find_matches[self.active_match_idx].start;
        let content = self.editor.read(cx).value().to_string();
        let pos = byte_offset_to_position(&content, target_start);
        self.editor
            .update(cx, |ed, cx| ed.set_cursor_position(pos, window, cx));
        let palette = SagePalette::for_ui_theme(self.state.read(cx).theme);
        let decs = build_match_decorations(&self.find_matches, self.active_match_idx, palette);
        self.match_decorations.set(decs, cx);
        cx.notify();
    }

    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(range) = self.find_matches.get(self.active_match_idx).cloned() else {
            return;
        };
        let replacement = self.replace_input.read(cx).value().to_string();
        let mut content = self.editor.read(cx).value().to_string();
        if range.end <= content.len()
            && content.is_char_boundary(range.start)
            && content.is_char_boundary(range.end)
        {
            content.replace_range(range, &replacement);
            self.editor
                .update(cx, |ed, cx| ed.replace_all(content, window, cx));
            self.recompute_matches(cx);
            cx.notify();
        }
    }

    pub(super) fn replace_all_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_matches.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let mut content = self.editor.read(cx).value().to_string();
        for range in self.find_matches.iter().rev() {
            if range.end <= content.len()
                && content.is_char_boundary(range.start)
                && content.is_char_boundary(range.end)
            {
                content.replace_range(range.clone(), &replacement);
            }
        }
        self.editor
            .update(cx, |ed, cx| ed.replace_all(content, window, cx));
        self.recompute_matches(cx);
        cx.notify();
    }

    pub(super) fn submit_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.goto_input.read(cx).value();
        if let Ok(line) = raw.trim().parse::<usize>()
            && line > 0
        {
            self.goto_open = false;
            self.go_to_line(line, window, cx);
        }
    }
}

pub(super) fn render_floating_find(
    view: &CodeTabView,
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    let has_matches = !view.find_matches.is_empty();
    let count_text = if has_matches {
        format!(
            "{} / {}",
            view.active_match_idx + 1,
            view.find_matches.len()
        )
    } else if view.find_input.read(cx).value().is_empty() {
        String::new()
    } else {
        "0 / 0".to_owned()
    };

    v_flex()
        .occlude()
        .w(px(340.0))
        .p(px(8.0))
        .gap(px(6.0))
        .rounded(px(10.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .when(view.find_open, |this| {
            this.child(
                h_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&view.find_input).xsmall()),
                    )
                    .when(!count_text.is_empty(), |r| {
                        r.child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(count_text),
                        )
                    })
                    .child(
                        Button::new(("code-find-prev", eid))
                            .xsmall()
                            .ghost()
                            .compact()
                            .disabled(!has_matches)
                            .icon(IconName::ChevronLeft)
                            .on_click(cx.listener(|t, _, w, cx| t.step_match(false, w, cx))),
                    )
                    .child(
                        Button::new(("code-find-next", eid))
                            .xsmall()
                            .ghost()
                            .compact()
                            .disabled(!has_matches)
                            .icon(IconName::ChevronRight)
                            .on_click(cx.listener(|t, _, w, cx| t.step_match(true, w, cx))),
                    )
                    .child(
                        Button::new(("code-find-close", eid))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|t, _, _, cx| t.close_overlays(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&view.replace_input).xsmall()),
                    )
                    .child(
                        Button::new(("code-replace-one", eid))
                            .xsmall()
                            .secondary()
                            .disabled(!has_matches)
                            .label("Replace")
                            .on_click(cx.listener(|t, _, w, cx| t.replace_current(w, cx))),
                    )
                    .child(
                        Button::new(("code-replace-all", eid))
                            .xsmall()
                            .ghost()
                            .disabled(!has_matches)
                            .label("All")
                            .on_click(cx.listener(|t, _, w, cx| t.replace_all_matches(w, cx))),
                    ),
            )
        })
        .when(view.goto_open, |this| {
            this.child(
                h_flex()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&view.goto_input).xsmall()),
                    )
                    .child(
                        Button::new(("code-goto-submit", eid))
                            .xsmall()
                            .primary()
                            .label("Go")
                            .on_click(cx.listener(|t, _, w, cx| t.submit_goto_line(w, cx))),
                    )
                    .when(!view.find_open, |r| {
                        r.child(
                            Button::new(("code-goto-close", eid))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Close)
                                .on_click(cx.listener(|t, _, _, cx| t.close_overlays(cx))),
                        )
                    }),
            )
        })
        .into_any_element()
}

fn find_all_matches(content: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let hay = content.to_lowercase();
    let needle = query.to_lowercase();
    if needle.is_empty() || hay.len() != content.len() {
        return content
            .match_indices(query)
            .take(MAX_FIND_MATCHES)
            .map(|(start, m)| start..start + m.len())
            .collect();
    }
    let mut matches = Vec::new();
    let mut offset = 0;
    while offset < hay.len() && matches.len() < MAX_FIND_MATCHES {
        let Some(pos) = hay[offset..].find(&needle) else {
            break;
        };
        let start = offset + pos;
        let end = start + needle.len();
        if content.is_char_boundary(start) && content.is_char_boundary(end) {
            matches.push(start..end);
        }
        offset = end;
    }
    matches
}

fn build_match_decorations(
    matches: &[Range<usize>],
    active_idx: usize,
    palette: SagePalette,
) -> Vec<RangeDecoration> {
    matches
        .iter()
        .enumerate()
        .map(|(idx, range)| {
            if idx == active_idx {
                RangeDecoration::new(range.clone())
                    .with_style(RangeDecorationStyle::Frame)
                    .with_color(palette.accent)
            } else {
                RangeDecoration::new(range.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(palette.accent_surface)
            }
        })
        .collect()
}

fn byte_offset_to_position(text: &str, byte_offset: usize) -> Position {
    let clamped = byte_offset.min(text.len());
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
    let col_slice = prefix.rsplit('\n').next().unwrap_or(prefix);
    Position::new(line, col_slice.chars().count() as u32)
}
