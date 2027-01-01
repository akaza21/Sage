use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Task, prelude::FluentBuilder as _, px,
};

use sage_gpui_core::state::{ToastMessage, WorkbenchState};
use sage_gpui_core::theme::SagePalette;

use super::messages::message_card;

pub(super) fn sync_toast_timers<V: 'static>(
    toast_timers: &mut HashMap<u64, Task<()>>,
    state: &Entity<WorkbenchState>,
    cx: &mut Context<V>,
) {
    let toasts = state.read(cx).toasts.iter();
    let passing: HashMap<u64, bool> = toasts
        .filter(|toast| !toast.in_progress && toast.action.is_none())
        .map(|toast| (toast.id, toast.is_error))
        .collect();
    toast_timers.retain(|id, _| passing.contains_key(id));
    for (id, is_error) in passing {
        toast_timers.entry(id).or_insert_with(|| {
            let shown_for = Duration::from_secs(if is_error { 10 } else { 4 });
            let state = state.clone();
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(shown_for).await;
                state.update(cx, |s, cx| s.dismiss_toast(id, cx));
            })
        });
    }
}

pub(super) fn render_toasts(
    state: &Entity<WorkbenchState>,
    corner: Div,
    toasts: Vec<ToastMessage>,
    undo_notices: Vec<AnyElement>,
    palette: SagePalette,
) -> impl IntoElement {
    corner
        .debug_selector(|| "workbench-toast-stack".into())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(undo_notices)
        .children(toasts.into_iter().map(|toast| {
            let is_error = toast.is_error;
            message_card("toast", toast, state, palette)
                .rounded(px(8.0))
                .border_1()
                .border_color(palette.hairline_strong)
                .bg(palette.popover)
                .when(is_error, |card| {
                    card.bg(palette.danger_surface).border_color(palette.danger)
                })
                .shadow_md()
        }))
}
