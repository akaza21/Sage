//! Reusable `sage-ui-refresh` toast stack.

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
use crate::ui::ghost_icon_button;

use super::messages::message_card;

pub(super) fn sync_toast_timers<V: 'static>(
    toast_timers: &mut HashMap<u64, Task<()>>,
    state: &Entity<WorkbenchState>,
    cx: &mut Context<V>,
) {
    let active: Vec<(u64, bool, bool)> = state
        .read(cx)
        .toasts
        .iter()
        .map(|t| (t.id, t.is_error, t.in_progress || t.action.is_some()))
        .collect();
    toast_timers.retain(|id, _| active.iter().any(|(tid, _, in_prog)| tid == id && !in_prog));
    for (id, is_error, in_progress) in active {
        if in_progress || toast_timers.contains_key(&id) {
            continue;
        }
        let ttl = Duration::from_secs(if is_error { 10 } else { 4 });
        let st = state.clone();
        let task = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(ttl).await;
            st.update(cx, |s, cx| {
                s.dismiss_toast(id, cx);
            });
        });
        toast_timers.insert(id, task);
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
    let (undo_state, keep_state) = (state.clone(), state.clone());
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .items_center()
        .justify_between()
        .gap_2()
        .px_3()
        .py_2()
        .rounded(px(10.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .flex_1()
                .min_w_0()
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
                ),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .flex_shrink_0()
                .child(
                    Button::new(format!("{id}-btn"))
                        .debug_selector(move || format!("{id}-btn"))
                        .ghost()
                        .xsmall()
                        .label("Undo")
                        .bg(palette.fill_soft)
                        .on_click(move |_, _, cx| {
                            undo_state.update(cx, undo);
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(move || format!("{id}-dismiss"))
                        .child(
                            ghost_icon_button(format!("{id}-dismiss"), IconName::Close, "Dismiss")
                                .on_click(move |_, _, cx| {
                                    keep_state.update(cx, keep);
                                }),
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
