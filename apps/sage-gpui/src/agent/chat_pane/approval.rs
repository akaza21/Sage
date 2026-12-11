//! Keyboard-numbered `C09` Approval Card with `1`/`2`/`3` key handling and alternative input.

use gpui::{
    AnyElement, App, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::intent::PermissionOptionKind;
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_service::PermissionDecisionIntent;
use sage_acp_store::{ItemContent, ItemProjection};

use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

#[derive(Clone)]
pub(super) struct PermissionTarget {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub request_id: SageServerRequestId,
}

impl PermissionTarget {
    pub(super) fn from_item(item: &ItemProjection) -> Option<Self> {
        let ItemContent::PermissionRequest {
            request_id, state, ..
        } = &item.content
        else {
            return None;
        };
        if !matches!(
            state,
            ServerRequestState::Received | ServerRequestState::Asked
        ) {
            return None;
        }
        Some(Self {
            project_id: item.project_id.clone(),
            chat_id: item.chat_id.clone(),
            session_id: item.session_id.clone(),
            turn_id: item.turn_id.clone(),
            runtime_epoch: item.runtime_epoch,
            request_id: request_id.clone(),
        })
    }
}

pub(super) fn resolve_permission(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    decision: PermissionDecision,
    cx: &mut App,
) -> bool {
    let intent = PermissionDecisionIntent {
        project_id: target.project_id.clone(),
        chat_id: target.chat_id.clone(),
        session_id: target.session_id.clone(),
        turn_id: target.turn_id.clone(),
        runtime_epoch: target.runtime_epoch,
        request_id: target.request_id.clone(),
        decision,
    };
    state.update(cx, |s, cx| {
        let ok = match s.runtime.resolve_permission(intent) {
            Ok(()) => {
                s.reload_chat_page(target.project_id.as_str(), target.chat_id.as_str());
                true
            }
            Err(err) => {
                s.push_toast(format!("Permission failed: {err}"), true);
                false
            }
        };
        cx.notify();
        ok
    })
}

pub(super) fn deny_and_send_alternative(
    state: &Entity<WorkbenchState>,
    target: &PermissionTarget,
    alt_input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let instruction = alt_input.read(cx).value().trim().to_owned();
    if instruction.is_empty() || !resolve_permission(state, target, PermissionDecision::DENY, cx) {
        return;
    }
    let chat_id = target.chat_id.as_str().to_owned();
    let accepted = state.update(cx, |s, cx| {
        let turn_active = s
            .chat_pages
            .get(&chat_id)
            .is_some_and(|loaded| loaded.view.cancellable_turn_id.is_some());
        if turn_active {
            s.queue_prompt(&chat_id, instruction, cx)
        } else {
            s.dispatch_prompt_to_chat(Some(chat_id), instruction, false, cx)
                .is_ok()
        }
    });
    if accepted {
        alt_input.update(cx, |inp, cx| inp.set_value("", window, cx));
    }
}

pub(super) fn render_approval_card(
    item: &ItemProjection,
    slot_tag: &str,
    focus: &FocusHandle,
    alt_input: &Entity<InputState>,
    wb: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let ItemContent::PermissionRequest {
        request_id,
        state,
        label,
        summary,
        offered_option_kinds,
        ..
    } = &item.content
    else {
        return div().into_any_element();
    };
    let pending = matches!(
        state,
        ServerRequestState::Received | ServerRequestState::Asked
    );
    let offers_always = offered_option_kinds
        .as_ref()
        .is_none_or(|k| k.as_slice().contains(&PermissionOptionKind::AllowAlways));
    let heading = if label.as_str().trim().is_empty() {
        "Allow this command?".to_owned()
    } else {
        label.as_str().to_owned()
    };
    let target = PermissionTarget {
        project_id: item.project_id.clone(),
        chat_id: item.chat_id.clone(),
        session_id: item.session_id.clone(),
        turn_id: item.turn_id.clone(),
        runtime_epoch: item.runtime_epoch,
        request_id: request_id.clone(),
    };
    let item_id = item.id.as_str();
    let (click_focus, key_focus) = (focus.clone(), focus.clone());
    let (key_state, key_target) = (wb.clone(), target.clone());
    let (alt_state, alt_target, alt_btn) = (wb.clone(), target.clone(), alt_input.clone());

    let mut card = v_flex()
        .id(SharedString::from(format!("approval-{slot_tag}-{item_id}")))
        .p(px(14.0))
        .gap(px(10.0))
        .rounded(px(14.0))
        .bg(palette.composer)
        .border_1()
        .border_color(if pending {
            palette.hairline_strong
        } else {
            palette.hairline
        });

    if pending {
        card = card
            .track_focus(focus)
            .on_mouse_down(MouseButton::Left, move |_, win, cx| {
                win.focus(&click_focus, cx)
            })
            .on_key_down(move |ev: &KeyDownEvent, win, cx| {
                if !key_focus.is_focused(win) || ev.keystroke.modifiers.modified() {
                    return;
                }
                let decision = match ev.keystroke.key.as_str() {
                    "1" => Some(PermissionDecision::AllowOnce),
                    "2" if offers_always => Some(PermissionDecision::ALLOW_ALWAYS),
                    "2" => Some(PermissionDecision::DENY),
                    "3" if offers_always => Some(PermissionDecision::DENY),
                    _ => None,
                };
                if let Some(dec) = decision {
                    cx.stop_propagation();
                    resolve_permission(&key_state, &key_target, dec, cx);
                }
            });
    }

    let mut rows = v_flex().gap(px(4.0));
    let mut specs = vec![(
        "1",
        "allow",
        "Allow once",
        true,
        PermissionDecision::AllowOnce,
    )];
    if offers_always {
        specs.push((
            "2",
            "always",
            "Allow similar commands",
            false,
            PermissionDecision::ALLOW_ALWAYS,
        ));
        specs.push(("3", "deny", "Deny", false, PermissionDecision::DENY));
    } else {
        specs.push(("2", "deny", "Deny", false, PermissionDecision::DENY));
    }
    for (num, sfx, text, primary, dec) in specs {
        let row = OptionSpec {
            id: format!("perm-{slot_tag}-{item_id}-{sfx}"),
            num,
            text,
            primary,
            decision: dec,
        };
        rows = rows.child(render_option_row(&row, &target, wb, palette));
    }

    let status_fg = if pending {
        palette.accent_text
    } else {
        palette.text_muted
    };
    card.child(
        h_flex()
            .justify_between()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child(heading),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(status_fg)
                    .child(status_label(*state)),
            ),
    )
    .when(!summary.as_str().is_empty(), |d| {
        d.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(palette.card)
                .border_1()
                .border_color(palette.hairline)
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(palette.text_body)
                .child(summary.as_str().to_owned()),
        )
    })
    .when(pending, |d| {
        d.child(rows).child(
            h_flex()
                .gap(px(6.0))
                .pt(px(2.0))
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(8.0))
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.hairline)
                        .px(px(8.0))
                        .child(
                            Input::new(alt_input)
                                .appearance(false)
                                .bordered(false)
                                .xsmall(),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("perm-alt-{slot_tag}-{item_id}")))
                        .label("Send instruction")
                        .ghost()
                        .xsmall()
                        .on_click(move |_, win, cx| {
                            deny_and_send_alternative(&alt_state, &alt_target, &alt_btn, win, cx);
                        }),
                ),
        )
    })
    .into_any_element()
}

