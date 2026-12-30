use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, prelude::*, px,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::ArtifactAnnotation;

use crate::agent::chat_pane::selectable_md::{SelectionCapture, SelectionScope};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{tinted_icon, words};

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

const SPATIAL_PREFIX: &str = "Spatial · v";

pub fn format_spatial_anchor(version: u64, x_pct: f32, y_pct: f32) -> String {
    let x = x_pct.clamp(0.0, 100.0);
    let y = y_pct.clamp(0.0, 100.0);
    format!("{SPATIAL_PREFIX}{} · x={x:.1}%, y={y:.1}%", version.max(1))
}

pub fn parse_spatial_anchor(anchor: &str) -> Option<(u64, f32, f32)> {
    let rest = anchor.trim().strip_prefix(SPATIAL_PREFIX)?;
    let (ver_str, coords) = rest.split_once(" · ")?;
    let version = ver_str.trim().parse::<u64>().ok()?;
    let (x_part, y_part) = coords.split_once(',')?;
    let x = x_part
        .trim()
        .strip_prefix("x=")?
        .strip_suffix('%')?
        .parse::<f32>()
        .ok()?;
    let y = y_part
        .trim()
        .strip_prefix("y=")?
        .strip_suffix('%')?
        .parse::<f32>()
        .ok()?;
    (x.is_finite() && y.is_finite()).then_some((version, x.clamp(0.0, 100.0), y.clamp(0.0, 100.0)))
}

pub(super) fn spatial_notes_for(
    pane: &AgentRightPane,
    artifact_id: &str,
) -> Vec<(ArtifactAnnotation, f32, f32)> {
    pane.artifact_annotations
        .store
        .open_notes_for(artifact_id)
        .into_iter()
        .filter_map(|note| {
            let (_, x, y) = parse_spatial_anchor(&note.anchor)?;
            Some((note, x, y))
        })
        .collect()
}

pub(super) fn render_html_spatial_overlay(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let active = pane.html_spatial_comment_mode;
    let pins = spatial_notes_for(pane, &sel.id);
    let (pw, ph) = pane.artifact_annotations.preview_size();
    let art_for_click = sel.clone();
    let toggle = h_flex()
        .id("rp-art-spatial-toggle")
        .debug_selector(|| "rp-art-spatial-toggle".into())
        .absolute()
        .top(px(8.0))
        .right(px(8.0))
        .h(px(26.0))
        .px(px(9.0))
        .gap(px(5.0))
        .rounded_full()
        .border_1()
        .border_color(if active { p.accent } else { p.hairline_strong })
        .bg(if active { p.accent_surface } else { p.composer })
        .shadow_sm()
        .cursor_pointer()
        .hover(|h| {
            h.bg(if active {
                p.accent_surface
            } else {
                p.row_hover
            })
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, _, cx| {
            this.html_spatial_comment_mode = !this.html_spatial_comment_mode;
            cx.notify();
        }))
        .child(tinted_icon(
            AssetIcon::MapPin,
            12.0,
            if active { p.accent_text } else { p.text_muted },
        ))
        .child(
            words(
                11.0,
                if active {
                    p.accent_text
                } else {
                    p.text_primary
                },
                if active {
                    "Click canvas to pin"
                } else {
                    "Pin comment"
                },
            )
            .font_weight(FontWeight::MEDIUM),
        );
    let pin_markers = pins
        .into_iter()
        .enumerate()
        .map(|(idx, (note, x_pct, y_pct))| {
            let note_id = note.id.clone();
            let left_px = ((x_pct / 100.0) * pw.max(240.0) - 11.0).max(2.0);
            let top_px = ((y_pct / 100.0) * ph.max(180.0) - 11.0).max(2.0);
            let ord = idx + 1;
            div()
                .id(SharedString::from(format!("rp-art-spatial-pin-{ord}")))
                .debug_selector(move || format!("rp-art-spatial-pin-{ord}"))
                .absolute()
                .left(px(left_px))
                .top(px(top_px))
                .size(px(22.0))
                .rounded_full()
                .bg(p.accent)
                .border_1()
                .border_color(p.window)
                .shadow_sm()
                .flex()
                .items_center()
                .justify_center()
                .text_size(ui_px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.window)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_artifact_annotation(&note_id, cx);
                }))
                .child(ord.to_string())
        });
    let capture_layer = active.then(|| {
        div()
            .id("rp-art-spatial-capture")
            .debug_selector(|| "rp-art-spatial-capture".into())
            .absolute()
            .inset_0()
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let bounds = this.artifact_annotations.preview_bounds.get();
                    let bw = f32::from(bounds.size.width).max(1.0);
                    let bh = f32::from(bounds.size.height).max(1.0);
                    let x_pct = ((f32::from(ev.position.x - bounds.origin.x) / bw) * 100.0)
                        .clamp(0.0, 100.0);
                    let y_pct = ((f32::from(ev.position.y - bounds.origin.y) / bh) * 100.0)
                        .clamp(0.0, 100.0);
                    let anchor_label =
                        format_spatial_anchor(u64::from(active_version.max(1)), x_pct, y_pct);
                    let capture = SelectionCapture {
                        selected_text: format!("Canvas point ({x_pct:.1}%, {y_pct:.1}%)"),
                        anchor_position: ev.position,
                        scope: SelectionScope::ArtifactPane,
                        source_range: None,
                        occurrence: Some(0),
                        source_item_id: None,
                    };
                    this.html_spatial_comment_mode = false;
                    this.open_artifact_comment_with_anchor(
                        capture,
                        &art_for_click,
                        active_version,
                        Some(anchor_label),
                        window,
                        cx,
                    );
                }),
            )
    });
    div()
        .absolute()
        .inset_0()
        .children(capture_layer)
        .children(pin_markers)
        .child(toggle)
        .into_any_element()
}
