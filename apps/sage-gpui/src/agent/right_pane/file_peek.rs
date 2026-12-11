//! Read-only file peek (`R06`) for Agent Mode right pane.

use gpui::{
    AnyElement, ClipboardItem, Context, ImageSource, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, StatefulInteractiveElement, Styled, div, img, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Icon, IconName, h_flex, v_flex};
use sage_domain::resource::ResourceRef;

use crate::editor::image_tab::{
    format_byte_size, image_format_for_path, image_format_label, render_checkerboard_backdrop,
};
use crate::theme::SagePalette;

use super::{AgentRightPane, FilePeekContent, LoadedImagePeek, empty_state, icon_btn, notice_row};

const MAX_PREVIEW_LINES: usize = 600;

pub(super) fn render_file_peek(
    pane: &AgentRightPane,
    resource: Option<&ResourceRef>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let Some(res) = resource else {
        return empty_state(IconName::File, "Select a file to preview read-only.", p)
            .into_any_element();
    };
    let mono = cx.theme().mono_font_family.clone();
    let path_copy = res.relative_path.clone();
    let open_res = res.clone();
    let copy_st = pane.state.clone();
    let open_st = pane.state.clone();
    let refreshing = pane.is_file_loading() && pane.file_cache.is_some();
    let is_image = image_format_for_path(&res.relative_path).is_some();

    let header = h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            Icon::new(if is_image {
                IconName::File
            } else {
                IconName::FileText
            })
            .size(px(13.0))
            .text_color(p.accent_hover),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(mono.clone())
                .text_size(px(11.5))
                .text_color(p.text_secondary)
                .child(res.relative_path.clone()),
        )
        .when(refreshing, |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child("Refreshing…"),
            )
        })
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(7.0))
                .gap(px(4.0))
                .rounded(px(6.0))
                .bg(p.fill_soft)
                .items_center()
                .child(
                    Icon::new(IconName::Info)
                        .size(px(11.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child("Read-only"),
                ),
        )
        .child(
            icon_btn(
                "rp-file-copy",
                IconName::Copy,
                13.0,
                p.text_secondary,
                p.row_hover,
            )
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
                copy_st.update(cx, |s, cx| {
                    s.push_toast("Copied relative file path.", false);
                    cx.notify();
                });
            }),
        )
        .child(
            div()
                .id("rp-file-open-editor")
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(p.fill_soft)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(12.0))
                .text_color(p.text_primary)
                .hover(|h| h.bg(p.row_selected))
                .on_click(move |_, _, cx| {
                    open_st.update(cx, |s, cx| s.open_file_tab(open_res.clone(), cx));
                })
                .child("Open in Editor"),
        );

    if let Some(Ok(FilePeekContent::Image(peek))) = pane.file_cache.as_ref().map(|(_, r)| r) {
        return v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .child(render_image_peek(peek, p))
            .into_any_element();
    }

    let mut lines: Vec<AnyElement> = Vec::new();
    match pane.file_cache.as_ref().map(|(_, r)| r) {
        Some(Ok(FilePeekContent::Text(text))) => {
            let total = text.lines().count();
            for (idx, line) in text.lines().take(MAX_PREVIEW_LINES).enumerate() {
                lines.push(
                    h_flex()
                        .w_full()
                        .pr(px(12.0))
                        .font_family(mono.clone())
                        .text_size(px(11.5))
                        .line_height(px(20.0))
                        .child(
                            div()
                                .w(px(38.0))
                                .pr(px(12.0))
                                .flex_shrink_0()
                                .text_right()
                                .text_color(p.text_dim)
                                .child((idx + 1).to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text_body)
                                .child(line.to_owned()),
                        )
                        .into_any_element(),
                );
            }
            if total > MAX_PREVIEW_LINES {
                let msg = format!(
                    "Showing first {MAX_PREVIEW_LINES} of {total} lines · Open in Editor for full."
                );
                lines.push(notice_row(&msg, p));
            }
        }
        Some(Ok(FilePeekContent::Image(_))) => {}
        Some(Err(err)) => lines.push(notice_row(&format!("Unable to read file: {err}"), p)),
        None => lines.push(notice_row(
            if is_image {
                "Loading image preview..."
            } else {
                "Loading file preview..."
            },
            p,
        )),
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(header)
        .child(
            v_flex()
                .id("rp-file-peek-scroll")
                .flex_1()
                .min_h_0()
                .py(px(8.0))
                .overflow_y_scrollbar()
                .children(lines),
        )
        .into_any_element()
}

fn render_image_peek(peek: &LoadedImagePeek, p: &SagePalette) -> AnyElement {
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
