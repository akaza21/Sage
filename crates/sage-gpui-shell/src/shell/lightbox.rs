use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontWeight, Image, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, RenderImage, RenderOnce, Styled as _, ViewElement, Window, div, hsla,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::lightbox_thumbs::{
    LightboxKeyTrack, LightboxPicture, decode_lightbox_item, decoded_image_dimensions,
    render_lightbox_thumbs,
};
use super::overview_parts::count_pill;
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::state::{ImageLightboxState, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ghost_icon_button, picks, tinted_icon, words};
use sage_gpui_diagrams::mermaid::zoom_pan::{ZoomPanState, compute_lightbox_open_view};
use sage_gpui_diagrams::mermaid::zoom_stage::{ZoomStageState, render_stage_zoom_controls};
use sage_gpui_diagrams::mermaid::{
    DiagramId, ViewportKey, compute_diagram_display_layout, compute_viewport_raster_plan,
    current_lightbox_hi_res, known_diagram_size, menu_button, pack_lightbox_diagram_extras,
    request_lightbox_hi_res,
};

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
        let (images, p) = (&self.lb.images, self.palette);
        let cur = self.lb.active_index % images.len();
        let current = &images[cur];
        let decoded = self.current_decoded.as_ref();
        let decoded_size = || decoded.and_then(|image| decoded_image_dimensions(image));

        let track = window.use_keyed_state("sage-lb-key", cx, |_, _| LightboxKeyTrack::default());
        let stage = window.use_keyed_state("sage-lb-stage", cx, |_, _| ZoomStageState::default());
        let (scale, room) = (window.scale_factor(), window.viewport_size());
        let stage_size = stage.read(cx).bounds.get().map_or_else(
            || {
                let (w, h) = (f32::from(room.width), f32::from(room.height));
                (
                    (w * 0.90).clamp(320.0, 1056.0),
                    (h * 0.76).clamp(200.0, 760.0),
                )
            },
            |bounds| {
                let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                (w.max(320.0), h.max(200.0))
            },
        );

        let key = (cur, current.label.clone());
        if track.read(cx).active_key != key {
            let source = current.diagram_source.as_ref();
            let natural_size = source
                .and_then(|(src, raw)| known_diagram_size(src, *raw, p.is_dark))
                .or_else(|| (current.render_image.as_deref()).map(|image| shown_size(image, scale)))
                .or_else(decoded_size);
            track.update(cx, |track, _| {
                track.active_key = key;
                track.natural_size = natural_size;
                track.hi_res_requested = None;
                track.menu_open = false;
            });
            let opens = natural_size.filter(|_| source.is_some());
            let opens = opens.map_or_else(ZoomPanState::default, |(w, h)| {
                compute_lightbox_open_view(w, h, stage_size.0, stage_size.1)
            });
            stage.update(cx, |stage, _| stage.open_at(opens));
        }

        let natural_size = track.read(cx).natural_size;
        let viewport = stage.read(cx).viewport;
        let mut item = current.clone();
        let (mut drawn_size, mut crop, mut plan) = (None, None, None);
        if let Some((src, is_raw_svg)) = &current.diagram_source {
            let discrete_click = stage.read(cx).take_step();
            let id = DiagramId::of(src, *is_raw_svg, p.is_dark);
            let cached = current_lightbox_hi_res(cx)
                .filter(|drawn| (drawn.key.0, drawn.key.1) == (cur, id))
                .cloned();
            if let Some(drawn) = cached.as_ref().map(|drawn| &drawn.diagram) {
                item.render_image = Some(drawn.render_image.clone());
                item.diagram_extras = pack_lightbox_diagram_extras(
                    drawn.text_overlay.clone(),
                    drawn.hit_index.clone(),
                );
                drawn_size = Some((drawn.width, drawn.height));
                crop = drawn.crop;
            }
            let (w, h) = drawn_size.or(natural_size).unwrap_or((1056.0, 680.0));
            let spec = viewport.raster_spec(stage_size, scale);
            let wanted = compute_viewport_raster_plan(w, h, spec);
            let want = (cur, id, ViewportKey::of(spec, wanted));
            let is_shown = cached.as_ref().is_some_and(|drawn| drawn.key == want);
            if !is_shown && track.read(cx).hi_res_requested != Some(want) {
                let waits = cached.is_some() && !discrete_click;
                track.update(cx, |track, _| track.hi_res_requested = Some(want));
                request_lightbox_hi_res(&self.state, want, spec, waits, cx);
            }
            plan = Some(wanted);
        }

        let (base_w, base_h) = drawn_size
            .or(natural_size)
            .or_else(decoded_size)
            .unwrap_or((
                (stage_size.0 - 24.0).max(160.0),
                (stage_size.1 - 24.0).max(120.0),
            ));
        let (fits, zoom) = (viewport.fit_mode, viewport.zoom);
        let mut layout = compute_diagram_display_layout(base_w, base_h, stage_size, fits, zoom);
        if let Some(plan) = plan {
            layout.display_width = plan.display_w;
            layout.display_height = plan.display_h;
        }
        let picture = LightboxPicture {
            item,
            decoded,
            layout,
            crop,
            stage: &stage,
            stage_size,
            track: &track,
            state: &self.state,
            palette: p,
        };
        let menu_open = track.read(cx).menu_open;
        let menu = menu_open.then(|| picture.render_menu(window, cx));
        let thumbs = (images.len() > 1)
            .then(|| render_lightbox_thumbs(images, cur, decoded, &self.state, p));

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
            .child(render_header(&picture, (cur, images.len()), cx))
            .child(picture.render_stage(window, cx))
            .children(thumbs)
            .children(menu);

        div()
            .id("image-lightbox-scrim")
            .absolute()
            .inset_0()
            .bg(hsla(0.0, 0.0, 0.0, 0.72))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&self.state, |state, _, _, cx| _ = state.close_lightbox(cx)),
            )
            .child(modal)
    }
}