struct OptionSpec {
    id: String,
    num: &'static str,
    text: &'static str,
    primary: bool,
    decision: PermissionDecision,
}

fn render_option_row(
    row: &OptionSpec,
    target: &PermissionTarget,
    wb: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let (st, tgt, decision, hover_bg) = (
        wb.clone(),
        target.clone(),
        row.decision.clone(),
        palette.row_hover,
    );
    h_flex()
        .id(SharedString::from(row.id.clone()))
        .h(px(32.0))
        .px(px(10.0))
        .gap(px(10.0))
        .items_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .when(row.primary, |d| {
            d.bg(palette.accent_surface)
                .border_1()
                .border_color(palette.accent)
        })
        .when(!row.primary, |d| d.hover(move |s| s.bg(hover_bg)))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            resolve_permission(&st, &tgt, decision.clone(), cx);
        })
        .child(
            div()
                .size(px(18.0))
                .rounded(px(5.0))
                .bg(palette.fill_soft)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .text_color(palette.text_secondary)
                .child(row.num),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(13.0))
                .text_color(palette.text_body)
                .child(row.text),
        )
        .when(row.primary, |d| {
            d.child(
                Icon::new(IconName::Check)
                    .size(px(13.0))
                    .text_color(palette.accent),
            )
        })
}

fn status_label(state: ServerRequestState) -> &'static str {
    match state {
        ServerRequestState::Received | ServerRequestState::Asked => "Waiting for approval",
        ServerRequestState::AllowPending
        | ServerRequestState::AllowCommitted
        | ServerRequestState::ResponseQueued
        | ServerRequestState::ResolvedAllowed => "Allowed",
        ServerRequestState::DeclinePending
        | ServerRequestState::DeclineCommitted
        | ServerRequestState::ResolvedDeclined => "Declined",
        ServerRequestState::Cancelled => "Cancelled",
    }
}
