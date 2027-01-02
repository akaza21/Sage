//! Image & Media viewer stage, hover-reveal alpha backdrop, keyboard pan, animated pause-on-hide,
//! spatial pin/rect overlay, virtualized Canvas gallery with bounded thumbnail LRU, and drag-to-chat.

use gpui::{
    AnyElement, App, Entity, FontWeight, ImageSource, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ObjectFit, ParentElement as _, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window, div, img,
    prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::{h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::chosen_zoom::StagePlace;
use super::super::normalize::compute_diagram_display_layout;
use super::super::zoom_pan::ZoomPanState;
use super::super::zoom_stage::{ZoomStageOptions, ZoomStageState, render_zoom_stage};
use super::media_chrome::{render_media_menu, render_media_toolbar};
use super::media_load::{BackdropMode, CanvasThumbCache, MediaImageState, MediaUiState};
use super::media_spatial::{SpatialDraft, render_floating_action_bar, render_spatial_overlay};
use super::{ArtifactFile, MediaArtifactContext};
use sage_gpui_core::artifacts::{ArtifactDragPayload, new_artifact_drag_ghost};
use sage_gpui_core::image_helpers::render_checkerboard_backdrop;
use sage_gpui_core::popover::{BoundsCell, bounds_tracker};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

const STAGE: (f32, f32) = (640.0, 400.0);
const PAN_STEP: f32 = 48.0;
const CANVAS_COLS: usize = 3;

pub(super) struct ImageViewer(pub ArtifactFile);

impl RenderOnce for ImageViewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (file, p, id) = (&self.0, self.0.palette, &self.0.id);
        let (pid, chat) = {
            let s = file.state.read(cx);
            (
                s.active_project
                    .as_ref()
                    .map(|x| x.id.clone())
                    .unwrap_or_default(),
                s.active_chat_id.clone(),
            )
        };
        let chat_key = chat.as_deref().unwrap_or_default();
        let keyed = |name| SharedString::from(format!("img-{name}-{chat_key}-{id}"));
        let place = StagePlace {
            chat: chat.clone(),
            stage: id.clone(),
        };
        let loader = window.use_keyed_state(keyed("loader"), cx, |_, cx| MediaImageState::new(cx));
        loader.update(cx, |m, cx| m.sync(&pid, &file.text, &file.state, cx));
        let stage = window.use_keyed_state(keyed("stage"), cx, |_, cx| {
            ZoomStageState::kept_at_or(place.clone(), ZoomPanState::default(), cx)
        });
        let ui = window.use_keyed_state(keyed("ui"), cx, |_, cx| MediaUiState::new(place, cx));
        let draft = window.use_keyed_state(keyed("spatial-draft"), cx, |_, _| None::<SpatialDraft>);
        let img_bounds =
            window.use_keyed_state(keyed("img-bounds"), cx, |_, _| BoundsCell::default());

        let (loaded, loading, error) = {
            let m = loader.read(cx);
            (m.loaded.clone(), m.is_loading(), m.error.clone())
        };
        let (canvas, backdrop, open_menu, annotate, playing, hovered, focus) = {
            let u = ui.read(cx);
            (
                u.canvas_mode,
                u.backdrop,
                u.open_menu,
                u.annotate_mode,
                u.playing,
                u.hovered,
                u.focus.clone(),
            )
        };
        let top_bar = render_media_toolbar(file, loaded.as_ref(), &ui, &stage, p, cx);
        let menu =
            open_menu.map(|m| render_media_menu(file, loaded.as_ref(), m, &ui, &stage, window, cx));
        let body: AnyElement = if canvas {
            file.media_ctx.as_ref().map_or_else(
                || div().h(px(STAGE.1)).into_any_element(),
                |ctx| render_canvas_gallery(file, ctx, &pid, &ui, p, window, cx),
            )
        } else {
            let (vp, room) = {
                let s = stage.read(cx);
                let r = s.bounds.get().map_or(STAGE, |b| {
                    (
                        f32::from(b.size.width).max(160.0),
                        f32::from(b.size.height).max(120.0),
                    )
                });
                (s.viewport, r)
            };
            let dims = loaded.as_ref().and_then(|d| d.dimensions);
            let (w, h) = dims.map_or((640.0, 360.0), |(w, h)| (w as f32, h as f32));
            let shown_scale =
                compute_diagram_display_layout(w, h, room, vp.fit_mode, vp.zoom).effective_scale;
            let picture: AnyElement = if let Some(d) = loaded.as_ref() {
                let paused = d.frame_count > 1 && (!playing || !window.is_window_active());
                let frame = paused
                    .then(|| d.paused_frame.clone())
                    .flatten()
                    .unwrap_or_else(|| d.animated.clone());
                let scale = if vp.fit_mode { shown_scale } else { vp.zoom };
                let el = img(ImageSource::Render(frame))
                    .id(keyed("frame"))
                    .debug_selector(|| format!("{id}-img"));
                let el = el.object_fit(ObjectFit::Contain).flex_shrink_0();
                el.w(px((w * scale).max(1.0)))
                    .h(px((h * scale).max(1.0)))
                    .into_any_element()
            } else {
                let msg = if loading {
                    "Loading image…".to_owned()
                } else {
                    error
                        .clone()
                        .unwrap_or_else(|| "Image preview unavailable.".to_owned())
                };
                div()
                    .text_size(ui_px(12.0))
                    .text_color(p.text_muted)
                    .child(msg)
                    .into_any_element()
            };
            let reveal = (hovered || focus.is_focused(window))
                && loaded.as_ref().is_some_and(|d| d.has_alpha);
            let stage_backdrop = match backdrop {
                BackdropMode::Checker => Some(
                    div()
                        .debug_selector(|| format!("{id}-bg-checker-active"))
                        .absolute()
                        .inset_0()
                        .child(render_checkerboard_backdrop(p))
                        .into_any_element(),
                ),
                BackdropMode::Dark => Some(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(p.media_stage_dark())
                        .into_any_element(),
                ),
                BackdropMode::Light => Some(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(p.media_stage_light())
                        .into_any_element(),
                ),
                BackdropMode::Auto if reveal => Some(render_checkerboard_backdrop(p)),
                BackdropMode::Auto => None,
            };
            let bounds_cell = img_bounds.read(cx).clone();
            let spatial = file
                .media_ctx
                .as_ref()
                .filter(|_| loaded.is_some())
                .map(|ctx| {
                    render_spatial_overlay(file, ctx, &bounds_cell, &draft, annotate, window, cx)
                });
            let content = div()
                .relative()
                .flex_shrink_0()
                .child(picture)
                .child(bounds_tracker(bounds_cell))
                .children(spatial)
                .into_any_element();
            let opts = ZoomStageOptions {
                id: id.clone(),
                height: None,
                heights: None,
                base_size: (w, h),
                default_viewport: STAGE,
                shown_scale,
                hit_index: None,
                backdrop: stage_backdrop,
            };
            let stage_el = render_zoom_stage(opts, &stage, content, p, window, cx);
            let (st_k, ui_k, ui_h, foc_c) = (stage.clone(), ui.clone(), ui.clone(), focus.clone());
            let wrap = v_flex()
                .id(SharedString::from(format!("{id}-stage-wrap")))
                .relative()
                .overflow_hidden()
                .rounded_b(px(8.0))
                .w_full()
                .h(px(STAGE.1));
            let wrap = wrap.track_focus(&focus).on_hover(move |e, _, cx| {
                ui_h.update(cx, |u, cx| {
                    if u.hovered != *e {
                        u.hovered = *e;
                        cx.notify();
                    }
                });
            });
            let wrap = wrap.on_mouse_down(MouseButton::Left, move |_, w, cx| {
                w.focus(&foc_c, cx);
            });
            let wrap =
                wrap.on_key_down(
                    move |ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                        k @ ("left" | "right" | "up" | "down") => {
                            let (dx, dy) = match k {
                                "left" => (PAN_STEP, 0.0),
                                "right" => (-PAN_STEP, 0.0),
                                "up" => (0.0, PAN_STEP),
                                _ => (0.0, -PAN_STEP),
                            };
                            st_k.update(cx, |s, cx| {
                                if !s.viewport.fit_mode {
                                    s.step(
                                        |v| {
                                            v.pan_x += dx;
                                            v.pan_y += dy;
                                        },
                                        cx,
                                    );
                                }
                            });
                            cx.stop_propagation();
                        }
                        "0" => {
                            st_k.update(cx, |s, cx| s.step(|v| *v = ZoomPanState::default(), cx));
                            cx.stop_propagation();
                        }
                        "escape" => {
                            ui_k.update(cx, |u, cx| {
                                u.annotate_mode = false;
                                cx.notify();
                            });
                            cx.stop_propagation();
                        }
                        _ => {}
                    },
                );
            let bar = render_floating_action_bar(file, loaded.as_ref(), &ui, annotate, p);
            wrap.child(stage_el).children(bar).into_any_element()
        };
        let card = file.card().relative().child(top_bar);
        card.child(div().relative().w_full().child(body).children(menu))
    }
}

