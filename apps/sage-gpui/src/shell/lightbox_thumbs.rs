//! Thumbnail strip and image decoder helper for `LightboxView`.

use std::sync::Arc;

use gpui::{
    AnyElement, Entity, Image, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, px,
};
use gpui_component::h_flex;

use crate::agent::chat_pane::{decode_data_url_image, decode_workspace_image};
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

pub(super) fn decode_lightbox_item(
    item: &LightboxImageItem,
    snap: &WorkbenchState,
) -> Option<Arc<Image>> {
    item.decoded
        .clone()
        .or_else(|| item.data_url.as_deref().and_then(decode_data_url_image))
        .or_else(|| {
            let pid = snap.active_project.as_ref()?.id.as_str();
            decode_workspace_image(snap, pid, item.resource.as_ref()?)
        })
}

pub(super) fn render_lightbox_thumbs(
    images: &[LightboxImageItem],
    cur: usize,
    current_decoded: Option<&Arc<Image>>,
    state: &Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let mut thumbs = h_flex()
        .id("lb-thumbs-strip")
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .pt(px(2.0))
        .overflow_x_scroll();
    for (i, item) in images.iter().enumerate() {
        let (on, st) = (i == cur, state.clone());
        let mini: AnyElement = if let Some(ri) = item.render_image.as_ref() {
            img(ImageSource::Render(ri.clone()))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else if let Some(im) = item
            .decoded
            .as_ref()
            .or_else(|| (i == cur).then_some(current_decoded).flatten())
        {
            img(ImageSource::Image(im.clone()))
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            div().size_full().bg(p.row_hover).into_any_element()
        };
        let thumb = div()
            .id(SharedString::from(format!("lb-thumb-{i}")))
            .w(px(64.0))
            .h(px(40.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .overflow_hidden()
            .cursor_pointer()
            .border_1()
            .border_color(if on { p.accent } else { p.hairline })
            .opacity(if on { 1.0 } else { 0.55 })
            .hover(|d| d.opacity(1.0));
        thumbs = thumbs.child(
            thumb
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        if let Some(a) = s.lightbox.as_mut() {
                            a.active_index = i;
                            cx.notify();
                        }
                    });
                })
                .child(mini),
        );
    }
    thumbs.into_any_element()
}
