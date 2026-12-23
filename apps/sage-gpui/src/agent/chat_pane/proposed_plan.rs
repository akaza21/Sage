use gpui::{AnyElement, Entity, InteractiveElement as _, IntoElement as _, SharedString};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use sage_acp_protocol::lifecycle::TurnState;

use super::plan_card::{SwitchModeRowProps, render_switch_mode_row};
use super::turn_items::TurnRenderCtx;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) fn proposed_plan(item: &sage_acp_store::ItemProjection) -> Option<&str> {
    match &item.content {
        sage_acp_store::ItemContent::Plan {
            markdown: Some(plan),
            ..
        } => Some(plan.as_str().trim()).filter(|plan| !plan.is_empty()),
        _ => None,
    }
}

pub(super) fn render_proposed_plan(
    slot_tag: &str,
    turn: &sage_acp_store::TurnProjection,
    item: &sage_acp_store::ItemProjection,
    ctx: &TurnRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let plan = proposed_plan(item)?;
    let can_start = turn.state == TurnState::Completed
        && ctx.is_latest_turn
        && !ctx.chat_running
        && !ctx.read_only;
    let action = ctx.chat_id.filter(|_| can_start).map(|chat_id| {
        let id = format!("implement-plan-{slot_tag}-{}", item.id.as_str());
        let (state, chat_id) = (state.clone(), chat_id.to_owned());
        let (turn_id, plan) = (turn.id.as_str().to_owned(), plan.to_owned());
        Button::new(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .xsmall()
            .primary()
            .label("Implement plan")
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.implement_plan(chat_id.clone(), &turn_id, &plan, cx);
                });
            })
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
