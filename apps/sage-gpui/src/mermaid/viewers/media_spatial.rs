//! Spatial `(x%, y%)` pin & region (`rect`) annotation overlay and floating `Comment | Drag to chat` bar.

use gpui::{
    AnyElement, App, Bounds, Entity, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::SpatialAnchor;

use super::media_load::{LoadedMediaImage, MediaUiState};
use super::{ArtifactFile, MediaArtifactContext};
use crate::agent::artifact_surface::{ArtifactDragPayload, new_artifact_drag_ghost};
use crate::popover::BoundsCell;
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Labeled as _, picks, tinted_icon};

#[derive(Debug, Clone, Copy)]
pub(super) struct SpatialDraft {
    start: (f32, f32),
    cur: (f32, f32),
    start_px: Point<Pixels>,
    dragged: bool,
}

impl SpatialDraft {
    fn rect(self) -> (f32, f32, f32, f32) {
        let (x0, x1) = (self.start.0.min(self.cur.0), self.start.0.max(self.cur.0));
        let (y0, y1) = (self.start.1.min(self.cur.1), self.start.1.max(self.cur.1));
        (x0, y0, (x1 - x0).max(0.005), (y1 - y0).max(0.005))
    }
}

fn norm_point(pt: Point<Pixels>, b: Bounds<Pixels>) -> Option<(f32, f32)> {
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    let x = (f32::from(pt.x - b.origin.x) / w).clamp(0.0, 1.0);
    let y = (f32::from(pt.y - b.origin.y) / h).clamp(0.0, 1.0);
    (w > 1.0 && h > 1.0).then_some((x, y))
}

fn spatial_box(x: f32, y: f32, w: f32, h: f32, alpha: f32, p: SagePalette) -> gpui::Div {
    let d = div()
        .absolute()
        .left(relative(x))
        .top(relative(y))
        .w(relative(w))
        .h(relative(h));
    d.rounded(px(4.0))
        .bg(p.accent.opacity(alpha))
        .border_2()
        .border_color(p.accent)
}

pub(super) fn render_spatial_overlay(
    file: &ArtifactFile,
    ctx: &MediaArtifactContext,
    bounds: &BoundsCell,
    draft_state: &Entity<Option<SpatialDraft>>,
    annotate_mode: bool,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let (id, p) = (file.id.as_str(), file.palette);
    let parsed = ctx.spatial_notes.iter().filter_map(|n| {
        SpatialAnchor::parse(&n.anchor_kind, n.anchor_json.as_deref()).map(|a| (n, a))
    });
    let markers = parsed.enumerate().map(|(i, (note, a))| {
        let (num, nid, focus) = (i + 1, note.id.clone(), ctx.on_spatial_focus.clone());
        let pid = format!("{id}-spatial-pin-{num}");
        let b = h_flex()
            .id(SharedString::from(pid.clone()))
            .debug_selector(move || pid);
        let b = b
            .size(px(22.0))
            .rounded_full()
            .justify_center()
            .bg(p.accent);
        let b = b
            .border_2()
            .border_color(gpui::white())
            .shadow_sm()
            .cursor_pointer();
        let b = b
            .text_size(ui_px(10.5))
            .line_height(px(12.0))
            .font_weight(FontWeight::BOLD)
            .text_color(gpui::white())
            .labeled(format!("Spatial annotation {num}"));
        let b = b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let badge = b
            .on_click(move |_, w, cx| {
                cx.stop_propagation();
                focus(nid.clone(), w, cx);
            })
            .child(num.to_string());
        if let (Some(w), Some(h)) = (a.w, a.h) {
            let rid = format!("{id}-spatial-rect-{num}");
            let r = spatial_box(a.x, a.y, w, h, 0.16, p).id(SharedString::from(rid.clone()));
            let pin = div().absolute().left(px(-10.0)).top(px(-10.0)).child(badge);
            r.debug_selector(move || rid).child(pin).into_any_element()
        } else {
            let pos = div().absolute().left(relative(a.x)).top(relative(a.y));
            pos.ml(px(-11.0))
                .mt(px(-11.0))
                .child(badge)
                .into_any_element()
        }
    });
    let draft_rect = (*draft_state.read(cx)).filter(|d| d.dragged).map(|d| {
        let (x, y, w, h) = d.rect();
        spatial_box(x, y, w, h, 0.18, p).debug_selector(|| format!("{id}-spatial-draft"))
    });
    let capture = annotate_mode.then(|| {
        let (b1, b2, b3, on_create) = (
            bounds.clone(),
            bounds.clone(),
            bounds.clone(),
            ctx.on_spatial_create.clone(),
        );
        let cid = format!("{id}-spatial-capture");
        let cap = div()
            .id(SharedString::from(cid.clone()))
            .debug_selector(|| cid);
        let cap = cap.absolute().inset_0().cursor_crosshair();
        let on_down = window.listener_for(draft_state, move |d, ev: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if let Some(n) = b1.get().and_then(|b| norm_point(ev.position, b)) {
                *d = Some(SpatialDraft {
                    start: n,
                    cur: n,
                    start_px: ev.position,
                    dragged: false,
                });
                cx.notify();
            }
        });
        let on_move = window.listener_for(draft_state, move |d, ev: &MouseMoveEvent, _, cx| {
            if ev.pressed_button == Some(MouseButton::Left)
                && let Some(a) = d.as_mut()
                && let Some(n) = b2.get().and_then(|b| norm_point(ev.position, b))
            {
                let dx = f32::from(ev.position.x - a.start_px.x);
                let dy = f32::from(ev.position.y - a.start_px.y);
                a.dragged |= dx.hypot(dy) > 8.0;
                a.cur = n;
                cx.notify();
            }
        });
        let on_up = window.listener_for(draft_state, move |d, ev: &MouseUpEvent, w, cx| {
            cx.stop_propagation();
            let Some(mut fin) = d.take() else { return };
            if let Some(n) = b3.get().and_then(|b| norm_point(ev.position, b)) {
                fin.cur = n;
            }
            let anchor = if fin.dragged {
                let (x, y, rw, rh) = fin.rect();
                SpatialAnchor::rect(x, y, rw, rh)
            } else {
                SpatialAnchor::pin(fin.start.0, fin.start.1)
            };
            on_create(anchor, ev.position, w, cx);
            cx.notify();
        });
        cap.on_mouse_down(MouseButton::Left, on_down)
            .on_mouse_move(on_move)
            .on_mouse_up(MouseButton::Left, on_up)
    });
    div()
        .absolute()
        .inset_0()
        .children(capture)
        .children(draft_rect)
        .children(markers)
        .into_any_element()
}

