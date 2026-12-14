//! Full-window interactive Image & Diagram Lightbox overlay:
//! Zoom (`-` / `100%` / `+` / `Fit` + `Ctrl+Wheel`), Drag-to-pan, double-click Fit,
//! Copy, Export SVG/PNG, Prev/Next, `Esc` / scrim close, and 720p-safe responsive height.

use std::cell::Cell;
use std::rc::Rc;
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
    LightboxMenuCtx, decode_lightbox_item, render_lightbox_more_popover, render_lightbox_thumbs,
};
use crate::mermaid::zoom_stage::{
    ZoomStageOptions, ZoomStageState, render_stage_zoom_controls, render_zoom_stage,
};
use crate::popover::{BoundsCell, PopoverDismissRegistry, bounds_tracker};
use crate::state::{ImageLightboxState, LightboxImageItem, WorkbenchState};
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

        let mut effective = current.clone();
        if let Some((src, is_raw_svg)) = current.diagram_source.as_ref() {
            let want = (cur, src.clone(), p.is_dark);
            let cached = self
                .lb
                .hi_res_diagram
                .as_ref()
                .and_then(|(idx, s, d, img)| {
                    (*idx == cur && s == src && *d == p.is_dark).then(|| img.clone())
                });
            if let Some(img) = cached {
                effective.render_image = Some(img);
            } else if track.read(cx).hi_res_requested.as_ref() != Some(&want) {
                track.update(cx, |t, _| t.hi_res_requested = Some(want));
                self.state.update(cx, |s, cx| {
                    s.request_lightbox_hi_res(
                        cur,
                        src.clone(),
                        *is_raw_svg,
                        p.is_dark,
                        window.scale_factor(),
                        cx,
                    );
                });
            }
        }

        let decoded = self.current_decoded.as_ref();
        let (menu_open, modal_bounds) = {
            let t = track.read(cx);
            (t.menu_open, t.modal_bounds.clone())
        };
        let header = render_header(&effective, (cur, len), &track, &st_vp, &self.state, p, cx);
        let stage = render_lb_stage(&effective, decoded, &st_vp, p, cx);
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
    let zoom_bar = render_stage_zoom_controls("lb", stage_state, p, cx);
    let (menu_open, btn_bounds) = {
        let t = track.read(cx);
        (t.menu_open, t.more_btn_bounds.clone())
    };
    let track_more = track.clone();
    let more_btn = div()
        .relative()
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
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let vp = stage_state.read(cx).viewport;
    let (base_w, base_h) = current.render_image.as_ref().map_or((820.0, 480.0), |ri| {
        let sz = ri.size(0);
        (
            (sz.width.0.max(1) as f32 * 0.5).clamp(240.0, 960.0),
            (sz.height.0.max(1) as f32 * 0.5).clamp(160.0, 600.0),
        )
    });
    let img_src = current
        .render_image
        .as_ref()
        .map(|ri| ImageSource::Render(ri.clone()))
        .or_else(|| decoded.map(|im| ImageSource::Image(im.clone())));
    let content: AnyElement = if let Some(src) = img_src {
        let el = img(src).object_fit(ObjectFit::Contain);
        if vp.fit_mode {
            el.size_full().into_any_element()
        } else {
            el.w(px(base_w * vp.zoom))
                .h(px(base_h * vp.zoom))
                .flex_shrink_0()
                .into_any_element()
        }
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
        },
        stage_state,
        content,
        None,
        p,
        cx,
    );
    div()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded(px(9.0))
        .overflow_hidden()
        .border_1()
        .border_color(p.hairline)
        .flex()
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
