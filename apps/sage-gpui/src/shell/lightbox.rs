//! Full-window interactive Image & Diagram Lightbox overlay:
//! Zoom (`-` / `100%` / `+` / `Fit` + `Ctrl+Wheel`), Drag-to-pan, double-click Fit,
//! Copy, Export SVG/PNG, Prev/Next, `Esc` / scrim close, and 720p-safe responsive height.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, Image, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderOnce, Styled as _, ViewElement, Window, div, hsla,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::lightbox_thumbs::{
    LightboxKeyTrack, LightboxMenuCtx, LightboxStageCtx, decode_lightbox_item,
    decoded_image_dimensions, render_lightbox_more_popover, render_lightbox_stage,
    render_lightbox_thumbs,
};
use crate::mermaid::zoom_stage::{ZoomStageState, render_stage_zoom_controls};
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
        let scale = window.scale_factor();
        let inv_scale = 1.0 / scale.clamp(1.0, 3.0);
        let stage_bounds = st_vp.read(cx).bounds.get();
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

        let key = (cur, current.label.clone());
        if track.read(cx).active_key != key {
            let open_natural = current
                .diagram_source
                .as_ref()
                .and_then(|(src, raw)| {
                    crate::mermaid::measure_diagram_natural_size(src, *raw, p.is_dark)
                })
                .or_else(|| {
                    current.render_image.as_ref().map(|ri| {
                        let sz = ri.size(0);
                        (
                            (sz.width.0.max(1) as f32 * inv_scale).max(1.0),
                            (sz.height.0.max(1) as f32 * inv_scale).max(1.0),
                        )
                    })
                })
                .or_else(|| {
                    self.current_decoded
                        .as_deref()
                        .or(current.decoded.as_deref())
                        .and_then(decoded_image_dimensions)
                });
            track.update(cx, |t, _| {
                t.active_key = key;
                t.natural_size = open_natural;
                t.hi_res_requested = None;
                t.menu_open = false;
            });
            st_vp.update(cx, |s, _| {
                if let Some((nw, nh)) = open_natural
                    && current.diagram_source.is_some()
                {
                    let open = crate::mermaid::compute_lightbox_open_view(nw, nh, stage_w, stage_h);
                    s.viewport.fit_mode = open.fit_mode;
                    s.viewport.zoom = open.zoom;
                    s.viewport.pan_x = open.pan_x;
                    s.viewport.pan_y = open.pan_y;
                    s.viewport.dragging = false;
                    s.viewport.drag_anchor = None;
                } else {
                    s.viewport.reset_fit();
                }
            });
        }

        let mut effective = current.clone();
        let mut diagram_intrinsic: Option<(f32, f32)> = None;
        let mut raster_crop: Option<(f32, f32, f32, f32)> = None;
        if let Some((src, is_raw_svg)) = current.diagram_source.as_ref() {
            let vp = st_vp.read(cx).viewport;
            let theme_fp = if *is_raw_svg {
                0
            } else {
                crate::theme::active_diagram_theme_fingerprint(p.is_dark)
            };
            let cached_same_diagram = self.lb.hi_res_diagram.as_ref().filter(|d| {
                d.key.0 == cur && d.key.1 == *src && d.key.2 == p.is_dark && d.key.3 == theme_fp
            });
            if let Some(cached) = cached_same_diagram {
                effective.render_image = Some(cached.image.clone());
                diagram_intrinsic = Some((cached.width, cached.height));
                raster_crop = cached.crop;
            }
            let nat = diagram_intrinsic
                .or_else(|| track.read(cx).natural_size)
                .unwrap_or((1056.0, 680.0));
            let spec = crate::mermaid::LightboxRasterSpec {
                stage_w,
                stage_h,
                fit_mode: vp.fit_mode,
                zoom: vp.zoom,
                pan_x: vp.pan_x,
                pan_y: vp.pan_y,
                scale_factor: scale,
            };
            let plan = crate::mermaid::compute_lightbox_raster_plan(nat.0, nat.1, spec);
            let w_b = ((stage_w / 64.0).ceil() as u16 * 64).max(320);
            let h_b = ((stage_h / 64.0).ceil() as u16 * 64).max(256);
            let zoom_q = if vp.fit_mode {
                0
            } else {
                (vp.zoom * 20.0).round() as u16
            };
            let (cbx, cby) = if let Some((cx0, cy0, _, _)) = plan.crop {
                let step_x = (stage_w * 0.20).max(32.0);
                let step_y = (stage_h * 0.20).max(32.0);
                ((cx0 / step_x).round() as i16, (cy0 / step_y).round() as i16)
            } else {
                (0, 0)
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
                cbx,
                cby,
            );
            let exact_match = cached_same_diagram.is_some_and(|d| d.key == want);
            if !exact_match && track.read(cx).hi_res_requested.as_ref() != Some(&want) {
                let debounce_ms = if cached_same_diagram.is_some() {
                    120
                } else {
                    0
                };
                track.update(cx, |t, _| t.hi_res_requested = Some(want.clone()));
                self.state.update(cx, |s, cx| {
                    s.request_lightbox_hi_res(want, *is_raw_svg, spec, debounce_ms, cx);
                });
            }
        }

        let decoded = self.current_decoded.as_ref();
        let avail_w = (stage_w - 24.0).max(160.0);
        let avail_h = (stage_h - 24.0).max(120.0);
        let (base_w, base_h) = diagram_intrinsic
            .or_else(|| track.read(cx).natural_size)
            .or_else(|| {
                effective.render_image.as_ref().map(|ri| {
                    let sz = ri.size(0);
                    (
                        (sz.width.0.max(1) as f32 * inv_scale).max(1.0),
                        (sz.height.0.max(1) as f32 * inv_scale).max(1.0),
                    )
                })
            })
            .or_else(|| decoded.and_then(|im| decoded_image_dimensions(im)))
            .unwrap_or((avail_w, avail_h));
        let vp_now = st_vp.read(cx).viewport;
        let layout = crate::mermaid::compute_diagram_display_layout(
            base_w,
            base_h,
            avail_w,
            avail_h,
            vp_now.fit_mode,
            vp_now.zoom,
        );
        let (menu_open, modal_bounds) = {
            let t = track.read(cx);
            (t.menu_open, t.modal_bounds.clone())
        };
        let header = render_header(
            LightboxHeaderCtx {
                current: &effective,
                index_and_len: (cur, len),
                track: &track,
                stage_state: &st_vp,
                effective_scale: Some(layout.effective_scale),
                state: &self.state,
                palette: p,
            },
            cx,
        );
        let stage = render_lightbox_stage(
            LightboxStageCtx {
                current: &effective,
                decoded,
                layout,
                raster_crop,
                stage_state: &st_vp,
                default_viewport: (stage_w, stage_h),
                palette: p,
            },
            cx,
        );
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

struct LightboxHeaderCtx<'a> {
    current: &'a LightboxImageItem,
    index_and_len: (usize, usize),
    track: &'a Entity<LightboxKeyTrack>,
    stage_state: &'a Entity<ZoomStageState>,
    effective_scale: Option<f32>,
    state: &'a Entity<WorkbenchState>,
    palette: SagePalette,
}

fn render_header(ctx: LightboxHeaderCtx<'_>, cx: &App) -> AnyElement {
    let (current, (cur, len), track, stage_state, effective_scale, state, p) = (
        ctx.current,
        ctx.index_and_len,
        ctx.track,
        ctx.stage_state,
        ctx.effective_scale,
        ctx.state,
        ctx.palette,
    );
    let zoom_bar = render_stage_zoom_controls("lb", stage_state, effective_scale, p, cx);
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

fn icon_btn(id: &'static str, icon: IconName, on_click: impl Fn(&mut App) + 'static) -> AnyElement {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .on_click(move |_, _, cx| on_click(cx))
        .into_any_element()
}
