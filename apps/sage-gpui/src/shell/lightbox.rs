//! Full-window interactive Image & Diagram Lightbox overlay:
//! Zoom (`-` / `100%` / `+` / `Fit` + `Ctrl+Wheel`), Drag-to-pan, double-click Fit,
//! Copy, Export SVG/PNG, Prev/Next, `Esc` / scrim close, and 720p-safe responsive height.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, Image, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, ObjectFit, ParentElement as _, RenderOnce, Styled as _, StyledImage as _,
    ViewElement, Window, div, hsla, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::lightbox_thumbs::{
    LightboxKeyTrack, LightboxMenuCtx, decode_lightbox_item, render_lightbox_more_popover,
    render_lightbox_thumbs,
};
use crate::mermaid::zoom_stage::{
    ZoomStageOptions, ZoomStageState, render_stage_zoom_controls, render_zoom_stage,
};
use crate::popover::{PopoverDismissRegistry, bounds_tracker};
use crate::state::{ImageLightboxState, LightboxImageItem, WorkbenchState};
use crate::theme::SagePalette;

struct LightboxView {
    lb: ImageLightboxState,
    current_decoded: Option<Arc<Image>>,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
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
    let current = &lb.images[lb.active_index % len];
    let current_decoded = current
        .render_image
        .is_none()
        .then(|| decode_lightbox_item(current, snap))
        .flatten();
    ViewElement::new(LightboxView {
        lb: lb.clone(),
        current_decoded,
        state: state.clone(),
        palette,
    })
    .into_any_element()
}

