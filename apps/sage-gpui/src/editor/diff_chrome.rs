//! Stateless diff notice, empty-state, line-number gutter, and section header elements.

use std::sync::Arc;

use gpui::{AnyElement, Div, Entity, Hsla, SharedString, div, prelude::*, px};
use sage_domain::editor::FileDiff;

use crate::theme::{SagePalette, ui_px};

use super::comment_box::with_open_comment;
use super::diff_patch::PreparedPatch;
use super::diff_surface::DiffHost;

fn render_diff_notice_inner<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    state: Option<Result<(bool, bool), &str>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let (message, is_error) = match state {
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
        Some(Ok((true, _))) => ("Binary file — inline diff unavailable.".to_owned(), false),
        Some(Ok((false, true))) => (empty_msg.to_owned(), false),
        Some(Ok((false, false))) => return None,
    };
    Some(with_open_comment(
        host,
        ent,
        empty_notice(message, palette, is_error),
        palette,
    ))
}

pub(crate) fn render_diff_notice<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    diff: Option<&Result<FileDiff, String>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let state = diff.map(|res| {
        res.as_ref()
            .map(|d| (d.binary, d.hunks.is_empty()))
            .map_err(String::as_str)
    });
    render_diff_notice_inner(host, ent, state, empty_msg, palette)
}

pub(crate) fn render_patch_notice<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    patch: Option<&Result<Arc<PreparedPatch>, String>>,
    empty_msg: &'static str,
    palette: SagePalette,
) -> Option<AnyElement> {
    let state = patch.map(|res| {
        res.as_ref()
            .map(|p| {
                let d = p.file_diff();
                (d.binary, d.hunks.is_empty())
            })
            .map_err(String::as_str)
    });
    render_diff_notice_inner(host, ent, state, empty_msg, palette)
}

pub(super) fn line_num(
    num: Option<u32>,
    width: f32,
    border_right: bool,
    palette: SagePalette,
) -> Div {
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

pub(super) fn empty_notice(message: String, palette: SagePalette, is_error: bool) -> AnyElement {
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

pub(super) fn section_row(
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
