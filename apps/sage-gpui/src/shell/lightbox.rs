//! Full-window Image Lightbox overlay for viewed images in transcripts:
//! Prev/Next buttons, Left/Right arrow keys, `Esc` / scrim click close, and mini-thumbnail strip.

use std::sync::Arc;

use gpui::{
    AnyElement, ClipboardItem, Entity, FontWeight, Image, ImageSource, InteractiveElement as _,
    IntoElement, MouseButton, ObjectFit, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, div, hsla, img,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::{decode_data_url_image, decode_workspace_image};
use crate::state::{ImageLightboxState, LightboxImageItem, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

fn decode_lightbox_item(item: &LightboxImageItem, snap: &WorkbenchState) -> Option<Arc<Image>> {
    if let Some(cached) = item.decoded.as_ref() {
        return Some(cached.clone());
    }
    if let Some(url) = item.data_url.as_deref() {
        return decode_data_url_image(url);
    }
    let res = item.resource.as_ref()?;
    let pid = snap.active_project.as_ref().map(|p| p.id.as_str())?;
    decode_workspace_image(snap, pid, res)
}

pub(super) fn render_image_lightbox(
    lb: &ImageLightboxState,
    snap: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> AnyElement {
    let len = lb.images.len();
    if len == 0 {
        return div().into_any_element();
    }
    let cur = lb.active_index % len;
    let current = &lb.images[cur];
    let current_decoded = if current.render_image.is_some() {
        None
    } else {
        decode_lightbox_item(current, snap)
    };

    let full_el: AnyElement = if let Some(ref ri) = current.render_image {
        img(ImageSource::Render(ri.clone()))
            .w(px(1020.0))
            .max_w_full()
            .h(px(540.0))
            .max_h(relative(1.0))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else if let Some(ref image) = current_decoded {
        img(ImageSource::Image(image.clone()))
            .w(px(940.0))
            .max_w_full()
            .h(px(520.0))
            .max_h(relative(1.0))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        v_flex()
            .w(px(860.0))
            .max_w_full()
            .h(px(380.0))
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                Icon::new(AssetIcon::Images)
                    .size(px(28.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(palette.text_muted)
                    .child(current.label.clone()),
            )
            .into_any_element()
    };

    let mut thumbs = h_flex()
        .id("lb-thumbs-strip")
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .pt(px(4.0))
        .overflow_x_scroll();
    for (i, item) in lb.images.iter().enumerate() {
        let on = i == cur;
        let st = state.clone();
        let mini: AnyElement = if let Some(ri) = item.render_image.as_ref() {
            img(ImageSource::Render(ri.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else if let Some(image) = item
            .decoded
            .as_ref()
            .or_else(|| (i == cur).then_some(current_decoded.as_ref()).flatten())
        {
            img(ImageSource::Image(image.clone()))
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            div().size_full().bg(palette.row_hover).into_any_element()
        };
        thumbs = thumbs.child(
            div()
                .id(SharedString::from(format!("lb-thumb-{i}")))
                .w(px(68.0))
                .h(px(42.0))
                .flex_shrink_0()
                .rounded(px(6.0))
                .overflow_hidden()
                .cursor_pointer()
                .border_1()
                .border_color(if on { palette.accent } else { palette.hairline })
                .opacity(if on { 1.0 } else { 0.55 })
                .hover(|d| d.opacity(1.0))
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        if let Some(active) = s.lightbox.as_mut() {
                            active.active_index = i;
                            cx.notify();
                        }
                    });
                })
                .child(mini),
        );
    }

    let (prev_st, next_st, close_st, scrim_st, copy_st, art_st) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );
    let diagram_src = current.diagram_source.clone();
    let hover = palette.row_hover;

    let modal = v_flex()
        .w(px(1060.0))
        .max_w(relative(0.94))
        .max_h(relative(0.88))
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(14.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(8.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Images)
                        .size(px(15.0))
                        .flex_shrink_0()
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .max_w(px(260.0))
                        .truncate()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(current.label.clone()),
                )
                .when(!current.caption.trim().is_empty(), |r| {
                    r.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(palette.text_dim)
                            .child("·"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(current.caption.clone()),
                    )
                })
                .when(current.caption.trim().is_empty(), |r| {
                    r.child(div().flex_1())
                })
                .when_some(diagram_src, |row, src| {
                    let c_st = copy_st.clone();
                    let a_st = art_st.clone();
                    row.child(
                        h_flex()
                            .id("lb-copy-source")
                            .h(px(24.0))
                            .px(px(8.0))
                            .gap(px(5.0))
                            .items_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(11.5))
                            .text_color(palette.text_secondary)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(src.clone()));
                                c_st.update(cx, |s, cx| {
                                    s.push_toast("Copied diagram source", false);
                                    cx.notify();
                                });
                            })
                            .child(
                                Icon::new(IconName::Copy)
                                    .size(px(12.0))
                                    .text_color(palette.text_muted),
                            )
                            .child("Copy source"),
                    )
                    .child(
                        h_flex()
                            .id("lb-open-artifacts")
                            .h(px(24.0))
                            .px(px(8.0))
                            .gap(px(5.0))
                            .items_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(11.5))
                            .text_color(palette.text_secondary)
                            .on_click(move |_, _, cx| {
                                a_st.update(cx, |s, cx| {
                                    s.close_lightbox(cx);
                                    s.open_right_pane_lens(RightPaneLens::Artifacts, cx);
                                });
                            })
                            .child("Artifacts"),
                    )
                })
                .when(len > 1, |row| {
                    row.child(
                        div()
                            .px(px(6.0))
                            .h(px(18.0))
                            .rounded(px(5.0))
                            .bg(palette.row_hover)
                            .border_1()
                            .border_color(palette.hairline)
                            .flex()
                            .items_center()
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .child(format!("{} / {len}", cur + 1)),
                    )
                })
                .when(len > 1, |row| {
                    row.child(
                        h_flex()
                            .id("lb-prev")
                            .size(px(26.0))
                            .rounded(px(6.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                prev_st.update(cx, |s, cx| s.step_lightbox(-1, cx));
                            })
                            .child(
                                Icon::new(IconName::ArrowLeft)
                                    .size(px(13.0))
                                    .text_color(palette.text_secondary),
                            ),
                    )
                    .child(
                        h_flex()
                            .id("lb-next")
                            .size(px(26.0))
                            .rounded(px(6.0))
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(move |_, _, cx| {
                                next_st.update(cx, |s, cx| s.step_lightbox(1, cx));
                            })
                            .child(
                                Icon::new(IconName::ArrowRight)
                                    .size(px(13.0))
                                    .text_color(palette.text_secondary),
                            ),
                    )
                })
                .child(
                    h_flex()
                        .id("lb-close")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            close_st.update(cx, |s, cx| s.close_lightbox(cx));
                        })
                        .child(
                            Icon::new(IconName::Close)
                                .size(px(13.0))
                                .text_color(palette.text_secondary),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .flex_1()
                .min_h_0()
                .rounded(px(9.0))
                .overflow_hidden()
                .bg(palette.window)
                .border_1()
                .border_color(palette.hairline)
                .flex()
                .items_center()
                .justify_center()
                .child(full_el),
        )
        .when(len > 1, |m| m.child(thumbs));

    div()
        .id("image-lightbox-scrim")
        .absolute()
        .inset_0()
        .bg(hsla(0.0, 0.0, 0.0, 0.72))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            scrim_st.update(cx, |s, cx| s.close_lightbox(cx));
        })
        .child(modal)
        .into_any_element()
}
