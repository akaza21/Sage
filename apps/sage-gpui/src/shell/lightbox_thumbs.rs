//! Thumbnail strip, image decoder, `LightboxKeyTrack`, and `…` menu delegation for `LightboxView`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Entity, Image, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::{decode_data_url_image, decode_workspace_image};
use crate::mermaid::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use crate::mermaid::{
    BOLD_SMALL_TEXT_SCALE_THRESHOLD, ViewportImageCrop, render_image_with_optional_overlay,
};
use crate::popover::BoundsCell;
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct LightboxKeyTrack {
    pub active_key: (usize, String),
    pub natural_size: Option<(f32, f32)>,
    pub hi_res_requested: Option<crate::state::LightboxHiResKey>,
    pub last_discrete_gen: u64,
    pub menu_open: bool,
    pub modal_bounds: BoundsCell,
    pub more_btn_bounds: BoundsCell,
}

impl Default for LightboxKeyTrack {
    fn default() -> Self {
        Self {
            active_key: (0, String::new()),
            natural_size: None,
            hi_res_requested: None,
            last_discrete_gen: 0,
            menu_open: false,
            modal_bounds: Rc::new(Cell::new(None)),
            more_btn_bounds: Rc::new(Cell::new(None)),
        }
    }
}

pub(super) struct LightboxStageCtx<'a> {
    pub current: &'a LightboxImageItem,
    pub decoded: Option<&'a Arc<Image>>,
    pub layout: crate::mermaid::DiagramDisplayLayout,
    pub raster_crop: Option<(f32, f32, f32, f32)>,
    pub scale_factor: f32,
    pub stage_state: &'a Entity<ZoomStageState>,
    pub default_viewport: (f32, f32),
    pub palette: SagePalette,
}

pub(super) fn render_lightbox_stage(ctx: LightboxStageCtx<'_>, cx: &gpui::App) -> AnyElement {
    let p = ctx.palette;
    let img_px = ctx.current.render_image.as_ref().map(|ri| {
        let sz = ri.size(0);
        (sz.width.0, sz.height.0)
    });
    let img_src = ctx
        .current
        .render_image
        .as_ref()
        .map(|ri| ImageSource::Render(ri.clone()))
        .or_else(|| ctx.decoded.map(|im| ImageSource::Image(im.clone())));
    let content: AnyElement = if let Some(src) = img_src {
        let crop = ctx.raster_crop.map(|rect| ViewportImageCrop {
            rect,
            effective_scale: ctx.layout.effective_scale,
            scale_factor: ctx.scale_factor,
            img_px: img_px.unwrap_or((0, 0)),
        });
        let bold = ctx.layout.effective_scale < BOLD_SMALL_TEXT_SCALE_THRESHOLD;
        let overlay = ctx.current.text_overlay.clone().map(|ov| (ov, bold));
        render_image_with_optional_overlay(
            "lb-stage-img".to_owned(),
            src,
            (ctx.layout.display_width, ctx.layout.display_height),
            crop,
            overlay,
        )
    } else {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                Icon::new(AssetIcon::Images)
                    .size(px(28.0))
                    .text_color(p.text_muted),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(p.text_muted)
                    .child(ctx.current.label.clone()),
            )
            .into_any_element()
    };
    let stage = render_zoom_stage(
        ZoomStageOptions {
            id: "lb".into(),
            fixed_height_px: None,
            max_stage_height_px: None,
            base_size: (ctx.layout.base_width, ctx.layout.base_height),
            default_viewport: ctx.default_viewport,
            show_floating_controls: false,
            fit_padding_px: 12.0,
            effective_scale: Some(ctx.layout.effective_scale),
            hit_index: ctx.current.hit_index.clone(),
        },
        ctx.stage_state,
        content,
        None,
        p,
        cx,
    );
    v_flex()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded(px(9.0))
        .overflow_hidden()
        .border_1()
        .border_color(p.hairline)
        .child(stage)
        .into_any_element()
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

/// Renders the Lightbox header `…` popover by delegating directly to the shared
/// `render_diagram_actions_menu` builder (zero duplicated placement, Copy, or Artifacts rows).
pub(super) fn render_lightbox_more_popover(
    ctx: LightboxMenuCtx<'_>,
    window: &gpui::Window,
    cx: &mut gpui::App,
) -> AnyElement {
    use std::rc::Rc;

    use crate::mermaid::export::sanitize_filename_stem;
    use crate::mermaid::{
        DiagramActionsMenuSpec, DiagramDownloadKind, render_diagram_actions_menu,
    };

    let (current, decoded, track, state, p) =
        (ctx.current, ctx.decoded, ctx.track, ctx.state, ctx.palette);
    let (container_bounds, button_bounds) = {
        let t = track.read(cx);
        (t.modal_bounds.clone(), t.more_btn_bounds.clone())
    };
    let is_diagram = current.diagram_source.is_some();
    let copy_payload = current
        .diagram_source
        .as_ref()
        .map(|(s, _)| s.clone())
        .or_else(|| current.data_url.clone())
        .unwrap_or_else(|| current.label.clone());
    let (copy_label, copy_toast_msg) = if is_diagram {
        ("Copy as code", "Copied diagram source")
    } else {
        ("Copy image reference", "Copied image reference")
    };
    let stem = sanitize_filename_stem(&current.label);
    let download = if let Some((source, is_raw_svg)) = current.diagram_source.clone() {
        DiagramDownloadKind::Diagram {
            source,
            is_raw_svg,
            stem,
            cached_png: current
                .text_overlay
                .is_none()
                .then(|| current.render_image.clone())
                .flatten(),
        }
    } else if let Some(image) = current.render_image.clone() {
        DiagramDownloadKind::RenderImage { image, stem }
    } else if let Some(image) = decoded.cloned() {
        DiagramDownloadKind::EncodedImage { image, stem }
    } else {
        DiagramDownloadKind::None
    };

    let tr_close = track.clone();
    let tr_dismiss = track.clone();
    render_diagram_actions_menu(
        DiagramActionsMenuSpec {
            menu_id: SharedString::from("lb-more-menu"),
            id_prefix: "lb-m".to_owned(),
            container_bounds,
            button_bounds,
            copy_label,
            copy_payload,
            copy_toast_msg,
            download,
            mode_toggle: None,
            artifacts_source: current
                .diagram_source
                .as_ref()
                .map(|(src, _)| (src.clone(), true)),
            wb: state.clone(),
            palette: p,
            on_close: Rc::new(move |cx| {
                tr_close.update(cx, |s, cx| {
                    s.menu_open = false;
                    cx.notify();
                });
            }),
            on_dismiss: Box::new(move |cx| {
                tr_dismiss.update(cx, |t, cx| {
                    if std::mem::take(&mut t.menu_open) {
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
            }),
        },
        window,
        cx,
    )
}

pub(super) fn decoded_image_dimensions(im: &gpui::Image) -> Option<(f32, f32)> {
    let (w, h) = crate::editor::image_tab::image_dimensions(im.format(), im.bytes())?;
    Some((w as f32, h as f32))
}
