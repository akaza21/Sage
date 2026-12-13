//! Full-window interactive Image & Diagram Lightbox overlay:
//! Zoom (`-` / `100%` / `+` / `Fit` + `Ctrl+Wheel`), Drag-to-pan, double-click Fit,
//! Copy, Export SVG/PNG, Prev/Next, `Esc` / scrim close, and 720p-safe responsive height.

use std::sync::Arc;

use gpui::{
    AnyElement, App, ClipboardItem, Entity, FontWeight, Image, ImageSource,
    InteractiveElement as _, IntoElement, MouseButton, ObjectFit, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, ViewElement,
    Window, div, hsla, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::agent::chat_pane::{decode_data_url_image, decode_workspace_image};
use crate::mermaid::export::{
    export_diagram_png, export_diagram_svg, export_raw_bytes, sanitize_filename_stem,
};
use crate::mermaid::zoom_stage::{
    ZoomStageOptions, ZoomStageState, render_stage_zoom_controls, render_zoom_stage,
};
use crate::state::{ImageLightboxState, LightboxImageItem, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Default)]
struct LightboxKeyTrack {
    active_key: (usize, String),
}

fn decode_item(item: &LightboxImageItem, snap: &WorkbenchState) -> Option<Arc<Image>> {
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
        .then(|| decode_item(current, snap))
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
            track.update(cx, |t, _| t.active_key = key);
            st_vp.update(cx, |s, _| s.viewport.reset_fit());
        }

        let decoded = self.current_decoded.as_ref();
        let header = render_header(current, decoded, (cur, len), &st_vp, &self.state, p, cx);
        let stage = render_lb_stage(current, decoded, &st_vp, p, cx);
        let thumbs =
            (len > 1).then(|| render_thumbs(&self.lb.images, cur, decoded, &self.state, p));
        let scrim_st = self.state;

        let modal = v_flex()
            .w(px(1080.0))
            .max_w(relative(0.94))
            .h(relative(0.86));
        let modal = modal
            .max_h(relative(0.9))
            .p(px(12.0))
            .gap(px(10.0))
            .rounded(px(14.0));
        let modal = modal
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .shadow_lg();
        let modal = modal
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let modal = modal
            .child(header)
            .child(stage)
            .when_some(thumbs, |m, t| m.child(t));

        let scrim = div().id("image-lightbox-scrim").absolute().inset_0();
        let scrim = scrim
            .bg(hsla(0.0, 0.0, 0.0, 0.72))
            .flex()
            .items_center()
            .justify_center();
        scrim
            .occlude()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                scrim_st.update(cx, |s, cx| s.close_lightbox(cx));
            })
            .child(modal)
    }
}

