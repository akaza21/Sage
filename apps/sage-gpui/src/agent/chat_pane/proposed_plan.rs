use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::h_flex;
use sage_acp_protocol::lifecycle::TurnState;

use super::plan_card::{SwitchModeRowProps, proposed_plan, render_switch_mode_row};
use super::request_frame::answer_button;
use super::turn_items::TurnRenderCtx;

pub(super) fn render_proposed_plan(
    turn: &sage_acp_store::TurnProjection,
    item: &sage_acp_store::ItemProjection,
    ctx: &TurnRenderCtx<'_>,
) -> Option<AnyElement> {
    let plan = proposed_plan(item)?;
    let (slot_tag, palette) = (ctx.pane_ref.slot.tag(), ctx.palette);
    let can_start = turn.state == TurnState::Completed
        && ctx.is_latest_turn
        && !ctx.chat_running
        && !ctx.read_only;
    let action = ctx.chat_id.filter(|_| can_start).map(|chat_id| {
        let id = format!("implement-plan-{slot_tag}-{}", item.id.as_str());
        let (state, chat_id) = (ctx.pane_ref.state.clone(), chat_id.to_owned());
        let (turn_id, plan) = (turn.id.as_str().to_owned(), plan.to_owned());
        let start =
            answer_button(id, "Implement plan", "", true, palette).on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.implement_plan(chat_id.clone(), &turn_id, &plan, cx);
                });
            });
        let cannot_write = ctx.access_is_read_only.then(|| {
            div()
                .debug_selector(|| "plan-read-only-note".into())
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child("This chat is Read-only. Change the access to let the agent write files without asking.")
        });
        h_flex()
            .w_full()
            .justify_end()
            .gap(px(12.0))
            .children(cannot_write)
            .child(start)
            .into_any_element()
    });
    Some(render_switch_mode_row(
        SwitchModeRowProps {
            id: format!("plan-{slot_tag}-{}", item.id.as_str()),
            label: "",
            mode_label: None,
            mode_id: None,
            plan_markdown: Some(plan),
            detail: None,
            tool_state: None,
            plan_decision: None,
            action,
        },
        palette,
    ))
}
