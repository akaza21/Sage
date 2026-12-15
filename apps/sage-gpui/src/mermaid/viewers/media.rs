//! Interactive Image artifact viewer (zoom/pan/fit/grid/copy/export/Lightbox)
//! plus re-exports of Audio/Video cards from `media_av`.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, Image, ImageFormat, ImageSource, IntoElement, ObjectFit,
    ParentElement as _, SharedString, Styled as _, StyledImage as _, ViewElement, Window, div, img,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use super::super::card::copy_toast;
use super::super::export::{export_raw_bytes, sanitize_filename_stem};
use super::super::normalize::compute_diagram_display_layout;
use super::super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
pub use super::media_av::{
    format_media_duration, render_audio_viewer, render_video_viewer, validate_safe_media_url,
};
use crate::agent::chat_pane::decode_data_url_image;
use crate::editor::image_tab::{format_byte_size, render_checkerboard_backdrop};
use crate::state::{LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Default)]
struct ImageGridState {
    checkerboard: bool,
}

struct ImageViewerView {
    id: String,
    label: String,
    image: Option<Arc<Image>>,
    data_url: Option<String>,
    mime: String,
    byte_len: usize,
    dimensions: Option<(u32, u32)>,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for ImageViewerView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, id) = (self.palette, self.id);
        let stage_state =
            window.use_keyed_state(SharedString::from(format!("img-stage-{id}")), cx, |_, _| {
                ZoomStageState::default()
            });
        let grid_state =
            window.use_keyed_state(SharedString::from(format!("img-grid-{id}")), cx, |_, _| {
                ImageGridState::default()
            });
        let (vp, measured_bounds) = {
            let st = stage_state.read(cx);
            (st.viewport, st.bounds.get())
        };
        let checkerboard = grid_state.read(cx).checkerboard;
        let (nat_w, nat_h) = self
            .dimensions
            .map(|(w, h)| ((w as f32).max(1.0), (h as f32).max(1.0)))
            .unwrap_or((640.0, 360.0));
        let (vw, vh) = measured_bounds
            .map(|b| {
                (
                    f32::from(b.size.width).max(160.0),
                    f32::from(b.size.height).max(120.0),
                )
            })
            .unwrap_or((640.0, 380.0));
        let layout = compute_diagram_display_layout(
            nat_w,
            nat_h,
            (vw - 24.0).max(120.0),
            (vh - 24.0).max(120.0),
            vp.fit_mode,
            vp.zoom,
        );
        let (base_w, base_h) = (nat_w, nat_h);
        let meta = match (self.dimensions, self.byte_len) {
            (Some((w, h)), n) if n > 0 => format!("{w} × {h} · {}", format_byte_size(n)),
            (Some((w, h)), _) => format!("{w} × {h}"),
            (None, n) if n > 0 => format_byte_size(n),
            _ => String::new(),
        };
        let copy_text = self.data_url.clone().unwrap_or_else(|| self.label.clone());
        let (copy_wb, exp_wb, exp_lbl) =
            (self.state.clone(), self.state.clone(), self.label.clone());
        let exp_img = self.image.clone();
        let lb_item = self.image.clone().map(|im| LightboxImageItem {
            label: self.label.clone(),
            caption: meta.clone(),
            data_url: self.data_url.clone(),
            resource: None,
            decoded: Some(im),
            render_image: None,
            diagram_source: None,
        });
        let lb_wb = self.state;

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(p.subcard)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .min_w_0()
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(p.row_selected)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child(self.mime),
                    )
                    .when(!meta.is_empty(), |r| {
                        r.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child(meta),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        Button::new(SharedString::from(format!("{id}-img-grid")))
                            .xsmall()
                            .ghost()
                            .label("Grid")
                            .on_click(move |_, _, cx| {
                                grid_state.update(cx, |s, cx| {
                                    s.checkerboard = !s.checkerboard;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-img-copy")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy image reference")
                            .on_click(move |_, _, cx| {
                                copy_toast(
                                    copy_text.clone(),
                                    "Copied image reference",
                                    copy_wb.clone(),
                                    cx,
                                );
                            }),
                    )
                    .when_some(exp_img, |r, im| {
                        r.child(
                            Button::new(SharedString::from(format!("{id}-img-exp")))
                                .xsmall()
                                .ghost()
                                .label("Export")
                                .on_click(move |_, window, cx| {
                                    let name = format!(
                                        "{}.{}",
                                        sanitize_filename_stem(&exp_lbl),
                                        im.format().extension()
                                    );
                                    export_raw_bytes(
                                        im.bytes().to_vec(),
                                        &name,
                                        "image",
                                        exp_wb.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                        )
                    })
                    .when_some(lb_item, |r, it| {
                        r.child(
                            Button::new(SharedString::from(format!("{id}-img-lb")))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Maximize)
                                .tooltip("Expand in Lightbox")
                                .on_click(move |_, _, cx| {
                                    let item = it.clone();
                                    lb_wb.update(cx, |s, cx| s.open_lightbox(vec![item], 0, cx));
                                }),
                        )
                    }),
            );

        let img_dbg = format!("{id}-img");
        let pic: AnyElement = if let Some(im) = self.image {
            let el = img(ImageSource::Image(im))
                .debug_selector(move || img_dbg.clone())
                .object_fit(ObjectFit::Contain);
            if vp.fit_mode {
                el.size_full().into_any_element()
            } else {
                el.w(px(base_w * vp.zoom))
                    .h(px(base_h * vp.zoom))
                    .flex_shrink_0()
                    .into_any_element()
            }
        } else {
            div()
                .text_xs()
                .text_color(p.text_muted)
                .child("Image preview unavailable.")
                .into_any_element()
        };
        let stage = render_zoom_stage(
            ZoomStageOptions {
                id,
                fixed_height_px: Some(380.0),
                base_size: (base_w, base_h),
                default_viewport: (640.0, 380.0),
                show_floating_controls: true,
                fit_padding_px: 12.0,
                effective_scale: Some(layout.effective_scale),
            },
            &stage_state,
            pic,
            checkerboard.then(|| render_checkerboard_backdrop(p)),
            p,
            cx,
        );

        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(stage)
    }
}

/// Renders an interactive Image artifact viewer with zoom/pan/fit/export/Lightbox.
#[expect(
    clippy::too_many_arguments,
    reason = "public image viewer entrypoint accepts optional raw bytes, data URL, MIME, and dimensions"
)]
pub fn render_image_viewer(
    id: impl Into<String>,
    label: &str,
    bytes: Option<&[u8]>,
    data_url: Option<&str>,
    mime: Option<&str>,
    dimensions: Option<(u32, u32)>,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let decoded = if let Some(raw) = bytes {
        let fmt = mime_to_image_format(mime.unwrap_or("image/png"));
        Some(Arc::new(Image::from_bytes(fmt, raw.to_vec())))
    } else {
        data_url.and_then(decode_data_url_image)
    };
    let byte_len = bytes
        .map(<[u8]>::len)
        .or_else(|| decoded.as_ref().map(|im| im.bytes().len()))
        .unwrap_or(0);
    let badge = mime
        .and_then(|m| m.split('/').nth(1))
        .unwrap_or("IMAGE")
        .to_ascii_uppercase();
    ViewElement::new(ImageViewerView {
        id: id.into(),
        label: label.to_owned(),
        image: decoded,
        data_url: data_url.map(str::to_owned),
        mime: badge,
        byte_len,
        dimensions,
        state,
        palette: *p,
    })
    .into_any_element()
}

fn mime_to_image_format(mime: &str) -> ImageFormat {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" | "jpg" | "jpeg" => ImageFormat::Jpeg,
        "image/webp" | "webp" => ImageFormat::Webp,
        "image/gif" | "gif" => ImageFormat::Gif,
        "image/bmp" | "bmp" => ImageFormat::Bmp,
        "image/svg+xml" | "svg" => ImageFormat::Svg,
        _ => ImageFormat::Png,
    }
}
