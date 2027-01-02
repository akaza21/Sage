//! The colored bars beside the line numbers of a changed file. A click on a bar opens the change.

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Hsla, MouseButton, Pixels, Role, SharedString, div, prelude::*, px,
};
use gpui_component::Rope;
use gpui_component::RopeExt as _;
use gpui_component::input::GutterDecoration;
use sage_domain::editor::FileDiff;

use sage_gpui_core::theme::SagePalette;

use super::code_tab::CodeTabView;
use super::code_tab_follow::{changed_ranges_str_rope, moved};
use super::diff_runs::{first_new_line, split_runs};

const MARK_HIT_WIDTH_PX: f32 = 9.0;

/// One run of changed lines in the file's diff, and the bars that mark it.
pub(super) struct MarkedChange {
    pub(super) hunk: usize,
    pub(super) lines: Range<usize>,
    pub(super) line: u32,
    pub(super) color: Hsla,
    bars: Range<usize>,
}

pub(super) fn mark_changes(
    saved: &str,
    shown: &Rope,
    diff: &FileDiff,
    palette: SagePalette,
) -> (Vec<GutterDecoration>, Vec<MarkedChange>) {
    let line_ranges = build_line_ranges(saved);
    let (old, new) = changed_ranges_str_rope(saved, shown);
    let text_of = |first: usize, count: usize| {
        let start = line_ranges.get(first.saturating_sub(1))?.start;
        let end = line_ranges.get((first + count).saturating_sub(2))?.end;
        Some(moved(start, &old, &new)..moved(end.max(start), &old, &new))
    };
    let mut bars = Vec::new();
    let mut changes = Vec::new();
    for (hunk_ix, hunk) in diff.hunks.iter().enumerate() {
        for (changed, run) in split_runs(&hunk.lines) {
            if !changed {
                continue;
            }
            let count = |kind: &str| {
                let lines = hunk.lines[run.clone()].iter();
                lines.filter(|line| line.kind == kind).count()
            };
            let (removed, added) = (count("removed"), count("added"));
            let line = first_new_line(&hunk.lines, &run);
            let first = line as usize;
            let first_bar = bars.len();
            if added == 0 {
                bars.extend(text_of(first, 1).map(|text| {
                    GutterDecoration::new(text.start..text.start).with_color(palette.danger)
                }));
            }
            let replaced = removed.min(added);
            for (first, count, color) in [
                (first, replaced, palette.accent),
                (first + replaced, added - replaced, palette.success),
            ] {
                if count > 0 {
                    bars.extend(
                        text_of(first, count)
                            .map(|text| GutterDecoration::new(text).with_color(color)),
                    );
                }
            }
            if bars.len() > first_bar {
                changes.push(MarkedChange {
                    hunk: hunk_ix,
                    lines: run,
                    line,
                    color: match (removed, added) {
                        (_, 0) => palette.danger,
                        (0, _) => palette.success,
                        _ => palette.accent,
                    },
                    bars: first_bar..bars.len(),
                });
            }
        }
    }
    (bars, changes)
}

fn build_line_ranges(text: &str) -> Vec<Range<usize>> {
    if text.is_empty() {
        return std::iter::once(0..0).collect();
    }
    let mut out = Vec::new();
    let mut offset = 0;
    for segment in text.split_inclusive('\n') {
        let trimmed = segment.trim_end_matches(['\r', '\n']);
        let end = (offset + trimmed.len()).max(offset + usize::from(!segment.is_empty()));
        out.push(offset..end.min(text.len()));
        offset += segment.len();
    }
    out
}

impl CodeTabView {
    pub(super) fn apply_gutter_decorations(&mut self, cx: &mut Context<Self>) {
        if self.large_file.plain_text {
            self.changes.clear();
            self.gutter_decorations.set(Vec::new(), cx);
            self.keep_peek_on_its_change(cx);
            cx.notify();
            return;
        }
        let document = self.document.read(cx);
        let (bars, changes) = match &document.last_diff {
            Some(diff) => {
                let palette = self.state.read(cx).palette();
                let shown = self.editor.read(cx).text();
                mark_changes(&document.saved_content, shown, diff, palette)
            }
            None => Default::default(),
        };
        self.changes = changes;
        let hidden = (!self.options.change_bars).then(gpui::transparent_black);
        let bars = bars.into_iter().map(|bar| match hidden {
            Some(hidden) => bar.with_color(hidden),
            None => bar,
        });
        self.gutter_decorations.set(bars.collect(), cx);
        self.keep_peek_on_its_change(cx);
        cx.notify();
    }

    pub(super) fn change_area(
        &self,
        change: &MarkedChange,
        bars: &[Range<usize>],
        cx: &Context<Self>,
    ) -> Option<Range<Pixels>> {
        let rows = self.change_rows(change, bars, cx)?;
        let editor = self.editor.read(cx);
        let line_height = editor.line_height()?;
        let origin = editor.input_bounds().origin.y - self.body_bounds.get().origin.y
            + editor.scroll_offset().y;
        Some(origin + line_height * rows.start as f32..origin + line_height * rows.end as f32)
    }

    pub(super) fn change_rows(
        &self,
        change: &MarkedChange,
        bars: &[Range<usize>],
        cx: &App,
    ) -> Option<Range<usize>> {
        let bars = bars.get(change.bars.clone())?;
        let (first, last) = (bars.first()?, bars.last()?);
        let editor = self.editor.read(cx);
        let row_of = |offset: usize| {
            let line = editor.text().offset_to_position(offset).line as usize;
            editor.display_map().buffer_line_to_display_row(line)
        };
        let top = row_of(first.start);
        let end = if first.is_empty() {
            top
        } else {
            let line = editor.text().offset_to_position(last.end).line as usize;
            let rows = editor.display_map().buffer_line_to_display_row_range(line);
            rows.map_or(row_of(last.end) + 1, |rows| rows.end)
        };
        Some(top..end)
    }

    pub(super) fn change_line_now(
        &self,
        change: &MarkedChange,
        bars: &[Range<usize>],
        cx: &Context<Self>,
    ) -> Option<u32> {
        let start = bars.get(change.bars.start)?.start;
        Some(self.editor.read(cx).text().offset_to_position(start).line)
    }

    pub(super) fn render_change_marks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.options.change_bars {
            return Vec::new();
        }
        let bars = self.gutter_decorations.get_ranges(cx);
        let input = self.editor.read(cx).input_bounds();
        let left = input.origin.x - self.body_bounds.get().origin.x - px(3.0);
        let click_area = |change: &MarkedChange| {
            let area = self.change_area(change, &bars, cx)?;
            Some((area.start - px(2.0), area.end.max(area.start + px(4.0))))
        };
        let first_shown = self.changes.partition_point(|change| {
            click_area(change).is_some_and(|(_, bottom)| bottom <= px(0.0))
        });
        let shown = self.changes.iter().enumerate().skip(first_shown);
        shown
            .map_while(|(change, marked)| {
                let (top, bottom) = click_area(marked)?;
                (top < input.size.height).then(|| {
                    div()
                        .id(("change-mark", change))
                        .debug_selector(move || format!("change-mark-{change}"))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!(
                            "Show the change at line {}",
                            marked.line
                        )))
                        .absolute()
                        .left(left)
                        .top(top)
                        .w(px(MARK_HIT_WIDTH_PX))
                        .h(bottom - top)
                        .cursor_pointer()
                        .block_mouse_except_scroll()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.toggle_change(change, window, cx);
                        }))
                        .into_any_element()
                })
            })
            .collect()
    }
}
