//! Floating Find & Replace (`Ctrl+F`) and Go-to-Line (`Ctrl+G`) for `CodeTabView`.

use std::ops::Range;
use std::time::Duration;

use gpui::{AnyElement, Context, Entity, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState, Position, RangeDecoration, RangeDecorationStyle};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::theme::SagePalette;

use super::code_tab::CodeTabView;
use crate::ui::ghost_icon_button;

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
        self.find_debounce_task = None;
        self.find_matches.clear();
        self.match_decorations.set(Vec::new(), cx);
        cx.notify();
    }

    pub(super) fn schedule_recompute_matches(&mut self, cx: &mut Context<Self>) {
        self.find_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.find_debounce_task = None;
                if view.find_open {
                    view.recompute_matches(cx);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value();
        self.matched_text = self.editor.read(cx).text().clone();
        self.find_matches = find_all_matches(&self.matched_text.to_string(), query.as_ref());
        if self.find_matches.is_empty() || self.active_match_idx >= self.find_matches.len() {
            self.active_match_idx = 0;
        }
        self.mark_matches(cx);
    }

    fn mark_matches(&self, cx: &mut Context<Self>) {
        let palette = self.state.read(cx).palette();
        let decs = build_match_decorations(&self.find_matches, self.active_match_idx, palette);
        self.match_decorations.set(decs, cx);
    }

    fn refresh_outdated_matches(&mut self, cx: &mut Context<Self>) -> bool {
        let outdated = *self.editor.read(cx).text() != self.matched_text;
        if outdated {
            self.recompute_matches(cx);
            cx.notify();
        }
        outdated
    }

    pub(super) fn step_match(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_outdated_matches(cx);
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
        self.mark_matches(cx);
        cx.notify();
    }

    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refresh_outdated_matches(cx) {
            return;
        }
        let Some(range) = self.find_matches.get(self.active_match_idx).cloned() else {
            return;
        };
        let replacement = self.replace_input.read(cx).value().to_string();
        let mut content = self.editor.read(cx).value().to_string();
        if range.end <= content.len()
            && content.is_char_boundary(range.start)
            && content.is_char_boundary(range.end)
        {
            let replaced_to = range.start + replacement.len();
            content.replace_range(range, &replacement);
            self.editor
                .update(cx, |ed, cx| ed.replace_all(content, window, cx));
            self.recompute_matches(cx);
            let mut matches = self.find_matches.iter();
            let next = matches.position(|found| found.start >= replaced_to);
            self.active_match_idx = next.unwrap_or(0);
            self.mark_matches(cx);
            cx.notify();
        }
    }

    pub(super) fn replace_all_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refresh_outdated_matches(cx) || self.find_matches.is_empty() {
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

fn find_input_box(
    input: &Entity<InputState>,
    with_search_icon: bool,
    cleanable: bool,
    palette: SagePalette,
) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w_0()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .when(with_search_icon, |r| {
            r.child(
                Icon::new(IconName::Search)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(palette.text_muted),
            )
        })
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(cleanable)
                    .text_size(px(13.0))
                    .p_0(),
            ),
        )
        .into_any_element()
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
        .w(px(380.0))
        .max_w_full()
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
                    .gap(px(6.0))
                    .items_center()
                    .child(find_input_box(&view.find_input, true, true, palette))
                    .when(!count_text.is_empty(), |r| {
                        r.child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .flex_shrink_0()
                                .child(count_text),
                        )
                    })
                    .child(
                        ghost_icon_button(
                            ("code-find-prev", eid),
                            IconName::ChevronLeft,
                            "Previous match",
                        )
                        .disabled(!has_matches)
                        .on_click(cx.listener(|t, _, w, cx| t.step_match(false, w, cx))),
                    )
                    .child(
                        ghost_icon_button(
                            ("code-find-next", eid),
                            IconName::ChevronRight,
                            "Next match",
                        )
                        .disabled(!has_matches)
                        .on_click(cx.listener(|t, _, w, cx| t.step_match(true, w, cx))),
                    )
                    .child(
                        ghost_icon_button(("code-find-close", eid), IconName::Close, "Close find")
                            .on_click(cx.listener(|t, _, _, cx| t.close_overlays(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(find_input_box(&view.replace_input, false, false, palette))
                    .child(
                        Button::new(("code-replace-one", eid))
                            .debug_selector(|| "code-replace-one".into())
                            .xsmall()
                            .secondary()
                            .disabled(!has_matches)
                            .label("Replace")
                            .on_click(cx.listener(|t, _, w, cx| t.replace_current(w, cx))),
                    )
                    .child(
                        Button::new(("code-replace-all", eid))
                            .debug_selector(|| "code-replace-all".into())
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
                    .gap(px(6.0))
                    .items_center()
                    .child(find_input_box(&view.goto_input, false, false, palette))
                    .child(
                        Button::new(("code-goto-submit", eid))
                            .xsmall()
                            .primary()
                            .label("Go")
                            .on_click(cx.listener(|t, _, w, cx| t.submit_goto_line(w, cx))),
                    )
                    .when(!view.find_open, |r| {
                        r.child(
                            ghost_icon_button(
                                ("code-goto-close", eid),
                                IconName::Close,
                                "Close go to line",
                            )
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
    if query.is_ascii() {
        let needle = query.as_bytes();
        let hay = content.as_bytes();
        let nlen = needle.len();
        if nlen > hay.len() {
            return Vec::new();
        }
        let first_lo = needle[0].to_ascii_lowercase();
        let first_hi = needle[0].to_ascii_uppercase();
        let mut matches = Vec::new();
        let mut i = 0;
        let limit = hay.len() - nlen;
        while i <= limit && matches.len() < MAX_FIND_MATCHES {
            let b = hay[i];
            if (b == first_lo || b == first_hi)
                && hay[i..i + nlen].eq_ignore_ascii_case(needle)
                && content.is_char_boundary(i)
                && content.is_char_boundary(i + nlen)
            {
                matches.push(i..i + nlen);
                i += nlen;
            } else {
                i += 1;
            }
        }
        return matches;
    }
    let needle = query.to_lowercase();
    let mut matches = Vec::new();
    let mut base = 0;
    for line in content.split_inclusive('\n') {
        if matches.len() >= MAX_FIND_MATCHES {
            break;
        }
        let lower = line.to_lowercase();
        if lower.len() == line.len() {
            let mut offset = 0;
            while offset < lower.len() && matches.len() < MAX_FIND_MATCHES {
                let Some(pos) = lower[offset..].find(&needle) else {
                    break;
                };
                let start = base + offset + pos;
                let end = start + needle.len();
                if content.is_char_boundary(start) && content.is_char_boundary(end) {
                    matches.push(start..end);
                }
                offset += pos + needle.len();
            }
        } else {
            for (pos, m) in line.match_indices(query) {
                if matches.len() >= MAX_FIND_MATCHES {
                    break;
                }
                matches.push(base + pos..base + pos + m.len());
            }
        }
        base += line.len();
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
