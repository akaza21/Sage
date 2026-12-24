use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{ItemContent, ItemProjection};

use super::ChatPane;
use super::approval::{deny_and_send_alternative, is_plan_approval_card, resolve_permission};
use super::question_card::render_question_card;
use super::request_answers::Offer;
use super::request_frame::{RequestFrame, action_row, answer_button, offered_answers, text_field};
use super::summary_box::Summary;
use crate::theme::SagePalette;

const OPENED_SUMMARY_HEIGHT: Pixels = px(360.0);

pub(super) fn render_request_card(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    pending_count: usize,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    cx: &App,
) -> Option<AnyElement> {
    let ItemContent::PermissionRequest {
        label,
        summary,
        category,
        user_input,
        is_plan_approval,
        reason,
        ..
    } = &item.content
    else {
        return None;
    };
    let offer = Offer::of(item)?;
    let (slot_tag, item_id) = (pane_ref.slot.tag(), item.id.as_str());
    let (label, summary) = (label.as_str().trim(), summary.as_str());
    let state = &pane_ref.state;
    let sending = state
        .read(cx)
        .open_requests
        .is_answering(offer.target.request_id.as_str());
    let frame = RequestFrame {
        id: format!("request-{slot_tag}-{item_id}"),
        selector: "perm-card-generic",
        question: summary.trim().to_owned(),
        note: String::new(),
        pending_count,
        pane,
        pane_ref,
    };
    let reason = reason.as_ref().map(|reason| {
        div()
            .id("perm-reason")
            .debug_selector(|| "perm-reason".into())
            .min_h(px(18.0))
            .max_h(px(72.0))
            .overflow_y_scroll()
            .text_size(px(12.0))
            .text_color(palette.text_secondary)
            .child(reason.as_str().to_owned())
            .into_any_element()
    });

    if let Some(input) = user_input
        .as_deref()
        .filter(|input| !input.is_confirmation())
    {
        return Some(render_question_card(
            frame, input, &offer, reason, sending, palette, cx,
        ));
    }

    let is_plan = is_plan_approval_card(*is_plan_approval, summary);
    let frame = RequestFrame {
        selector: if is_plan {
            "perm-card-plan"
        } else {
            "perm-card-generic"
        },
        question: if is_plan {
            "Review plan"
        } else if label.is_empty() {
            "Allow this action?"
        } else {
            label
        }
        .to_owned(),
        ..frame
    };
    let summary = (!summary.is_empty()).then(|| {
        let (pane, view) = (pane.clone(), pane.entity_id());
        let show_all = move |_: &mut Window, cx: &mut App| {
            pane.update(cx, |pane, cx| {
                pane.answering.summary.show_all();
                cx.notify();
            });
        };
        let summary = Summary {
            slot_tag,
            item_id,
            text: summary,
            category: *category,
            is_plan_approval: *is_plan_approval,
            opened_height: Some(OPENED_SUMMARY_HEIGHT),
        };
        pane_ref
            .answering
            .summary
            .render(&summary, view, palette, show_all)
    });
    let reply = &pane_ref.approval_input;
    let replying = !reply.read(cx).value().trim().is_empty();
    let field = text_field(reply, false, palette)
        .debug_selector(move || {
            if replying {
                "perm-writein-selected"
            } else {
                "perm-writein-idle"
            }
            .into()
        })
        .when(replying, |field| field.border_color(palette.accent));
    let (skip_state, skip_target) = (state.clone(), offer.target.clone());
    let skip = answer_button(format!("perm-skip-{slot_tag}"), "Skip", "", false, palette).on_click(
        move |_, _, cx| {
            cx.stop_propagation();
            resolve_permission(&skip_state, &skip_target, PermissionDecision::DENY, cx);
        },
    );
    let send = replying.then(|| {
        let (state, target, reply) = (state.clone(), offer.target.clone(), reply.clone());
        answer_button(format!("perm-submit-{slot_tag}"), "Send", "", true, palette).on_click(
            move |_, window, cx| {
                cx.stop_propagation();
                deny_and_send_alternative(&state, &target, &reply, window, cx);
            },
        )
    });
    let answers =
        offered_answers(&offer, pane, pane_ref, replying, sending, palette).into_any_element();
    let actions = action_row(Some(field), skip, send, sending, palette);
    let body = summary
        .into_iter()
        .chain(reason.filter(|_| !is_plan))
        .chain([answers, actions]);
    Some(frame.render(body, palette))
}
