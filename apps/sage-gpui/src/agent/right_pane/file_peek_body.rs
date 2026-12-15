//! File preview body renderers (`F3`): Markdown preview, syntax-highlighted code with wrap toggle,
//! image/safe-SVG viewer, binary/large "Can't preview" card, and safe external file launch.

use std::sync::Arc;

use gpui::{
    AnyElement, FontWeight, ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, Styled, StyledText, div, img, prelude::*, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::agent::chat_pane::selectable_md::{SelectableMarkdown, SelectionScope};
use crate::editor::image_tab::{
    format_byte_size, image_format_label, render_checkerboard_backdrop,
};
use crate::file_icons::render_file_icon;
use crate::mermaid::highlight::HighlightedLine;
use crate::mermaid::{
    MarkdownSegment, has_mermaid_blocks, render_diagram_canvas, split_mermaid_blocks,
};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::artifact_model::hash_artifact_text;
use super::file_peek_menus::{
    is_safe_external_open_path, trigger_external_open, trigger_reveal_in_folder,
};
use super::{AgentRightPane, LoadedImagePeek, notice_row, split_path};

pub(super) fn render_markdown_preview(
    res: &ResourceRef,
    raw: &str,
    pane: &AgentRightPane,
    p: &SagePalette,
) -> AnyElement {
    let hash = hash_artifact_text(raw);
    let (title, _) = split_path(&res.relative_path);
    let base_id = format!("rp-file-md-{}-{hash}", res.relative_path);
    let segs = (raw.contains("```") || raw.contains("<svg"))
        .then(|| split_mermaid_blocks(raw))
        .filter(|s| has_mermaid_blocks(s));
    let content: AnyElement = if let Some(segs) = segs {
        let mut body = v_flex().w_full().gap(px(10.0));
        for (idx, seg) in segs.into_iter().enumerate() {
            let child = match seg {
                MarkdownSegment::Prose(md) => SelectableMarkdown::new(
                    SharedString::from(format!("{base_id}-p{idx}")),
                    md,
                    SelectionScope::ArtifactPane,
                )
                .state(pane.state.clone())
                .into_any_element(),
                MarkdownSegment::Mermaid(src) => render_diagram_canvas(
                    format!("{base_id}-m{idx}"),
                    &src,
                    false,
                    title,
                    pane.state.clone(),
                    p,
                ),
                MarkdownSegment::Svg(src) => render_diagram_canvas(
                    format!("{base_id}-s{idx}"),
                    &src,
                    true,
                    title,
                    pane.state.clone(),
                    p,
                ),
            };
            body = body.child(child);
        }
        body.into_any_element()
    } else {
        SelectableMarkdown::new(
            SharedString::from(base_id),
            raw.to_owned(),
            SelectionScope::ArtifactPane,
        )
        .state(pane.state.clone())
        .into_any_element()
    };

    v_flex()
        .id("rp-file-md-scroll")
        .flex_1()
        .min_h_0()
        .w_full()
        .px(px(20.0))
        .py(px(16.0))
        .overflow_y_scrollbar()
        .child(content)
        .into_any_element()
}

pub(super) fn render_highlighted_source(
    lines: Arc<Vec<HighlightedLine>>,
    max_chars: usize,
    wrapped: bool,
    target_line: Option<usize>,
    scroll_handle: &gpui::UniformListScrollHandle,
    p: &SagePalette,
) -> AnyElement {
    let line_count = lines.len().max(1);
    let gutter_w = if line_count >= 1000 { 48.0 } else { 40.0 };
    let palette = *p;

    if wrapped {
        let mut rows = v_flex()
            .id("rp-file-peek-wrap-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .py(px(6.0))
            .overflow_y_scrollbar();
        for (idx, entry) in lines.iter().take(4_000).enumerate() {
            let styled = styled_code_line(entry);
            let highlighted_row = target_line == Some(idx + 1);
            rows = rows.child(
                h_flex()
                    .w_full()
                    .items_start()
                    .pr(px(12.0))
                    .when(highlighted_row, |r| r.bg(palette.row_selected))
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(12.0))
                    .line_height(px(20.0))
                    .child(
                        div()
                            .w(px(gutter_w))
                            .pr(px(12.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(if highlighted_row {
                                palette.accent_text
                            } else {
                                palette.text_dim
                            })
                            .child((idx + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(palette.text_body)
                            .child(styled),
                    ),
            );
        }
        return rows.into_any_element();
    }

    let min_w = (max_chars as f32 * 7.4 + gutter_w + 32.0).max(360.0);
    let list_el = uniform_list("rp-file-peek-list", line_count, move |range, _, _| {
        range
            .map(|idx| {
                let styled = lines
                    .get(idx)
                    .map(styled_code_line)
                    .unwrap_or_else(|| div().into_any_element());
                let highlighted_row = target_line == Some(idx + 1);
                h_flex()
                    .w_full()
                    .h(px(20.0))
                    .pr(px(12.0))
                    .when(highlighted_row, |r| r.bg(palette.row_selected))
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(12.0))
                    .line_height(px(20.0))
                    .child(
                        div()
                            .w(px(gutter_w))
                            .pr(px(12.0))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(if highlighted_row {
                                palette.accent_text
                            } else {
                                palette.text_dim
                            })
                            .child((idx + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .whitespace_nowrap()
                            .text_color(palette.text_body)
                            .child(styled),
                    )
                    .into_any_element()
            })
            .collect()
    })
    .track_scroll(scroll_handle)
    .size_full();

    crate::mermaid::highlight::axis_locked_hscroll_box(
        "rp-file-peek-hscroll",
        crate::mermaid::highlight::HScrollHeight::Fill,
        None,
        6.0,
        div()
            .min_w(px(min_w))
            .w_full()
            .h_full()
            .child(list_el)
            .into_any_element(),
    )
}

fn styled_code_line(entry: &HighlightedLine) -> AnyElement {
    if !entry.highlights.is_empty() {
        StyledText::new(entry.text.clone())
            .with_highlights(entry.highlights.clone())
            .into_any_element()
    } else {
        div().child(entry.text.clone()).into_any_element()
    }
}

pub(super) fn render_unpreviewable_card(
    res: &ResourceRef,
    reason: &str,
    byte_len: u64,
    pane: &AgentRightPane,
    p: &SagePalette,
) -> AnyElement {
    let (name, _) = split_path(&res.relative_path);
    let size_txt = format_byte_size(byte_len as usize);
    let st = pane.state.clone();
    let res_ext = res.clone();

    v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            v_flex()
                .w(px(320.0))
                .p(px(20.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(12.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline)
                .child(render_file_icon(&res.relative_path, 22.0, p))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child("Can't preview"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(format!("{name} · {size_txt}")),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(reason.to_owned()),
                )
                .child({
                    let safe_open = is_safe_external_open_path(&res.relative_path);
                    Button::new("rp-file-unpreviewable-ext")
                        .primary()
                        .small()
                        .icon(if safe_open {
                            IconName::ExternalLink
                        } else {
                            IconName::FolderOpen
                        })
                        .label(if safe_open {
                            "Open externally"
                        } else {
                            "Reveal in folder"
                        })
                        .on_click(move |_, _, cx| {
                            if safe_open {
                                trigger_external_open(&st, &res_ext, cx);
                            } else {
                                trigger_reveal_in_folder(&st, &res_ext, cx);
                            }
                        })
                }),
        )
        .into_any_element()
}

pub(super) fn render_image_peek(peek: &LoadedImagePeek, p: &SagePalette) -> AnyElement {
    let palette = *p;
    let dims = peek.dimensions.map(|(w, h)| format!("{w} × {h}"));
    let size_txt = format_byte_size(peek.byte_len);

    let viewport = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .relative()
        .overflow_hidden()
        .bg(p.window)
        .child(render_checkerboard_backdrop(palette))
        .child(
            h_flex()
                .relative()
                .size_full()
                .p(px(16.0))
                .justify_center()
                .child(
                    img(ImageSource::Render(peek.image.clone()))
                        .id("rp-file-peek-img")
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .with_fallback(move || {
                            notice_row("Unable to decode image preview.", &palette)
                        }),
                ),
        );

    let footer = h_flex()
        .h(px(30.0))
        .flex_shrink_0()
        .px(px(12.0))
        .gap(px(8.0))
        .bg(p.subcard)
        .border_t_1()
        .border_color(p.hairline)
        .child(
            div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(p.row_selected)
                .text_size(px(10.5))
                .text_color(p.text_secondary)
                .child(image_format_label(peek.format)),
        )
        .when_some(dims, |d, txt| {
            d.child(div().text_xs().text_color(p.text_muted).child(txt))
        })
        .child(div().text_xs().text_color(p.text_muted).child(size_txt));

    v_flex()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(viewport)
        .child(footer)
        .into_any_element()
}
