//! Generic `DiffHost` rendering helpers and shared diff type aliases used by both Editor Diff
//! tabs and the Agent right-pane Changes diff (zero coupling to `DiffTabView` or `EditorView`).

use std::ops::Range;

use gpui::{
    AnyElement, Div, Entity, HighlightStyle, Hsla, SharedString, StyledText, combine_highlights,
    div, prelude::*, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::editor::FileDiff;

use crate::runtime::ChatTurn;
use crate::theme::{SagePalette, ui_px};
use crate::ui::copy_and_toast;

use super::comment_box::with_open_comment;
use super::diff_model::{DiffLineKind, MAX_DIFF_RENDER_LINE_CHARS};
use super::diff_surface::DiffHost;

pub const CHANGE_BUTTONS_SPACE_PX: f32 = 64.0;
pub const CHANGE_BUTTONS_GROUP: &str = "diff-change-buttons";
pub const TRUNCATED_LINE_SUFFIX: &str = "… (line truncated)";

pub type ReviewedChat = (String, Option<ChatTurn>);

pub(crate) fn render_fold_row<V: DiffHost>(
    ent: &Entity<V>,
    first_line: u32,
    hidden: usize,
    palette: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    let label = SharedString::from(format!("{hidden} hidden lines"));
    h_flex()
        .id(("diff-fold", first_line))
        .debug_selector(move || format!("diff-fold-{first_line}"))
        .role(gpui::Role::Button)
        .aria_label(format!("Show {hidden} hidden lines"))
        .tab_index(0)
        .w_full()
        .h(px(24.0))
        .my(px(2.0))
        .pl(px(30.0))
        .gap(px(8.0))
        .border_1()
        .border_color(palette.surface_elevated)
        .bg(palette.surface_elevated)
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .cursor_pointer()
        .hover(move |row| row.text_color(palette.text_primary))
        .focus_visible(move |row| row.border_color(palette.accent))
        .on_click(move |_, window, cx| {
            ent.update(cx, |view, cx| view.open_fold(first_line, window, cx));
        })
        .child(Icon::new(AssetIcon::UnfoldVertical).size(px(12.0)))
        .child(label)
        .into_any_element()
}

pub fn render_change_mark<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    row_idx: usize,
    palette: SagePalette,
) -> Vec<AnyElement> {
    let surface = host.diff_surface();
    let Some(changes) = surface.prepared.as_ref().map(|p| &p.changes) else {
        return Vec::new();
    };
    let change_ix = changes.partition_point(|change| change.rows.end <= row_idx);
    let Some(change) = changes.get(change_ix).filter(|c| c.rows.contains(&row_idx)) else {
        return Vec::new();
    };
    let is_current = surface.current_change == Some(change_ix);
    let mut parts = Vec::new();
    if is_current {
        parts.push(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(3.0))
                .bg(palette.accent)
                .into_any_element(),
        );
    }
    if change.rows.start == row_idx
        && let Some(buttons) = host.change_buttons(change_ix, ent, palette)
    {
        parts.push(buttons);
    }
    parts
}

pub fn clip_diff_display_text(text: &SharedString) -> (SharedString, usize, Option<Range<usize>>) {
    if text.len() <= MAX_DIFF_RENDER_LINE_CHARS {
        return (text.clone(), text.len(), None);
    }
    let Some((cut, _)) = text.char_indices().nth(MAX_DIFF_RENDER_LINE_CHARS) else {
        return (text.clone(), text.len(), None);
    };
    let mut out = String::with_capacity(cut + TRUNCATED_LINE_SUFFIX.len());
    out.push_str(&text[..cut]);
    out.push_str(TRUNCATED_LINE_SUFFIX);
    let suffix_range = cut..out.len();
    (SharedString::from(out), cut, Some(suffix_range))
}

/// Renders one line of code with its word emphasis and colors, without `.truncate()`, allowing
/// full horizontal scroll up to `MAX_DIFF_RENDER_LINE_CHARS`.
pub fn render_prepared_spans(
    text: &SharedString,
    spans: &[(bool, SharedString)],
    colors: &[(Range<usize>, HighlightStyle)],
    is_add: Option<bool>,
    palette: SagePalette,
) -> AnyElement {
    let emphasis = HighlightStyle {
        background_color: Some(match is_add {
            Some(true) => emphasis_bg(palette.success),
            Some(false) => emphasis_bg(palette.danger),
            None => palette.fill_soft,
        }),
        ..Default::default()
    };
    let (display, limit_bytes, suffix_range) = clip_diff_display_text(text);
    let mut end = 0;
    let emphasized = spans.iter().filter_map(|(emphasized, part)| {
        let start = end;
        end += part.len();
        (*emphasized && start < limit_bytes).then(|| {
            let hi = end.min(limit_bytes);
            let hi = if text.is_char_boundary(hi) {
                hi
            } else {
                limit_bytes
            };
            (start..hi, emphasis)
        })
    });
    let clamped_colors = colors.iter().filter_map(|(range, style)| {
        (range.start < limit_bytes)
            .then(|| {
                let lo = if text.is_char_boundary(range.start) {
                    range.start
                } else {
                    0
                };
                let hi = range.end.min(limit_bytes);
                let hi = if text.is_char_boundary(hi) {
                    hi
                } else {
                    limit_bytes
                };
                (lo..hi, *style)
            })
            .filter(|(r, _)| !r.is_empty())
    });
    let suffix_hl = suffix_range.map(|range| {
        (
            range,
            HighlightStyle {
                color: Some(palette.text_muted),
                ..Default::default()
            },
        )
    });
    div()
        .flex_1()
        .min_w_0()
        .px_2()
        .text_color(palette.text_body)
        .child(
            StyledText::new(display)
                .with_highlights(combine_highlights(emphasized, clamped_colors).chain(suffix_hl)),
        )
        .into_any_element()
}