fn render_canvas_gallery(
    file: &ArtifactFile,
    ctx: &MediaArtifactContext,
    pid: &str,
    ui: &Entity<MediaUiState>,
    p: SagePalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (vid, items) = (file.id.clone(), ctx.gallery_items.clone());
    if items.is_empty() {
        let e = v_flex()
            .flex_1()
            .h(px(360.0))
            .items_center()
            .justify_center()
            .gap(px(8.0));
        let e = e.child(tinted_icon(AssetIcon::Images, 24.0, p.text_muted));
        return e
            .child(words(12.0, p.text_muted, "No images in this chat yet."))
            .into_any_element();
    }
    let thumbs = window.use_keyed_state(
        SharedString::from(format!("media-gal-thumbs-{vid}")),
        cx,
        |_, cx| CanvasThumbCache::new(cx),
    );
    let row_count = items.len().div_ceil(CANVAS_COLS);
    let (pid, state, on_sel, ui) = (
        pid.to_owned(),
        file.state.clone(),
        ctx.on_select_gallery_artifact.clone(),
        ui.clone(),
    );
    let sel = format!("{vid}-canvas-grid");
    let list = uniform_list(
        SharedString::from(sel.clone()),
        row_count,
        move |range, _, cx| {
            range
                .map(|row_idx| {
                    let start = row_idx * CANVAS_COLS;
                    let end = (start + CANVAS_COLS).min(items.len());
                    let row_tiles = (start..end).map(|idx| {
                        let item = &items[idx];
                        let key =
                            thumbs.update(cx, |c, cx| c.ensure(&pid, &item.content, &state, cx));
                        let thumb: AnyElement = match thumbs.read(cx).get(key) {
                            Some(frame) => img(ImageSource::Render(frame))
                                .size_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element(),
                            None => h_flex()
                                .size_full()
                                .justify_center()
                                .child(tinted_icon(AssetIcon::Images, 20.0, p.text_dim))
                                .into_any_element(),
                        };
                        let drag = ArtifactDragPayload {
                            artifact_id: item.id.clone(),
                            title: item.title.clone(),
                            kind: "Image".into(),
                            lang: item.lang.clone(),
                            image: None,
                        };
                        let tid = format!("{vid}-canvas-tile-{idx}");
                        let grp = SharedString::from(format!("{tid}-grp"));
                        let (sel_id, on_sel, ui_c) = (item.id.clone(), on_sel.clone(), ui.clone());
                        let chk = div()
                            .absolute()
                            .inset_0()
                            .opacity(0.0)
                            .group_hover(grp.clone(), |d| d.opacity(1.0));
                        let inner = div()
                            .relative()
                            .size_full()
                            .p(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center();
                        let preview = div()
                            .relative()
                            .w_full()
                            .h(px(116.0))
                            .bg(p.window)
                            .overflow_hidden()
                            .child(chk.child(render_checkerboard_backdrop(p)))
                            .child(inner.child(thumb));
                        let (wt, fg) = if item.selected {
                            (FontWeight::SEMIBOLD, p.accent_text)
                        } else {
                            (FontWeight::MEDIUM, p.text_primary)
                        };
                        let lbl = div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_px(11.5))
                            .font_weight(wt)
                            .text_color(fg)
                            .child(item.title.clone());
                        let ftr = h_flex()
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .border_t_1()
                            .border_color(p.hairline)
                            .child(lbl);
                        let card = v_flex()
                            .id(SharedString::from(tid.clone()))
                            .debug_selector(move || tid)
                            .group(grp)
                            .w(px(156.0))
                            .rounded(px(10.0))
                            .overflow_hidden()
                            .bg(p.subcard)
                            .cursor_pointer();
                        let card = if item.selected {
                            card.border_2().border_color(p.accent)
                        } else {
                            card.border_1()
                                .border_color(p.hairline_strong)
                                .hover(|h| h.border_color(p.accent.opacity(0.6)))
                        };
                        card.on_drag(drag, move |pl, _, _, cx| new_artifact_drag_ghost(pl, p, cx))
                            .on_click(move |_, w, cx| {
                                on_sel(sel_id.clone(), w, cx);
                                ui_c.update(cx, |u, cx| {
                                    u.canvas_mode = false;
                                    cx.notify();
                                });
                            })
                            .child(preview)
                            .child(ftr)
                    });
                    h_flex()
                        .w_full()
                        .gap(px(12.0))
                        .px(px(14.0))
                        .pb(px(12.0))
                        .when(row_idx == 0, |r| r.pt(px(14.0)))
                        .children(row_tiles)
                })
                .collect()
        },
    )
    .h(px(STAGE.1))
    .w_full();
    div()
        .debug_selector(|| sel)
        .w_full()
        .h(px(STAGE.1))
        .bg(p.window)
        .rounded_b(px(8.0))
        .overflow_hidden()
        .child(list)
        .into_any_element()
}