pub(super) fn render_floating_action_bar(
    file: &ArtifactFile,
    loaded: Option<&LoadedMediaImage>,
    ui: &Entity<MediaUiState>,
    annotate_mode: bool,
    p: SagePalette,
) -> Option<AnyElement> {
    let (loaded, id) = (loaded?, &file.id);
    let sel_a = format!("{id}-annotate-toggle");
    let btn = Button::new(SharedString::from(sel_a.clone())).debug_selector(|| sel_a);
    let lbl = if annotate_mode {
        "Pin / Drag active"
    } else {
        "Comment"
    };
    let btn = btn
        .xsmall()
        .icon(AssetIcon::MessageSquare)
        .label(lbl)
        .on_click(picks(ui, |u, _, cx| {
            cx.stop_propagation();
            (u.annotate_mode, u.open_menu) = (!u.annotate_mode, None);
            cx.notify();
        }));
    let comment_btn = if annotate_mode {
        btn.primary()
    } else {
        btn.ghost()
    };
    let aid = file
        .media_ctx
        .as_ref()
        .map(|c| c.artifact_id.clone())
        .unwrap_or_else(|| id.clone());
    let drag = ArtifactDragPayload {
        artifact_id: aid,
        title: file.title.clone(),
        kind: "Image".into(),
        lang: file.language.clone(),
        content: file.text.to_string(),
        image: Some(loaded.raw.clone()),
    };
    let sel_d = format!("{id}-drag-chat");
    let h = h_flex()
        .id(SharedString::from(sel_d.clone()))
        .debug_selector(|| sel_d)
        .labeled("Drag to chat");
    let h = h
        .h(px(24.0))
        .px(px(8.0))
        .gap(px(4.0))
        .rounded_full()
        .cursor_grab();
    let h = h.text_size(ui_px(11.5)).text_color(p.text_secondary);
    let h = h.hover(|s| s.bg(p.row_hover).text_color(p.text_primary));
    let h = h.on_drag(drag, move |pl, _, _, cx| new_artifact_drag_ghost(pl, p, cx));
    let handle = h
        .child(tinted_icon(IconName::Plus, 11.5, p.accent_text))
        .child("Drag to chat");
    let bd = if annotate_mode {
        p.accent
    } else {
        p.hairline_strong
    };
    let pill = h_flex()
        .p(px(3.0))
        .gap(px(2.0))
        .rounded_full()
        .bg(p.popover.opacity(0.95));
    let pill = pill.border_1().border_color(bd).shadow_md();
    let pill = pill.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let sep = div().w(px(1.0)).h(px(14.0)).bg(p.hairline);
    let pill = pill.child(comment_btn).child(sep).child(handle);
    let bar = h_flex()
        .absolute()
        .bottom(px(10.0))
        .left_0()
        .right_0()
        .justify_center();
    Some(bar.child(pill).into_any_element())
}
