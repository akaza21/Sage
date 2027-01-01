use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement as _,
    MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Task, Window,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{ghost_icon_button, picks};

const SHOWN_FOR: Duration = Duration::from_secs(10);

type UndoSubject = fn(&WorkbenchState) -> Option<(Vec<String>, String)>;
type UndoAction = fn(&mut WorkbenchState, &mut Context<WorkbenchState>);

/// A notice with Undo. It goes away by itself, but not under the pointer or the keyboard.
pub(super) struct UndoNotice {
    id: &'static str,
    subject: UndoSubject,
    undo: UndoAction,
    keep: UndoAction,
    chats: Vec<String>,
    pub(super) focus: FocusHandle,
    pub(super) is_hovered: bool,
    timer: Option<Task<()>>,
}

impl UndoNotice {
    pub(super) fn both(cx: &mut App) -> [Self; 2] {
        let notice = |id, subject, [undo, keep]: [UndoAction; 2]| Self {
            id,
            subject,
            undo,
            keep,
            chats: Vec::new(),
            focus: cx.focus_handle(),
            is_hovered: false,
            timer: None,
        };
        [
            notice(
                "toast-undo-archive",
                |state| {
                    let undo = state.undo_archive.as_ref()?;
                    let message = format!("Archived {}", undo.title);
                    Some((vec![undo.chat_id.clone()], message))
                },
                [WorkbenchState::restore_last_archived, |state, cx| {
                    state.undo_archive = None;
                    cx.notify();
                }],
            ),
            notice(
                "toast-undo-done",
                |state| {
                    let chats = state.marked_done();
                    let threads = match chats {
                        [] => return None,
                        [_] => "1 thread".to_owned(),
                        chats => format!("{} threads", chats.len()),
                    };
                    Some((chats.to_vec(), format!("Marked {threads} as done")))
                },
                [
                    WorkbenchState::undo_mark_all_done,
                    WorkbenchState::keep_marked_done,
                ],
            ),
        ]
    }

    pub(super) fn sync(&mut self, state: &Entity<WorkbenchState>, window: &Window, cx: &mut App) {
        let subject = (self.subject)(state.read(cx));
        let chats = subject.map(|(chats, _)| chats).unwrap_or_default();
        if self.chats != chats {
            self.timer = None;
            self.is_hovered &= !chats.is_empty();
            self.chats = chats;
        }
        if self.chats.is_empty() || self.is_hovered || self.focus.contains_focused(window, cx) {
            self.timer = None;
        } else if self.timer.is_none() {
            let (state, keep) = (state.clone(), self.keep);
            self.timer = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(SHOWN_FOR).await;
                state.update(cx, keep);
            }));
        }
    }

    pub(super) fn render(
        &self,
        state: &Entity<WorkbenchState>,
        palette: SagePalette,
        on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Option<AnyElement> {
        let (_, message) = (self.subject)(state.read(cx))?;
        let (id, undo, keep) = (self.id, self.undo, self.keep);
        let notice = h_flex()
            .id(id)
            .track_focus(&self.focus)
            .on_hover(on_hover)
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
                    .text_size(ui_px(12.0))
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
                                ghost_icon_button(
                                    format!("{id}-dismiss"),
                                    IconName::Close,
                                    "Dismiss",
                                )
                                .on_click(picks(state, move |s, _, cx| keep(s, cx))),
                            ),
                    ),
            );
        Some(notice.into_any_element())
    }
}
