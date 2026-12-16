//! Shared delayed-loading skeleton, load-failure retry card, and sending button pill (`P2-4`, `P2-5`).

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled, div, px,
};
use gpui_component::{h_flex, v_flex};

use super::{DelayedPhase, SpinnerSize, render_skeleton, render_spinner};
use crate::theme::SagePalette;

pub type RetryCallback = Box<dyn Fn(&mut App) + 'static>;

/// Renders a vertical stack of stepped-pulse list skeleton rows (`loading-states-spec.md` rule 2).
pub fn render_list_skeleton(
    id_prefix: impl Into<SharedString>,
    rows: usize,
    palette: SagePalette,
    visible: bool,
) -> AnyElement {
    const WIDTHS: [f32; 6] = [180.0, 220.0, 150.0, 200.0, 165.0, 210.0];
    let prefix = id_prefix.into();
    let count = rows.clamp(1, 6);
    let mut col = v_flex().w_full().gap(px(8.0));
    for idx in 0..count {
        col = col.child(render_skeleton(
            SharedString::from(format!("{prefix}-{idx}")),
            px(WIDTHS[idx % WIDTHS.len()]),
            px(12.0),
            px(4.0),
            &palette,
            visible,
        ));
    }
    col.into_any_element()
}

/// Shared delayed-loading placeholder (`Hidden` -> blank, `Active` -> skeleton, `Slow` -> skeleton
/// plus quiet slow-wait hint and optional `Retry` button) (`P2-5`).
pub fn render_delayed_loading_box(
    id: &'static str,
    rows: usize,
    phase: DelayedPhase,
    palette: SagePalette,
    on_retry: Option<RetryCallback>,
) -> AnyElement {
    let mut col = v_flex().w_full().gap(px(10.0));
    if phase == DelayedPhase::Hidden {
        return col.into_any_element();
    }
    col = col.child(render_list_skeleton(id, rows, palette, true));
    if phase == DelayedPhase::Slow {
        let mut row = h_flex()
            .gap(px(8.0))
            .items_center()
            .text_xs()
            .text_color(palette.text_muted)
            .child("Taking longer than usual…");
        if let Some(retry) = on_retry {
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-retry")))
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(palette.hairline)
                    .cursor_pointer()
                    .text_color(palette.text_secondary)
                    .on_click(move |_, _, cx| retry(cx))
                    .child("Retry"),
            );
        }
        col = col.child(row);
    }
    col.into_any_element()
}

/// Shared calm load-failure card with an optional `Retry` action (`P2-5`).
pub fn render_load_error_box(
    id: &'static str,
    message: String,
    palette: SagePalette,
    on_retry: Option<RetryCallback>,
) -> AnyElement {
    let mut col = v_flex()
        .w_full()
        .gap(px(8.0))
        .child(div().text_xs().text_color(palette.danger).child(message));
    if let Some(retry) = on_retry {
        col = col.child(
            div()
                .id(SharedString::from(format!("{id}-retry")))
                .w(px(68.0))
                .h(px(26.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_xs()
                .text_color(palette.text_primary)
                .on_click(move |_, _, cx| retry(cx))
                .child("Retry"),
        );
    }
    col.into_any_element()
}

/// Renders a disabled primary-accent `"Sending…"` pill with the shared `Xs` spinner (`P2-4`).
pub fn render_sending_pill(
    id: impl Into<ElementId>,
    selector: &'static str,
    label: &'static str,
    palette: &SagePalette,
) -> AnyElement {
    let id = id.into();
    h_flex()
        .id(id.clone())
        .debug_selector(move || selector.into())
        .h(px(28.0))
        .px(px(12.0))
        .gap(px(6.0))
        .rounded(px(6.0))
        .bg(palette.accent.opacity(0.65))
        .items_center()
        .text_size(px(12.0))
        .text_color(palette.text_inverse)
        .child(render_spinner(
            id,
            SpinnerSize::Xs,
            palette.text_inverse,
            true,
        ))
        .child(label)
        .into_any_element()
}
