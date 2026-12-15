//! Thumbnail strip and image decoder helper for `LightboxView`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Entity, Image, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, px,
};
use gpui_component::h_flex;

use crate::agent::chat_pane::{decode_data_url_image, decode_workspace_image};
use crate::popover::BoundsCell;
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct LightboxKeyTrack {
    pub active_key: (usize, String),
    pub hi_res_requested: Option<(usize, String, bool)>,
    pub menu_open: bool,
    pub modal_bounds: BoundsCell,
    pub more_btn_bounds: BoundsCell,
}

impl Default for LightboxKeyTrack {
    fn default() -> Self {
        Self {
            active_key: (0, String::new()),
            hi_res_requested: None,
            menu_open: false,
            modal_bounds: Rc::new(Cell::new(None)),
            more_btn_bounds: Rc::new(Cell::new(None)),
        }
    }
}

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

pub(super) struct LightboxMenuCtx<'a> {
    pub current: &'a LightboxImageItem,
    pub decoded: Option<&'a Arc<Image>>,
    pub track: &'a Entity<LightboxKeyTrack>,
    pub state: &'a Entity<WorkbenchState>,
    pub palette: SagePalette,
}

/// Renders the shared minimal `…` popover menu inside the Lightbox header (reusing
/// `popover_menu_row` and `diagram_menu_pill` for visual parity with inline diagrams).
pub(super) fn render_lightbox_more_popover(
    ctx: LightboxMenuCtx<'_>,
    window: &gpui::Window,
    cx: &mut gpui::App,
) -> AnyElement {
    use gpui::prelude::FluentBuilder as _;
    use gpui_component::IconName;

    use crate::mermaid::export::{export_diagram_png, export_raw_bytes, sanitize_filename_stem};
    use crate::mermaid::{DiagramDownloadRowSpec, copy_toast, render_diagram_download_row};
    use crate::popover::{
        PopoverPlacement, anchor_from_button_bounds, clamp_popover_rect, popover_menu_row,
        popover_surface, render_anchored_popover,
    };
    use crate::state::{PendingArtifactFocus, RightPaneLens};

    let (current, decoded, track, state, p) =
        (ctx.current, ctx.decoded, ctx.track, ctx.state, ctx.palette);
    let (container_origin, btn_bounds) = {
        let t = track.read(cx);
        let origin = t
            .modal_bounds
            .get()
            .map(|b| (f32::from(b.origin.x), f32::from(b.origin.y)))
            .unwrap_or((0.0, 0.0));
        (origin, t.more_btn_bounds.clone())
    };
    let anchor = anchor_from_button_bounds(&btn_bounds, window.mouse_position());
    let vp = window.viewport_size();
    let is_diagram = current.diagram_source.is_some();
    let pos = clamp_popover_rect(PopoverPlacement {
        anchor,
        width: 224.0,
        height: if is_diagram { 114.0 } else { 78.0 },
        viewport_w: f32::from(vp.width),
        viewport_h: f32::from(vp.height),
        container_origin,
        min_left: 4.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 4.0,
        gap_below: 4.0,
    });
    let close_menu = |t: &Entity<LightboxKeyTrack>, cx: &mut gpui::App| {
        t.update(cx, |s, cx| {
            s.menu_open = false;
            cx.notify();
        });
    };

    let copy_payload = current
        .diagram_source
        .as_ref()
        .map(|(s, _)| s.clone())
        .or_else(|| current.data_url.clone())
        .unwrap_or_else(|| current.label.clone());
    let (copy_label, copy_msg) = if is_diagram {
        ("Copy as code", "Copied diagram source")
    } else {
        ("Copy image reference", "Copied image reference")
    };
    let (copy_st, copy_tr) = (state.clone(), track.clone());
    let copy_row = popover_menu_row("lb-m-copy", Some(IconName::Copy), copy_label, false, &p)
        .on_click(move |_, _, cx| {
            close_menu(&copy_tr, cx);
            copy_toast(copy_payload.clone(), copy_msg, copy_st.clone(), cx);
        });

    let stem = sanitize_filename_stem(&current.label);
    let download_row = if let Some((src, is_svg)) = current.diagram_source.clone() {
        let tr_dl = track.clone();
        Some(render_diagram_download_row(
            DiagramDownloadRowSpec {
                id_prefix: "lb-m".to_owned(),
                source: src,
                is_raw_svg: is_svg,
                stem,
                cached_png: current.render_image.clone(),
                scale_factor: window.scale_factor(),
            },
            state.clone(),
            p,
            std::rc::Rc::new(move |cx| close_menu(&tr_dl, cx)),
        ))
    } else if let Some(ri) = current.render_image.clone() {
        let (dl_st, dl_tr) = (state.clone(), track.clone());
        Some(
            popover_menu_row(
                "lb-m-download",
                Some(IconName::ArrowDown),
                "Download image",
                false,
                &p,
            )
            .on_click(move |_, _, cx| {
                close_menu(&dl_tr, cx);
                export_diagram_png(ri.clone(), &stem, dl_st.clone(), cx);
            }),
        )
    } else if let Some(img_arc) = decoded.cloned() {
        let (dl_st, dl_tr) = (state.clone(), track.clone());
        Some(
            popover_menu_row(
                "lb-m-download",
                Some(IconName::ArrowDown),
                "Download image",
                false,
                &p,
            )
            .on_click(move |_, _, cx| {
                close_menu(&dl_tr, cx);
                let name = format!("{stem}.{}", img_arc.format().extension());
                export_raw_bytes(img_arc.bytes().to_vec(), &name, "image", dl_st.clone(), cx);
            }),
        )
    } else {
        None
    };

    let art_row = current.diagram_source.as_ref().map(|(src, _)| {
        let (st_a, tr_a, src_a) = (state.clone(), track.clone(), src.clone());
        popover_menu_row(
            "lb-m-artifacts",
            Some(IconName::PanelRight),
            "Open in Artifacts",
            false,
            &p,
        )
        .on_click(move |_, _, cx| {
            close_menu(&tr_a, cx);
            let target = PendingArtifactFocus::DiagramSource(src_a.clone());
            st_a.update(cx, |s, cx| {
                let _ = s.close_lightbox(cx);
                s.open_artifact_in_right_pane(Some(target), cx);
                s.open_right_pane_lens(RightPaneLens::Artifacts, cx);
            });
        })
    });

    let card = popover_surface(&p)
        .w(px(224.0))
        .p(px(4.0))
        .child(copy_row)
        .when_some(download_row, |c, r| c.child(r))
        .when_some(art_row, |c, r| {
            c.child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline))
                .child(r)
        })
        .into_any_element();

    let tr_dismiss = track.clone();
    render_anchored_popover(
        "lb-more-menu",
        div().absolute().left(px(pos.left)).top(px(pos.top)),
        card,
        move |cx| {
            tr_dismiss.update(cx, |t, cx| {
                if std::mem::take(&mut t.menu_open) {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}
