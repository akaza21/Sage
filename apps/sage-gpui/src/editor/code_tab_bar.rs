//! Code editor toolbar, conflict recovery & revert banners, O(N) Git gutter computation,
//! and file-language helpers for `CodeTabView`.

use std::ops::Range;
use std::path::Path;

use gpui::{AnyElement, Context, div, prelude::*, px, relative};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, GutterDecoration};
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex};
use sage_domain::editor::FileDiff;
use sage_workbench_store::{EditorSettings, EditorValue};

use crate::theme::SagePalette;

use super::code_tab::CodeTabView;

pub(super) fn render_toolbar(
    view: &CodeTabView,
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    let is_dirty = view.dirty;
    let disabled = !is_dirty || view.load_error.is_some() || view.saving;

    h_flex()
        .h(px(36.0))
        .w_full()
        .px_3()
        .justify_between()
        .gap_2()
        .bg(palette.card)
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(view.resource.relative_path.clone()),
                )
                .when(is_dirty, |this| {
                    this.child(div().size(px(7.0)).rounded_full().bg(palette.warning))
                })
                .child(
                    div()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(palette.row_selected)
                        .text_xs()
                        .text_color(palette.text_muted)
                        .flex_shrink_0()
                        .child(view.language),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new(("code-find", eid))
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(IconName::Search)
                        .tooltip("Find & Replace (Ctrl+F)")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_find(cx))),
                )
                .child(
                    Button::new(("code-goto", eid))
                        .xsmall()
                        .ghost()
                        .compact()
                        .label("Line")
                        .tooltip("Go to Line (Ctrl+G)")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_goto(cx))),
                )
                .child({
                    let btn = Button::new(("code-save", eid))
                        .xsmall()
                        .label(if view.saving { "Saving…" } else { "Save" })
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.save(false, cx)));
                    if !disabled {
                        btn.primary()
                    } else {
                        btn.ghost()
                    }
                })
                .child(
                    Button::new(("code-revert", eid))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Undo2)
                        .label("Revert")
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.request_revert(cx))),
                )
                .child(
                    Button::new(("code-diff", eid))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Replace)
                        .label("Diff")
                        .on_click(cx.listener(|this, _, _, cx| this.open_diff(cx))),
                ),
        )
        .into_any_element()
}

pub(super) fn render_code_body(view: &CodeTabView, palette: SagePalette) -> AnyElement {
    if let Some(err) = &view.load_error {
        div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .max_w(px(460.0))
                    .p_4()
                    .rounded_md()
                    .bg(palette.danger_surface)
                    .border_1()
                    .border_color(palette.danger)
                    .text_sm()
                    .text_color(palette.text_primary)
                    .child(format!("Unable to open file: {err}")),
            )
            .into_any_element()
    } else if view.loading {
        div()
            .flex_1()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(palette.text_muted)
            .child("Opening document…")
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(palette.card)
            .child(
                Editor::new(&view.editor)
                    .bordered(false)
                    .text_size(px(view.editor_font_size))
                    .h(relative(1.0))
                    .w_full(),
            )
            .into_any_element()
    }
}

pub(super) fn render_conflict_banner(
    msg: String,
    can_overwrite: bool,
    saving: bool,
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    h_flex()
        .px_3()
        .py_1p5()
        .justify_between()
        .gap_2()
        .bg(palette.danger_surface)
        .border_b_1()
        .border_color(palette.danger)
        .child(div().text_xs().text_color(palette.text_primary).child(msg))
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .when(can_overwrite, |r| {
                    r.child(
                        Button::new(("code-overwrite-disk", eid))
                            .xsmall()
                            .primary()
                            .disabled(saving)
                            .label(if saving {
                                "Overwriting…"
                            } else {
                                "Keep mine (Overwrite)"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overwrite_on_conflict(cx);
                            })),
                    )
                })
                .child(
                    Button::new(("code-reload-disk", eid))
                        .xsmall()
                        .ghost()
                        .disabled(saving)
                        .label("Reload from disk")
                        .on_click(cx.listener(|this, _, _, cx| this.reload_from_disk(false, cx))),
                ),
        )
        .into_any_element()
}