fn render_header(
    current: &LightboxImageItem,
    decoded: Option<&Arc<Image>>,
    (cur, len): (usize, usize),
    stage_state: &Entity<ZoomStageState>,
    state: &Entity<WorkbenchState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let zoom_bar = render_stage_zoom_controls("lb", stage_state, p, cx);
    let copy_payload = current
        .diagram_source
        .clone()
        .or_else(|| current.data_url.clone())
        .unwrap_or_else(|| current.label.clone());
    let copy_msg = if current.diagram_source.is_some() {
        "Copied diagram source"
    } else {
        "Copied image reference"
    };
    let copy_st = state.clone();
    let copy_btn = chip("lb-copy", Some(IconName::Copy), "Copy", p, move |cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
        copy_st.update(cx, |s, cx| {
            s.push_toast(copy_msg, false);
            cx.notify();
        });
    });

    let stem = sanitize_filename_stem(&current.label);
    let is_svg = current
        .diagram_source
        .as_deref()
        .is_some_and(|s| s.trim_start().to_ascii_lowercase().starts_with("<svg"));
    let svg_btn = current.diagram_source.clone().map(|src| {
        let (st, s_name, dark) = (state.clone(), stem.clone(), p.is_dark);
        chip("lb-export-svg", None, "SVG", p, move |cx| {
            export_diagram_svg(src.clone(), is_svg, dark, &s_name, st.clone(), cx);
        })
    });
    let png_btn = if let Some(ri) = current.render_image.clone() {
        let (st, s_name) = (state.clone(), stem.clone());
        Some(chip("lb-export-png", None, "PNG", p, move |cx| {
            export_diagram_png(ri.clone(), &s_name, st.clone(), cx);
        }))
    } else if let Some(img_arc) = decoded.cloned() {
        let (st, s_name) = (state.clone(), stem.clone());
        Some(chip("lb-export-img", None, "Export", p, move |cx| {
            let name = format!("{s_name}.{}", img_arc.format().extension());
            export_raw_bytes(img_arc.bytes().to_vec(), &name, "image", st.clone(), cx);
        }))
    } else {
        None
    };
    let art_btn = current.diagram_source.as_ref().map(|_| {
        let st = state.clone();
        chip("lb-open-artifacts", None, "Artifacts", p, move |cx| {
            st.update(cx, |s, cx| {
                s.close_lightbox(cx);
                s.open_right_pane_lens(RightPaneLens::Artifacts, cx);
            });
        })
    });

    let (prev_st, next_st, close_st) = (state.clone(), state.clone(), state.clone());
    let title = div().max_w(px(220.0)).truncate().text_size(px(13.0));
    let title = title
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .child(current.label.clone());
    let icon = Icon::new(AssetIcon::Images)
        .size(px(15.0))
        .flex_shrink_0()
        .text_color(p.text_muted);

    let row = h_flex().flex_shrink_0().gap(px(6.0)).items_center();
    let row = row.child(icon).child(title).child(div().flex_1().min_w_0());
    let row = row.child(zoom_bar).child(copy_btn);
    let row = row
        .when_some(svg_btn, |r, b| r.child(b))
        .when_some(png_btn, |r, b| r.child(b));
    let row = row
        .when_some(art_btn, |r, b| r.child(b))
        .when(len > 1, |row| {
            let pill = div()
                .px(px(6.0))
                .h(px(20.0))
                .rounded(px(5.0))
                .bg(p.row_hover);
            let pill = pill
                .border_1()
                .border_color(p.hairline)
                .flex()
                .items_center();
            let pill = pill
                .text_size(px(10.5))
                .text_color(p.text_muted)
                .child(format!("{} / {len}", cur + 1));
            row.child(pill)
                .child(icon_btn("lb-prev", IconName::ArrowLeft, p, move |cx| {
                    prev_st.update(cx, |s, cx| s.step_lightbox(-1, cx));
                }))
                .child(icon_btn("lb-next", IconName::ArrowRight, p, move |cx| {
                    next_st.update(cx, |s, cx| s.step_lightbox(1, cx));
                }))
        });
    row.child(icon_btn("lb-close", IconName::Close, p, move |cx| {
        close_st.update(cx, |s, cx| s.close_lightbox(cx));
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
    let wrap = div()
        .w_full()
        .flex_1()
        .min_h_0()
        .rounded(px(9.0))
        .overflow_hidden();
    wrap.border_1()
        .border_color(p.hairline)
        .flex()
        .child(stage)
        .into_any_element()
}

fn render_thumbs(
    images: &[LightboxImageItem],
    cur: usize,
    current_decoded: Option<&Arc<Image>>,
    state: &Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let mut thumbs = h_flex().id("lb-thumbs-strip").w_full().flex_shrink_0();
    thumbs = thumbs.gap(px(6.0)).pt(px(2.0)).overflow_x_scroll();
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
            .h(px(40.0));
        let thumb = thumb
            .flex_shrink_0()
            .rounded(px(6.0))
            .overflow_hidden()
            .cursor_pointer();
        let thumb = thumb
            .border_1()
            .border_color(if on { p.accent } else { p.hairline });
        let thumb = thumb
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

fn chip(
    id: &'static str,
    icon: Option<IconName>,
    label: &'static str,
    _p: SagePalette,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    Button::new(id)
        .xsmall()
        .ghost()
        .label(label)
        .when_some(icon, |b, ic| b.icon(ic))
        .on_click(move |_, _, cx| on_click(cx))
        .into_any_element()
}

fn icon_btn(
    id: &'static str,
    icon: IconName,
    _p: SagePalette,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .on_click(move |_, _, cx| on_click(cx))
        .into_any_element()
}
