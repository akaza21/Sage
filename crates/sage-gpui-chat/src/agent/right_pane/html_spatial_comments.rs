use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::ArtifactAnnotation;

use sage_gpui_core::image_helpers::format_byte_size;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{copy_and_toast, tinted_icon, words};
use sage_gpui_diagrams::mermaid::export::export_raw_bytes;

use super::AgentRightPane;
use super::artifacts::ChatArtifact;

const SPATIAL_PREFIX: &str = "Spatial · v";

pub(super) fn format_spatial_anchor(version: u64, x_px: f32, y_px: f32) -> String {
    let x = x_px.max(0.0);
    let y = y_px.max(0.0);
    format!(
        "{SPATIAL_PREFIX}{} · x={x:.0}px, y={y:.0}px",
        version.max(1)
    )
}

pub(super) fn parse_spatial_anchor(anchor: &str) -> Option<(u64, f32, f32)> {
    let rest = anchor.trim().strip_prefix(SPATIAL_PREFIX)?;
    let (ver_str, coords) = rest.split_once(" · ")?;
    let version = ver_str.trim().parse::<u64>().ok()?;
    let (x_part, y_part) = coords.split_once(',')?;
    let x = x_part
        .trim()
        .strip_prefix("x=")?
        .strip_suffix("px")?
        .parse::<f32>()
        .ok()?;
    let y = y_part
        .trim()
        .strip_prefix("y=")?
        .strip_suffix("px")?
        .parse::<f32>()
        .ok()?;
    (x.is_finite() && y.is_finite() && x >= 0.0 && y >= 0.0).then_some((version, x, y))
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
    scroll: (f32, f32),
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let active = pane.html_ui.spatial_comment_mode;
    let pins = spatial_notes_for(pane, &sel.id);
    let (pw, ph) = pane.artifact_annotations.preview_size();
    let (sx, sy) = scroll;
    let art_for_click = sel.clone();
    let chat_id = pane
        .state
        .read(cx)
        .active_chat_id
        .clone()
        .unwrap_or_default();
    let owner_key = super::artifact_sync::HtmlSlotKey {
        chat_id,
        artifact_id: sel.id.clone(),
    };
    let export_ref = pane
        .html_ui
        .pending_export
        .as_ref()
        .filter(|e| e.owner == owner_key);
    let toggle = h_flex()
        .id("rp-art-spatial-toggle")
        .debug_selector(|| "rp-art-spatial-toggle".into())
        .absolute()
        .bottom(px(if export_ref.is_some() { 54.0 } else { 10.0 }))
        .right(px(20.0))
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
            this.html_ui.spatial_comment_mode = !this.html_ui.spatial_comment_mode;
            cx.notify();
        }))
        .child(tinted_icon(
            AssetIcon::Pin,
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
        .filter_map(|(idx, (note, doc_x, doc_y))| {
            let vx = doc_x - sx;
            let vy = doc_y - sy;
            if vx < -12.0
                || vy < -12.0
                || (pw > 0.0 && vx > pw + 12.0)
                || (ph > 0.0 && vy > ph + 12.0)
            {
                return None;
            }
            let note_id = note.id.clone();
            let ord = idx + 1;
            Some(
                div()
                    .id(SharedString::from(format!("rp-art-spatial-pin-{ord}")))
                    .debug_selector(move || format!("rp-art-spatial-pin-{ord}"))
                    .absolute()
                    .left(px((vx - 11.0).max(2.0)))
                    .top(px((vy - 11.0).max(2.0)))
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
                    .child(ord.to_string()),
            )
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
                    let doc_x = (f32::from(ev.position.x - bounds.origin.x) + sx).max(0.0);
                    let doc_y = (f32::from(ev.position.y - bounds.origin.y) + sy).max(0.0);
                    let anchor_label =
                        format_spatial_anchor(u64::from(active_version.max(1)), doc_x, doc_y);
                    let quote = format!("Canvas point ({doc_x:.0}px, {doc_y:.0}px)");
                    let pos =
                        crate::agent::chat_pane::annotations::point_in_pane(ev.position, bounds);
                    this.html_ui.spatial_comment_mode = false;
                    this.open_comment_composer(
                        &art_for_click,
                        active_version,
                        (quote, anchor_label.clone(), anchor_label, pos),
                        None,
                        window,
                        cx,
                    );
                }),
            )
    });
    let export_bar = export_ref.map(|exp| {
        let save_exp = exp.clone();
        let copy_exp = exp.clone();
        let summary = format!(
            "Export ready: {} ({})",
            exp.filename,
            format_byte_size(exp.content.len())
        );
        h_flex()
            .id("rp-art-export-confirm")
            .debug_selector(|| "rp-art-export-confirm".into())
            .absolute()
            .bottom(px(10.0))
            .left(px(10.0))
            .right(px(10.0))
            .px(px(10.0))
            .py(px(7.0))
            .gap(px(8.0))
            .justify_between()
            .rounded(px(8.0))
            .bg(p.composer)
            .border_1()
            .border_color(p.accent)
            .shadow_sm()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(words(11.5, p.text_primary, summary).truncate())
            .child(
                h_flex()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child(
                        Button::new("rp-art-export-save")
                            .xsmall()
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.html_ui.pending_export = None;
                                export_raw_bytes(
                                    save_exp.content.clone().into_bytes(),
                                    &save_exp.filename,
                                    &save_exp.filename,
                                    this.state.clone(),
                                    window,
                                    cx,
                                );
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rp-art-export-copy")
                            .xsmall()
                            .label("Copy")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.html_ui.pending_export = None;
                                let msg = format!("Copied {}", copy_exp.filename);
                                copy_and_toast(&this.state, copy_exp.content.clone(), &msg, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("rp-art-export-dismiss")
                            .xsmall()
                            .ghost()
                            .label("Dismiss")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.html_ui.pending_export = None;
                                cx.notify();
                            })),
                    ),
            )
    });
    div()
        .absolute()
        .inset_0()
        .children(capture_layer)
        .children(pin_markers)
        .child(toggle)
        .children(export_bar)
        .into_any_element()
}

pub(super) fn render_html_live_page(
    pane: &mut AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    use super::artifact_writing::{render_reading, render_unsaved_text};
    use sage_gpui_diagrams::mermaid::viewers::render_html_preview;

    let live = match &pane.html_live {
        Some((_, Ok(preview))) => Ok(preview),
        Some((_, Err(reason))) => Err(reason.as_str()),
        None => Err("Sandboxed preview is not running."),
    };
    let html = render_html_preview(&format!("rp-art-v-{}", sel.id), live, p, cx);
    let is_drawn = live.map_or(true, |preview| preview.shows_page(cx));
    let code = pane.reading.keeps_code_until(is_drawn).then(|| {
        let text = render_unsaved_text(pane, sel, p);
        let code = render_reading(pane, text, None, p);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.window)
            .child(code)
    });
    let scroll = match &pane.html_live {
        Some((_, Ok(preview))) => preview.scroll_offset(cx),
        _ => (0.0, 0.0),
    };
    let spatial = render_html_spatial_overlay(pane, sel, active_version, scroll, p, cx);
    div()
        .size_full()
        .relative()
        .child(html)
        .children(code)
        .child(spatial)
        .into_any_element()
}
