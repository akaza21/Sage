//! Stacked Approval Card UI (`#1A1A1B` Linear Charcoal card pinned above Composer) with
//! semantic `ToolCategory` icon, monospace detail box, numbered `1`–`3` radio options + `<kbd>`
//! badges, write-in input, and Linear `Skip` / `Submit` actions.

mod parts;

use gpui::{
    AnyElement, App, Entity, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, SharedString, Styled, Window, div, prelude::*, px,
};
use gpui_component::v_flex;
use sage_acp_store::{ItemContent, ItemProjection};

use self::parts::{
    ApprovalActionsProps, ApprovalOptionRowsProps, render_approval_actions,
    render_approval_option_rows, render_write_in_row,
};
use super::ChatPane;
use super::approval::{
    build_approval_options_for_request, deny_and_send_alternative, is_plan_approval_card,
    resolve_permission,
};
use super::plan_card::render_approval_header;
use super::summary_box::Summary;
use crate::state::PermissionTarget;
use crate::theme::SagePalette;

const OPENED_SUMMARY_HEIGHT: Pixels = px(360.0);

pub(super) fn render_docked_approval_card(
    pane_ref: &ChatPane,
    item: &ItemProjection,
    pending_count: usize,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let slot_tag = pane_ref.slot.tag();
    let view = pane.entity_id();
    let selected_idx = pane_ref.selected_approval_idx;
    let focus = &pane_ref.approval_focus;
    let alt_input = &pane_ref.approval_input;
    let wb = &pane_ref.state;
    let ItemContent::PermissionRequest {
        label,
        summary,
        offered_option_kinds,
        always_allow_scopes,
        category,
        user_input,
        is_plan_approval,
        reason,
        ..
    } = &item.content
    else {
        return div().into_any_element();
    };
    let Some(target) = PermissionTarget::from_item(item) else {
        return div().into_any_element();
    };
    if let Some(req) = user_input.as_deref().filter(|r| !r.is_confirmation()) {
        let heading = if label.as_str().trim().is_empty() {
            "Question from agent".to_owned()
        } else {
            label.as_str().to_owned()
        };
        return super::question_card::render_docked_question_card(
            pane_ref,
            super::question_card::QuestionCardProps {
                item_id: item.id.as_str(),
                heading,
                req,
                target,
                pending_count,
            },
            pane,
            palette,
        );
    }
    let offered = offered_option_kinds.as_ref().map(|k| k.as_slice());
    let specs = build_approval_options_for_request(
        offered,
        always_allow_scopes.as_slice(),
        *is_plan_approval,
    );
    let is_plan = is_plan_approval_card(*is_plan_approval, summary.as_str());
    let write_in_active = !alt_input.read(cx).value().trim().is_empty();
    let in_flight = wb
        .read(cx)
        .open_requests
        .is_answering(target.request_id.as_str());
    let heading = if is_plan {
        "Review plan".to_owned()
    } else if label.as_str().trim().is_empty() {
        "Allow this action?".to_owned()
    } else {
        label.as_str().to_owned()
    };

    let active_idx = selected_idx.min(specs.len() - 1);
    let active_decision = specs[active_idx].decision.clone();
    let item_id = item.id.as_str();
    let (click_focus, key_focus) = (focus.clone(), focus.clone());
    let (key_state, key_target, key_pane) = (wb.clone(), target.clone(), pane.clone());
    let key_alt = alt_input.clone();
    let specs_len = specs.len();
    let key_dec_enter = active_decision.clone();
    let write_in_num = (specs_len + 1).to_string();
    let key_write_in = write_in_num.clone();

    let rows = render_approval_option_rows(ApprovalOptionRowsProps {
        slot_tag,
        item_id,
        specs: &specs,
        active_idx,
        write_in_active,
        pane,
        alt_input,
        palette,
    });
    let write_in_row = render_write_in_row(alt_input, write_in_active, write_in_num, palette);
    let actions_row = render_approval_actions(ApprovalActionsProps {
        slot_tag,
        item_id,
        in_flight,
        wb,
        target: &target,
        alt_input,
        active_decision,
        palette,
    });

    v_flex()
        .id(SharedString::from(format!("approval-{slot_tag}-{item_id}")))
        .debug_selector(move || {
            if is_plan {
                "perm-card-plan"
            } else {
                "perm-card-generic"
            }
            .into()
        })
        .w_full()
        .min_h_0()
        .max_w(px(768.0))
        .mx_auto()
        .px(px(20.0))
        .pb(px(4.0))
        .child(
            v_flex()
                .min_h_0()
                .p(px(14.0))
                .gap(px(10.0))
                .rounded(px(12.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .shadow_md()
                .track_focus(focus)
                .on_mouse_down(MouseButton::Left, move |_, win, cx| {
                    win.focus(&click_focus, cx);
                })
                .on_key_down(move |ev: &KeyDownEvent, win, cx| {
                    if !key_focus.is_focused(win) {
                        return;
                    }
                    if key_pane.update(cx, |pane, cx| pane.write_refusal(ev, win, cx)) {
                        cx.stop_propagation();
                        return;
                    }
                    if key_pane.update(cx, |pane, cx| pane.too_soon_to_answer(cx))
                        || ev.is_held
                        || ev.keystroke.modifiers.modified()
                    {
                        return;
                    }
                    match ev.keystroke.key.as_str() {
                        k if k == key_write_in.as_str() => {
                            cx.stop_propagation();
                            let fh = key_alt.focus_handle(cx);
                            win.focus(&fh, cx);
                        }
                        "1" | "2" | "3" | "4" | "5" | "6" | "up" | "down" => {
                            let next = match ev.keystroke.key.as_str() {
                                "up" => Some(active_idx.saturating_sub(1)),
                                "down" => Some((active_idx + 1).min(specs_len.saturating_sub(1))),
                                k => Some((k.as_bytes()[0] - b'1') as usize)
                                    .filter(|&i| i < specs_len),
                            };
                            if let Some(idx) = next {
                                cx.stop_propagation();
                                key_alt.update(cx, |inp, cx| {
                                    if !inp.value().is_empty() {
                                        inp.set_value("", win, cx);
                                    }
                                });
                                key_pane.update(cx, |this, cx| {
                                    this.selected_approval_idx = idx;
                                    cx.notify();
                                });
                            }
                        }
                        "enter" if !in_flight => {
                            cx.stop_propagation();
                            if !key_alt.read(cx).value().trim().is_empty() {
                                deny_and_send_alternative(
                                    &key_state,
                                    &key_target,
                                    &key_alt,
                                    win,
                                    cx,
                                );
                            } else {
                                resolve_permission(
                                    &key_state,
                                    &key_target,
                                    key_dec_enter.clone(),
                                    cx,
                                );
                            }
                        }
                        _ => {}
                    }
                })
                .child(render_approval_header(
                    *category,
                    summary.as_str(),
                    heading,
                    pending_count,
                    palette,
                ))
                .when(!summary.as_str().is_empty(), |d| {
                    let summary = Summary {
                        slot_tag,
                        item_id,
                        text: summary.as_str(),
                        is_plan_approval: *is_plan_approval,
                        opened_height: Some(OPENED_SUMMARY_HEIGHT),
                    };
                    let pane = pane.clone();
                    let show_all = move |_: &mut Window, cx: &mut App| {
                        pane.update(cx, |pane, cx| {
                            pane.approval_summary.show_all();
                            cx.notify();
                        });
                    };
                    d.child(
                        pane_ref
                            .approval_summary
                            .render(&summary, view, palette, show_all),
                    )
                })
                .children(reason.as_ref().filter(|_| !is_plan).map(|reason| {
                    div()
                        .id("perm-reason")
                        .debug_selector(|| "perm-reason".into())
                        .min_h(px(18.0))
                        .max_h(px(72.0))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .text_size(px(12.0))
                        .text_color(palette.text_secondary)
                        .child(reason.as_str().to_owned())
                }))
                .child(rows)
                .child(write_in_row)
                .child(actions_row),
        )
        .into_any_element()
}