fn emphasis_bg(base: Hsla) -> Hsla {
    Hsla { a: 0.28, ..base }
}

pub fn copy_line_chip<V: DiffHost>(
    id: (&'static str, usize),
    text: String,
    right: f32,
    line_height_px: f32,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    let chip_lh = (line_height_px - 4.0).clamp(12.0, 24.0);
    div()
        .id(SharedString::from(format!("{}-cpy-{}", id.0, id.1)))
        .px_1p5()
        .mr(px(right))
        .my(px(2.0))
        .rounded(px(4.0))
        .bg(p.fill_soft)
        .text_size(ui_px(10.0))
        .line_height(px(chip_lh))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .flex_shrink_0()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let state = ent.read(cx).workbench().clone();
            copy_and_toast(&state, text.clone(), "Copied diff line.", cx);
        })
        .child("Copy")
        .into_any_element()
}

pub fn change_sign(kind: DiffLineKind, palette: SagePalette) -> AnyElement {
    let (sign, color) = match kind {
        DiffLineKind::Added => ("+", palette.success),
        DiffLineKind::Removed => ("-", palette.danger),
        DiffLineKind::Context => ("", palette.text_muted),
    };
    div()
        .w(px(24.0))
        .text_center()
        .text_color(color)
        .flex_shrink_0()
        .child(sign)
        .into_any_element()
}

pub fn render_patch_notice<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    patch: Option<&Result<std::sync::Arc<super::diff_patch::PreparedPatch>, String>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let (message, is_error) = match patch {
        None => {
            let id = format!("diff-skeleton-{}", ent.entity_id());
            let skeleton = crate::loading::render_list_skeleton(id, 6, palette, true);
            return Some(
                div()
                    .flex_1()
                    .size_full()
                    .p(px(16.0))
                    .child(skeleton)
                    .into_any_element(),
            );
        }
        Some(Err(err)) => (format!("Could not load diff: {err}"), true),
        Some(Ok(p)) if p.file_diff().binary => {
            ("Binary file — inline diff unavailable.".to_owned(), false)
        }
        Some(Ok(p)) if p.file_diff().hunks.is_empty() => (empty_msg.to_owned(), false),
        Some(Ok(_)) => return None,
    };
    Some(with_open_comment(
        host,
        ent,
        empty_notice(message, palette, is_error),
        palette,
    ))
}

pub fn render_diff_notice<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    diff: Option<&Result<FileDiff, String>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let (message, is_error) = match diff {
        None => {
            let id = format!("diff-skeleton-{}", ent.entity_id());
            let skeleton = crate::loading::render_list_skeleton(id, 6, palette, true);
            return Some(
                div()
                    .flex_1()
                    .size_full()
                    .p(px(16.0))
                    .child(skeleton)
                    .into_any_element(),
            );
        }
        Some(Err(err)) => (format!("Could not load diff: {err}"), true),
        Some(Ok(d)) if d.binary => ("Binary file — inline diff unavailable.".to_owned(), false),
        Some(Ok(d)) if d.hunks.is_empty() => (empty_msg.to_owned(), false),
        Some(Ok(_)) => return None,
    };
    Some(with_open_comment(
        host,
        ent,
        empty_notice(message, palette, is_error),
        palette,
    ))
}

pub fn line_num(num: Option<u32>, width: f32, border_right: bool, palette: SagePalette) -> Div {
    div()
        .w(px(width))
        .pr_2()
        .text_right()
        .text_color(palette.text_dim)
        .flex_shrink_0()
        .when(border_right, |d| {
            d.border_r_1().border_color(palette.hairline)
        })
        .child(num.map_or_else(String::new, |n| n.to_string()))
}

pub fn empty_notice(message: String, palette: SagePalette, is_error: bool) -> AnyElement {
    let (bg, border, fg) = if is_error {
        (palette.danger_surface, palette.danger, palette.text_primary)
    } else {
        (palette.subcard, palette.hairline, palette.text_secondary)
    };
    div()
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .bg(palette.card)
        .child(
            div()
                .px_4()
                .py_3()
                .rounded(gpui::px(8.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .text_size(ui_px(12.0))
                .text_color(fg)
                .child(message),
        )
        .into_any_element()
}

pub fn section_row(
    text: &SharedString,
    color: Hsla,
    mono: Option<&SharedString>,
    p: SagePalette,
) -> AnyElement {
    div()
        .w_full()
        .px_3()
        .py_1()
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .when_some(mono, |d, font| d.border_t_1().font_family(font.clone()))
        .text_xs()
        .text_color(color)
        .child(text.clone())
        .into_any_element()
}
