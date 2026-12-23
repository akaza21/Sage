//! Reusable `sage-ui-refresh` popover card (`#262624`), palette rows, and toast stack.

use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, ElementId, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::state::{ArchivedUndo, ToastMessage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ghost_icon_button, modal_card};

pub(super) fn sync_toast_timers<V: 'static>(
    toast_timers: &mut HashMap<u64, Task<()>>,
    state: &Entity<WorkbenchState>,
    cx: &mut Context<V>,
) {
    let active: Vec<(u64, bool, bool)> = state
        .read(cx)
        .toasts
        .iter()
        .map(|t| (t.id, t.is_error, t.in_progress))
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

pub(super) fn modal_header(
    title: &'static str,
    icon: IconName,
    palette: SagePalette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .h(px(44.0))
        .items_center()
        .justify_between()
        .px_3p5()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).small().text_color(palette.text_muted))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child(title),
                ),
        )
        .child(ghost_icon_button("overlay-close-btn", IconName::Close, "Close").on_click(on_close))
}

pub(super) fn palette_row(
    id: impl Into<ElementId>,
    icon: IconName,
    title: String,
    subtitle: String,
    selected: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    palette_row_with_icon(
        id,
        Icon::new(icon)
            .xsmall()
            .text_color(palette.text_muted)
            .into_any_element(),
        title,
        subtitle,
        selected,
        palette,
        on_click,
    )
}

pub(super) fn palette_row_with_icon(
    id: impl Into<ElementId>,
    icon: gpui::AnyElement,
    title: String,
    subtitle: String,
    selected: bool,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(34.0))
        .items_center()
        .justify_between()
        .gap_2()
        .px_2p5()
        .rounded(px(8.0))
        .cursor_pointer()
        .when(selected, |d| d.bg(palette.row_selected))
        .hover(move |s| s.bg(palette.fill_soft))
        .on_click(on_click)
        .child(
            h_flex().items_center().gap_2().min_w_0().child(icon).child(
                div()
                    .text_xs()
                    .text_color(palette.text_primary)
                    .truncate()
                    .child(title),
            ),
        )
        .when(!subtitle.is_empty(), |this| {
            this.child(
                div()
                    .px_1p5()
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .text_xs()
                    .text_color(palette.text_muted)
                    .flex_shrink_0()
                    .child(subtitle),
            )
        })
}

pub(super) fn empty_hint(text: &'static str, palette: SagePalette) -> impl IntoElement {
    div()
        .px_3()
        .py_6()
        .text_xs()
        .text_color(palette.text_muted)
        .child(text)
}

pub(super) fn render_palette_shell(
    width: f32,
    title: &'static str,
    icon: IconName,
    query_input: &Entity<InputState>,
    body: impl IntoElement,
    palette: SagePalette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    modal_card(width, &palette)
        .rounded(px(12.0))
        .max_h(px(460.0))
        .child(modal_header(title, icon, palette, on_close))
        .child(
            div()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(palette.hairline)
                .child(Input::new(query_input).small().cleanable(true)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .pr(px(3.0))
                .pb(px(6.0))
                .child(
                    v_flex()
                        .id("overlay-results-scroll")
                        .max_h(px(334.0))
                        .p_1()
                        .gap(px(2.0))
                        .overflow_y_scrollbar()
                        .child(body),
                ),
        )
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
    toasts: &[ToastMessage],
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

    // W55-P3-3 / W56-P2-4: anchor bottom-right above the composer/dock band (`bottom >= 148px`)
    // so toasts never cover browser-find-bar, browser-downloads-popover, the ⋯ menu, the tab
    // strip/toolbar, the composer send button, or the left sidebar footer.
    v_flex()
        .debug_selector(|| "workbench-toast-stack".into())
        .absolute()
        .bottom(px(148.0))
        .right(px(16.0))
        .w(px(320.0))
        .gap_2()
        .children(undo_row)
        .children(marked_done_row)
        .children(toasts.iter().map(|toast| {
            let id = toast.id;
            let dismiss_state = state.clone();
            let (bg, border, icon, tint) = if toast.is_error {
                (
                    palette.danger_surface,
                    palette.danger,
                    IconName::CircleAlert,
                    palette.danger,
                )
            } else {
                (
                    palette.row_selected,
                    palette.hairline_strong,
                    IconName::Info,
                    palette.accent,
                )
            };
            h_flex()
                .id(("toast", id))
                .debug_selector(move || format!("toast-card-{id}"))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .rounded(px(10.0))
                .bg(bg)
                .border_1()
                .border_color(border)
                .shadow_md()
                .child(
                    h_flex()
                        .items_start()
                        .gap_2()
                        .flex_1()
                        .min_w_0()
                        .child(Icon::new(icon).small().flex_shrink_0().text_color(tint))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(palette.text_primary)
                                .child(toast.message.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .debug_selector(move || format!("toast-dismiss-{id}"))
                        .child(
                            ghost_icon_button(
                                ("toast-dismiss", id),
                                IconName::Close,
                                "Dismiss notification",
                            )
                            .on_click(move |_, _, cx| {
                                dismiss_state.update(cx, |s, cx| s.dismiss_toast(id, cx));
                            }),
                        ),
                )
        }))
}
