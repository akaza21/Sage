use gpui::{
    App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::v_flex;

use super::ChatPane;
use super::folded_attempts::{compute_retry_folding, turn_first_prompt_trimmed};
use crate::shell::chat_search_text::first_line;
use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;

const MIN_TURNS: usize = 5;

pub(super) fn render_outline_rail(
    pane_ref: &ChatPane,
    s: &WorkbenchState,
    chat: Option<&LoadedChat>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> Option<impl IntoElement + use<>> {
    let chat = chat.filter(|_| s.transcript_display.show_chat_outline)?;
    let turns = pane_ref.earlier_turns.chronological_turns(chat);
    let without_row = compute_retry_folding(&turns, s.transcript_display).without_row;
    let turns: Vec<_> = turns
        .into_iter()
        .zip(without_row)
        .filter_map(|(turn, without_row)| (!without_row).then_some(turn))
        .collect();
    if turns.len() < MIN_TURNS {
        return None;
    }
    let slot_tag = pane_ref.slot.tag();
    let count = turns.len();
    let scroll = &pane_ref.scroll_handle;
    let reading_at = scroll.bounds().top() + px(48.0) - scroll.offset().y;
    let at_end = scroll.offset().y - px(1.0) <= -scroll.max_offset().y;
    let on_screen = (0..count).rev().find(|ix| {
        let row = scroll.bounds_for_item(ix + pane_ref.turn_window.first_row);
        at_end || row.is_some_and(|row| row.top() <= reading_at)
    });
    let marks = turns.into_iter().enumerate().map(|(ix, (turn, ..))| {
        let turn_id = turn.id.as_str().to_owned();
        let chat_id = chat.page.chat_id.as_str().to_owned();
        let state = pane_ref.state.clone();
        let (hovered, group) = (palette.text_secondary, SharedString::from(turn_id.clone()));
        let tip = (pane.downgrade(), chat_id.clone(), turn_id.clone());
        div()
            .id(SharedString::from(format!("outline-{slot_tag}-{turn_id}")))
            .debug_selector(|| format!("outline-{slot_tag}-{turn_id}"))
            .group(group.clone())
            .flex_1()
            .max_h(px(12.0))
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(format!("Go to request {} of {count}", ix + 1))
            .tooltip(move |window, cx| {
                let (pane, chat_id, turn_id) = &tip;
                let request = pane
                    .upgrade()
                    .and_then(|pane| request_line(&pane, chat_id, turn_id, cx));
                let request = request.unwrap_or_else(|| format!("Request {}", ix + 1));
                Tooltip::element(move |_, _| {
                    div().max_w(px(320.0)).truncate().child(request.clone())
                })
                .build(window, cx)
            })
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.scroll_to_chat_turn(chat_id.clone(), turn_id.clone(), None, cx);
                });
            })
            .child(
                div()
                    .h(px(2.0))
                    .w(px(8.0))
                    .rounded_full()
                    .bg(palette.hairline_strong)
                    .when(on_screen == Some(ix), |mark| {
                        mark.bg(palette.text_secondary)
                    })
                    .group_hover(group, move |mark| mark.bg(hovered)),
            )
    });
    let rail = v_flex()
        .debug_selector(|| format!("outline-rail-{slot_tag}"))
        .absolute()
        .top(px(20.0))
        .bottom(px(20.0))
        .left(px(3.0))
        .w(px(12.0))
        .justify_center()
        .children(marks);
    Some(rail)
}

fn request_line(pane: &Entity<ChatPane>, chat_id: &str, turn_id: &str, cx: &App) -> Option<String> {
    let pane = pane.read(cx);
    let chat = pane.state.read(cx).chat_pages.get(chat_id)?;
    let turns = pane.earlier_turns.chronological_turns(chat);
    let (turn, stored, _) = turns
        .iter()
        .find(|(turn, ..)| turn.id.as_str() == turn_id)?;
    turn_first_prompt_trimmed(turn, stored).map(first_line)
}
