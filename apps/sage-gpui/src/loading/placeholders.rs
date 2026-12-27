//! Shared delayed-loading skeleton, load-failure retry card, and sending button pill (`P2-4`, `P2-5`).

use gpui::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled, div, px,
};
use gpui_component::{h_flex, v_flex};

use super::{DelayedPhase, SpinnerSize, render_list_skeleton_view, render_spinner};
use crate::theme::{SagePalette, ui_px};

pub type RetryCallback = Box<dyn Fn(&mut App) + 'static>;

/// Renders a vertical stack of stepped-pulse list skeleton rows driven by ONE shared timer view
/// with the standard 300 ms `SHOW_DELAY` (`P2-5`, `P2-8`, `loading-states-spec.md` rule 2).
pub fn render_list_skeleton(
    id_prefix: impl Into<SharedString>,
    rows: usize,
    palette: SagePalette,
    visible: bool,
) -> AnyElement {
    render_list_skeleton_view(
        ElementId::from(id_prefix.into()),
        rows,
        &palette,
        visible,
        true,
    )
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
    render_delayed_loading_box_with_key(id, id, rows, phase, palette, on_retry)
}

/// Variant taking a caller-unique animation key (`P2-5`) while preserving the stable `id` prefix.
pub fn render_delayed_loading_box_with_key(
    id: &'static str,
    anim_key: impl Into<SharedString>,
    rows: usize,
    phase: DelayedPhase,
    palette: SagePalette,
    on_retry: Option<RetryCallback>,
) -> AnyElement {
    let mut col = v_flex().w_full().gap(px(10.0));
    if phase == DelayedPhase::Hidden {
        return col.into_any_element();
    }
    col = col.child(render_list_skeleton_view(
        ElementId::from(anim_key.into()),
        rows,
        &palette,
        true,
        false,
    ));
    if phase == DelayedPhase::Slow {
        let mut row = h_flex()
            .debug_selector(move || format!("{id}-slow"))
            .gap(px(8.0))
            .items_center()
            .text_xs()
            .text_color(palette.text_muted)
            .child("Taking longer than usual…");
        if let Some(retry) = on_retry {
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-retry")))
                    .debug_selector(move || format!("{id}-retry"))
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
        .text_size(ui_px(12.0))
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