pub(super) fn render_revert_confirm_banner(
    palette: SagePalette,
    cx: &mut Context<CodeTabView>,
) -> AnyElement {
    let eid = cx.entity_id();
    h_flex()
        .px_3()
        .py_1p5()
        .justify_between()
        .gap_2()
        .bg(palette.danger_surface)
        .border_b_1()
        .border_color(palette.danger)
        .child(
            div()
                .text_xs()
                .text_color(palette.text_primary)
                .child("Discard unsaved edits and revert to disk?"),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new(("code-revert-confirm", eid))
                        .xsmall()
                        .danger()
                        .label("Discard & Revert")
                        .on_click(cx.listener(|this, _, _, cx| this.reload_from_disk(false, cx))),
                )
                .child(
                    Button::new(("code-revert-cancel", eid))
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_revert(cx))),
                ),
        )
        .into_any_element()
}

/// Computes Git gutter decorations in a single O(N) pass over `content` line offsets.
pub(super) fn compute_gutter_decorations(
    content: &str,
    diff: &FileDiff,
    palette: SagePalette,
) -> Vec<GutterDecoration> {
    let line_ranges = build_line_ranges(content);
    let lookup = |one_based: usize| -> Option<Range<usize>> {
        let idx = one_based.saturating_sub(1);
        line_ranges.get(idx).cloned()
    };
    let mut out = Vec::new();
    for hunk in &diff.hunks {
        let mut idx = 0;
        while idx < hunk.lines.len() {
            if hunk.lines[idx].kind == "removed" {
                let rem_start = idx;
                while idx < hunk.lines.len() && hunk.lines[idx].kind == "removed" {
                    idx += 1;
                }
                let add_start = idx;
                while idx < hunk.lines.len() && hunk.lines[idx].kind == "added" {
                    idx += 1;
                }
                let adds = &hunk.lines[add_start..idx];
                if adds.is_empty() {
                    let anchor = hunk.lines.get(idx).and_then(|l| l.new_line).unwrap_or(1);
                    if let Some(r) = lookup(anchor as usize) {
                        out.push(
                            GutterDecoration::new(r.start..r.start).with_color(palette.danger),
                        );
                    }
                } else {
                    let paired = (add_start - rem_start).min(adds.len());
                    for (offset, line) in adds.iter().enumerate() {
                        let color = if offset < paired {
                            palette.accent
                        } else {
                            palette.success
                        };
                        if let Some(ln) = line.new_line
                            && let Some(r) = lookup(ln as usize)
                        {
                            out.push(GutterDecoration::new(r).with_color(color));
                        }
                    }
                }
            } else if hunk.lines[idx].kind == "added" {
                if let Some(ln) = hunk.lines[idx].new_line
                    && let Some(r) = lookup(ln as usize)
                {
                    out.push(GutterDecoration::new(r).with_color(palette.success));
                }
                idx += 1;
            } else {
                idx += 1;
            }
        }
    }
    out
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

pub(super) fn infer_language(relative_path: &str) -> &'static str {
    let ext = Path::new(relative_path)
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => "rust",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("json" | "jsonc") => "json",
        Some("toml") => "toml",
        Some("md" | "mdx" | "markdown") => "markdown",
        Some("css" | "scss") => "css",
        Some("html" | "htm" | "xml" | "svg") => "html",
        Some("py" | "pyi") => "python",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("yml" | "yaml") => "yaml",
        Some("go") => "go",
        Some("sql") => "sql",
        _ => "text",
    }
}

pub(super) fn file_basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub(super) fn read_editor_prefs(settings: &EditorSettings) -> (f32, usize, bool, bool, bool, bool) {
    let font_size = match settings.get("editor.fontSize") {
        Some(EditorValue::Int(v)) => (*v as f32).clamp(11.0, 24.0),
        _ => 13.0,
    };
    let tab_size = match settings.get("editor.tabSize") {
        Some(EditorValue::Int(v)) => (*v).clamp(2, 8) as usize,
        _ => 2,
    };
    let bool_val = |key: &str, def: bool| match settings.get(key) {
        Some(EditorValue::Bool(v)) => *v,
        _ => def,
    };
    (
        font_size,
        tab_size,
        bool_val("editor.insertSpaces", true),
        bool_val("editor.wordWrap", false),
        bool_val("editor.lineNumbers", true),
        bool_val("editor.indentGuides", true),
    )
}