fn shown_size(image: &RenderImage, scale: f32) -> (f32, f32) {
    let size = image.size(0);
    let side = |pixels: i32| (pixels.max(1) as f32 / scale.clamp(1.0, 3.0)).max(1.0);
    (side(size.width.0), side(size.height.0))
}

fn render_header(
    picture: &LightboxPicture<'_>,
    (cur, len): (usize, usize),
    cx: &App,
) -> AnyElement {
    let (state, p) = (picture.state, picture.palette);
    let scale = picture.layout.effective_scale;
    let zoom_bar = render_stage_zoom_controls("lb", picture.stage, scale, p, cx);
    let track = picture.track.read(cx);
    let (menu_open, toggled) = (track.menu_open, picture.track.clone());
    let more = menu_button(
        "lb-more".to_owned(),
        "More actions",
        track.more_btn_bounds.clone(),
        move |window, cx| {
            let open = PopoverDismissRegistry::should_open_on_toggle(
                "lb-more-menu",
                menu_open,
                window,
                cx,
            );
            toggled.update(cx, |track, cx| {
                track.menu_open = open;
                cx.notify();
            });
        },
    );

    let title = words(13.0, p.text_primary, picture.item.label.clone())
        .max_w(px(220.0))
        .truncate()
        .font_weight(FontWeight::SEMIBOLD);
    let icon = tinted_icon(AssetIcon::Images, 15.0, p.text_muted).flex_shrink_0();

    h_flex()
        .flex_shrink_0()
        .gap(px(6.0))
        .child(icon)
        .child(title)
        .child(div().flex_1().min_w_0())
        .child(zoom_bar)
        .when(len > 1, |row| {
            let step = |id, icon: IconName, label, by| {
                ghost_icon_button(id, icon, label)
                    .on_click(picks(state, move |s, _, cx| s.step_lightbox(by, cx)))
            };
            row.child(count_pill(format!("{} / {len}", cur + 1), p).h(px(20.0)))
                .child(step("lb-prev", IconName::ArrowLeft, "Previous image", -1))
                .child(step("lb-next", IconName::ArrowRight, "Next image", 1))
        })
        .child(more.debug_selector(|| "lb-more".to_owned()))
        .child(
            ghost_icon_button("lb-close", IconName::Close, "Close preview")
                .on_click(picks(state, |s, _, cx| _ = s.close_lightbox(cx))),
        )
        .into_any_element()
}