impl RenderOnce for LightboxView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let len = self.lb.images.len();
        let cur = self.lb.active_index % len;
        let current = &self.lb.images[cur];
        let p = self.palette;

        let track = window.use_keyed_state("sage-lb-key", cx, |_, _| LightboxKeyTrack::default());
        let st_vp = window.use_keyed_state("sage-lb-stage", cx, |_, _| ZoomStageState::default());
        let key = (cur, current.label.clone());
        if track.read(cx).active_key != key {
            track.update(cx, |t, _| {
                t.active_key = key;
                t.hi_res_requested = None;
                t.menu_open = false;
            });
            st_vp.update(cx, |s, _| s.viewport.reset_fit());
        }

        let scale = window.scale_factor();
        let mut effective = current.clone();
        let mut diagram_intrinsic: Option<(f32, f32)> = None;
        if let Some((src, is_raw_svg)) = current.diagram_source.as_ref() {
            let (vp, stage_bounds) = {
                let s = st_vp.read(cx);
                (s.viewport, s.bounds.get())
            };
            let (stage_w, stage_h) = stage_bounds
                .map(|b| {
                    (
                        f32::from(b.size.width).max(320.0),
                        f32::from(b.size.height).max(200.0),
                    )
                })
                .unwrap_or_else(|| {
                    let v = window.viewport_size();
                    (
                        (f32::from(v.width) * 0.90).clamp(320.0, 1056.0),
                        (f32::from(v.height) * 0.76).clamp(200.0, 760.0),
                    )
                });
            let theme_fp = if *is_raw_svg {
                0
            } else {
                crate::theme::active_diagram_theme_fingerprint(p.is_dark)
            };
            let w_b = ((stage_w / 64.0).ceil() as u16 * 64).max(320);
            let h_b = ((stage_h / 64.0).ceil() as u16 * 64).max(256);
            let zoom_q = if vp.fit_mode {
                0
            } else {
                (vp.zoom * 20.0).round() as u16
            };
            let want = (
                cur,
                src.clone(),
                p.is_dark,
                theme_fp,
                w_b,
                h_b,
                vp.fit_mode,
                zoom_q,
            );
            // Reuse any cached hi-res raster for the same diagram/theme while an updated zoom/size
            // raster is rendering so the lightbox never flashes back to a blurry inline thumbnail.
            let cached_same_diagram = self.lb.hi_res_diagram.as_ref().filter(|(k, _, _, _)| {
                k.0 == cur && k.1 == *src && k.2 == p.is_dark && k.3 == theme_fp
            });
            if let Some((_, img, iw, ih)) = cached_same_diagram {
                effective.render_image = Some(img.clone());
                diagram_intrinsic = Some((*iw, *ih));
            }
            let exact_match = cached_same_diagram.is_some_and(|(k, _, _, _)| k == &want);
            if !exact_match && track.read(cx).hi_res_requested.as_ref() != Some(&want) {
                let debounce_ms = if cached_same_diagram.is_some() {
                    120
                } else {
                    0
                };
                let spec = crate::mermaid::LightboxRasterSpec {
                    stage_w,
                    stage_h,
                    fit_mode: vp.fit_mode,
                    zoom: vp.zoom,
                    scale_factor: scale,
                };
                track.update(cx, |t, _| t.hi_res_requested = Some(want.clone()));
                self.state.update(cx, |s, cx| {
                    s.request_lightbox_hi_res(want, *is_raw_svg, spec, debounce_ms, cx);
                });
            }
        }

        let decoded = self.current_decoded.as_ref();
        let (menu_open, modal_bounds) = {
            let t = track.read(cx);
            (t.menu_open, t.modal_bounds.clone())
        };
        let header = render_header(&effective, (cur, len), &track, &st_vp, &self.state, p, cx);
        let stage = render_lb_stage(&effective, decoded, diagram_intrinsic, &st_vp, scale, p, cx);
        let thumbs = (len > 1)
            .then(|| render_lightbox_thumbs(&self.lb.images, cur, decoded, &self.state, p));
        let more_popover = menu_open.then(|| {
            render_lightbox_more_popover(
                LightboxMenuCtx {
                    current: &effective,
                    decoded,
                    track: &track,
                    state: &self.state,
                    palette: p,
                },
                window,
                cx,
            )
        });
        let scrim_st = self.state;

        let modal = v_flex()
            .relative()
            .w(px(1080.0))
            .max_w(relative(0.94))
            .h(relative(0.86))
            .max_h(relative(0.9))
            .p(px(12.0))
            .gap(px(10.0))
            .rounded(px(14.0))
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(bounds_tracker(modal_bounds))
            .child(header)
            .child(stage)
            .when_some(thumbs, |m, t| m.child(t))
            .when_some(more_popover, |m, pop| m.child(pop));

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
                let _ = scrim_st.update(cx, |s, cx| s.close_lightbox(cx));
            })
            .child(modal)
    }
}

fn render_header(
    current: &LightboxImageItem,
    (cur, len): (usize, usize),
    track: &Entity<LightboxKeyTrack>,
    stage_state: &Entity<ZoomStageState>,
    state: &Entity<WorkbenchState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let zoom_bar = render_stage_zoom_controls("lb", stage_state, None, p, cx);
    let (menu_open, btn_bounds) = {
        let t = track.read(cx);
        (t.menu_open, t.more_btn_bounds.clone())
    };
    let track_more = track.clone();
    let more_btn = div()
        .relative()
        .debug_selector(|| "lb-more".to_owned())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(bounds_tracker(btn_bounds))
        .child(
            Button::new("lb-more")
                .xsmall()
                .ghost()
                .compact()
                .icon(IconName::Ellipsis)
                .tooltip("More actions")
                .on_click(move |_, window, cx| {
                    let open = PopoverDismissRegistry::should_open_on_toggle(
                        "lb-more-menu",
                        menu_open,
                        window,
                        cx,
                    );
                    track_more.update(cx, |t, cx| {
                        t.menu_open = open;
                        cx.notify();
                    });
                }),
        );

    let (prev_st, next_st, close_st) = (state.clone(), state.clone(), state.clone());
    let title = div()
        .max_w(px(220.0))
        .truncate()
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .child(current.label.clone());
    let icon = Icon::new(AssetIcon::Images)
        .size(px(15.0))
        .flex_shrink_0()
        .text_color(p.text_muted);

    h_flex()
        .flex_shrink_0()
        .gap(px(6.0))
        .items_center()
        .child(icon)
        .child(title)
        .child(div().flex_1().min_w_0())
        .child(zoom_bar)
        .when(len > 1, |row| {
            let pill = div()
                .px(px(6.0))
                .h(px(20.0))
                .rounded(px(5.0))
                .bg(p.row_hover)
                .border_1()
                .border_color(p.hairline)
                .flex()
                .items_center()
                .text_size(px(10.5))
                .text_color(p.text_muted)
                .child(format!("{} / {len}", cur + 1));
            row.child(pill)
                .child(icon_btn("lb-prev", IconName::ArrowLeft, move |cx| {
                    prev_st.update(cx, |s, cx| s.step_lightbox(-1, cx));
                }))
                .child(icon_btn("lb-next", IconName::ArrowRight, move |cx| {
                    next_st.update(cx, |s, cx| s.step_lightbox(1, cx));
                }))
        })
        .child(more_btn)
        .child(icon_btn("lb-close", IconName::Close, move |cx| {
            let _ = close_st.update(cx, |s, cx| s.close_lightbox(cx));
        }))
        .into_any_element()
}

