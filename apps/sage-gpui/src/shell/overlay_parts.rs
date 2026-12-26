use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, Task, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use crate::state::{ArchivedUndo, ToastMessage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ghost_icon_button, picks};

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

type UndoAction = fn(&mut WorkbenchState, &mut Context<WorkbenchState>);

fn undo_toast(
    id: &'static str,
    message: String,
    [undo, keep]: [UndoAction; 2],
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> impl IntoElement + use<> {
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .gap_2()
        .px_3()
        .py_2()
        .rounded(px(10.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .child(
            Icon::new(IconName::Inbox)
                .small()
                .flex_shrink_0()
                .text_color(palette.accent),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_primary)
                .child(message),
        )
        .child(
            h_flex()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new(format!("{id}-btn"))
                        .debug_selector(move || format!("{id}-btn"))
                        .ghost()
                        .xsmall()
                        .label("Undo")
                        .bg(palette.fill_soft)
                        .on_click(picks(state, move |s, _, cx| undo(s, cx))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(move || format!("{id}-dismiss"))
                        .child(
                            ghost_icon_button(format!("{id}-dismiss"), IconName::Close, "Dismiss")
                                .on_click(picks(state, move |s, _, cx| keep(s, cx))),
                        ),
                ),
        )
}

pub(super) fn render_toasts(
    state: &Entity<WorkbenchState>,
    corner: Div,
    toasts: Vec<ToastMessage>,
    undo_archive: Option<&ArchivedUndo>,
    marked_done: Option<usize>,
    palette: SagePalette,
) -> impl IntoElement {
    let undo_row = undo_archive.map(|undo| {
        let message = format!("Archived {}", undo.title);
        let keep: UndoAction = |state, cx| {
            state.undo_archive = None;
            cx.notify();
        };
        let actions = [WorkbenchState::restore_last_archived, keep];
        undo_toast("toast-undo-archive", message, actions, state, palette)
    });
    let marked_done_row = marked_done.map(|count| {
        let threads = if count == 1 { "thread" } else { "threads" };
        let message = format!("Marked {count} {threads} as done");
        let actions = [
            WorkbenchState::undo_mark_all_done,
            WorkbenchState::keep_marked_done,
        ];
        undo_toast("toast-undo-done", message, actions, state, palette)
    });

    corner
        .debug_selector(|| "workbench-toast-stack".into())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(undo_row)
        .children(marked_done_row)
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
