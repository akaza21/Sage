//! Shared delayed-loading skeleton, load-failure retry card, and sending button pill (`P2-4`, `P2-5`).

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, px,
};
use gpui_component::{IconName, h_flex, v_flex};

use super::{DelayedPhase, SpinnerSize, render_list_skeleton_view, render_spinner};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{CanDisable, action_button, marked_button, words};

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
            .child(words(12.0, palette.text_muted, "Taking longer than usual…"));
        row = row.children(on_retry.map(|retry| retry_button(id, palette, retry)));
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
    v_flex()
        .w_full()
        .items_start()
        .gap(px(8.0))
        .child(words(12.0, palette.danger, message))
        .children(on_retry.map(|retry| retry_button(id, palette, retry)))
        .into_any_element()
}

fn retry_button(id: &str, palette: SagePalette, retry: RetryCallback) -> CanDisable {
    let id = format!("{id}-retry");
    let icon = IconName::RefreshCw;
    action_button(id, "Retry", icon, false, palette, move |_, _, cx| retry(cx))
}

/// One line that waits: the ring beside words that end in `…`.
pub fn loading_line(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    palette: &SagePalette,
) -> Div {
    let color = palette.text_muted;
    h_flex()
        .gap(px(6.0))
        .child(render_spinner(id, SpinnerSize::Xs, color, true))
        .child(words(12.0, color, text.into()).min_w_0())
}

/// An [`action_button`] whose own action runs: the ring takes the place of its icon.
pub fn busy_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    palette: SagePalette,
) -> CanDisable {
    let id = id.into();
    let spinner = SharedString::from(format!("{id}-spinner"));
    let ring = render_spinner(spinner, SpinnerSize::Xs, palette.text_muted, true);
    marked_button(id, label.into(), ring, true, palette, |_, _, _| {})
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