fn render_lb_stage(
    current: &LightboxImageItem,
    decoded: Option<&Arc<Image>>,
    diagram_intrinsic: Option<(f32, f32)>,
    stage_state: &Entity<ZoomStageState>,
    scale_factor: f32,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (vp, stage_bounds) = {
        let s = stage_state.read(cx);
        (s.viewport, s.bounds.get())
    };
    let inv_scale = 1.0 / scale_factor.clamp(1.0, 3.0);
    let (base_w, base_h) = diagram_intrinsic
        .map(|(w, h)| crate::mermaid::clamp_lightbox_base(w, h))
        .or_else(|| {
            current.render_image.as_ref().map(|ri| {
                let sz = ri.size(0);
                crate::mermaid::clamp_lightbox_base(
                    sz.width.0.max(1) as f32 * inv_scale,
                    sz.height.0.max(1) as f32 * inv_scale,
                )
            })
        })
        .unwrap_or((820.0, 480.0));
    let (stage_w, stage_h) = stage_bounds
        .map(|b| {
            (
                f32::from(b.size.width).max(240.0),
                f32::from(b.size.height).max(160.0),
            )
        })
        .unwrap_or((900.0, 480.0));
    let avail_w = (stage_w - 24.0).max(160.0);
    let avail_h = (stage_h - 24.0).max(120.0);
    let img_src = current
        .render_image
        .as_ref()
        .map(|ri| ImageSource::Render(ri.clone()))
        .or_else(|| decoded.map(|im| ImageSource::Image(im.clone())));
    let content: AnyElement = if let Some(src) = img_src {
        let (disp_w, disp_h) = if vp.fit_mode {
            let fit_scale = (avail_w / base_w).min(avail_h / base_h).clamp(0.05, 2.5);
            ((base_w * fit_scale).max(1.0), (base_h * fit_scale).max(1.0))
        } else {
            ((base_w * vp.zoom).max(1.0), (base_h * vp.zoom).max(1.0))
        };
        div()
            .debug_selector(|| "lb-stage-img".to_owned())
            .w(px(disp_w))
            .h(px(disp_h))
            .flex_shrink_0()
            .child(img(src).size_full().object_fit(ObjectFit::Contain))
            .into_any_element()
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
                    .child(current.label.clone()),
            )
            .into_any_element()
    };
    let stage = render_zoom_stage(
        ZoomStageOptions {
            id: "lb".into(),
            fixed_height_px: None,
            base_size: (base_w, base_h),
            default_viewport: (900.0, 480.0),
            show_floating_controls: false,
            fit_padding_px: 12.0,
            effective_scale: None,
        },
        stage_state,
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

fn icon_btn(id: &'static str, icon: IconName, on_click: impl Fn(&mut App) + 'static) -> AnyElement {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .on_click(move |_, _, cx| on_click(cx))
        .into_any_element()
}
