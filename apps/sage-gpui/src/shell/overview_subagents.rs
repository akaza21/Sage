//! `Subagents` section renderer for the floating `Overview` popover (`PR-16b` R5 + F1).

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_ui_model::{SubagentOrigin, SubagentUiState};

use super::super::overview_tasks::count_pill;
use super::OverviewSubagent;
use crate::agent::chat_pane::render_subagent_status_chip;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_mark};

fn ov_sub_action_btn(
    id: String,
    label: &'static str,
    fg: Hsla,
    bg: Hsla,
    hover: Hsla,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(id))
        .px(px(5.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(bg)
        .flex()
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_size(px(9.5))
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            on_click(cx);
        })
        .child(label)
        .into_any_element()
}

pub(in super::super) fn render_subagents_section(
    state: &Entity<WorkbenchState>,
    parent_chat_id: Option<&str>,
    subagents: &[OverviewSubagent],
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mut sec = v_flex()
        .px(px(6.0))
        .py(px(5.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(22.0))
                .px(px(6.0))
                .gap(px(7.0))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Subagents"),
                )
                .child(count_pill(subagents.len().to_string(), palette)),
        );

    for (idx, sub) in subagents.iter().take(6).enumerate() {
        let clickable = parent_chat_id.is_some() && sub.child_thread_id.is_some();
        let needs_approval = sub.identity.origin == SubagentOrigin::SageRun
            && sub.ui_state == SubagentUiState::WaitingSpawnApproval
            && clickable;
        let can_cancel = sub.identity.origin == SubagentOrigin::SageRun
            && sub.ui_state.is_active()
            && !needs_approval
            && clickable;
        let st = state.clone();
        let pid = parent_chat_id.map(str::to_owned);
        let iid = sub.item_id.clone();
        let cid = sub.child_thread_id.clone();
        let role = sub.role_label.clone();
        let identity = sub.identity.clone();
        let ui_state = sub.ui_state;
        let state_reason = sub.state_reason.clone();
        let stalled = sub.stalled;
        let tip = sub.identity.tooltip_for_state(sub.ui_state);
        let model_badge = sub.identity.model_display_name.clone();
        let is_active_row = !needs_approval && sub.ui_state.is_active();

        let (ap_st, ap_pid, ap_cid) = (
            state.clone(),
            parent_chat_id.map(str::to_owned),
            sub.child_thread_id.clone(),
        );
        let (chat_st, chat_pid, chat_cid) = (
            state.clone(),
            parent_chat_id.map(str::to_owned),
            sub.child_thread_id.clone(),
        );
        let (dc_st, dc_pid, dc_cid) = (
            state.clone(),
            parent_chat_id.map(str::to_owned),
            sub.child_thread_id.clone(),
        );
        let cancel_st = state.clone();
        let cancel_pid = parent_chat_id.map(str::to_owned);
        let cancel_cid = sub.child_thread_id.clone();
        let is_shared_write = sub.is_shared_write;
        let header_line = h_flex()
            .w_full()
            .min_w_0()
            .gap(px(5.0))
            .items_center()
            .child(harness_mark(&sub.identity.mark, 12.5, &palette))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child(sub.role_label.clone()),
            )
            .when(!is_active_row, |r| {
                r.child(render_subagent_status_chip(
                    format!("ov-sub-chip-{idx}"),
                    sub.ui_state,
                    sub.state_reason.as_deref(),
                    sub.stalled,
                    sub.duration_tag.as_deref(),
                    &palette,
                ))
            })
            .when(clickable, |r| {
                r.child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(11.0))
                        .flex_shrink_0()
                        .text_color(palette.text_dim),
                )
            });

        let row = v_flex()
            .id(SharedString::from(format!(
                "ov-sub-{}-{:?}",
                sub.item_id, sub.ui_state
            )))
            .px(px(6.0))
            .py(px(if is_active_row { 5.0 } else { 4.5 }))
            .gap(px(4.0))
            .rounded(px(7.0))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .when(clickable, |r| {
                r.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, _, cx| {
                        if let (Some(p), Some(c)) = (pid.clone(), cid.clone()) {
                            st.update(cx, |s, cx| {
                                s.open_subagent(
                                    crate::state::SubagentTranscriptRequest {
                                        parent_chat_id: p,
                                        item_id: iid.clone(),
                                        child_thread_id: c,
                                        role_label: role.clone(),
                                        identity: identity.clone(),
                                        ui_state,
                                        state_reason: state_reason.clone(),
                                        stalled,
                                    },
                                    cx,
                                );
                            });
                        }
                    })
            })
            .child(header_line)
            .when(is_active_row, |card| {
                card.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .pl(px(17.5))
                        .gap(px(5.0))
                        .items_center()
                        .child(render_subagent_status_chip(
                            format!("ov-sub-chip-{idx}"),
                            sub.ui_state,
                            sub.state_reason.as_deref(),
                            sub.stalled,
                            sub.duration_tag.as_deref(),
                            &palette,
                        ))
                        .when_some(model_badge, |r, model| {
                            r.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .h(px(16.0))
                                    .px(px(4.0))
                                    .rounded(px(4.0))
                                    .bg(palette.fill_soft)
                                    .flex()
                                    .items_center()
                                    .text_size(px(9.5))
                                    .text_color(palette.text_muted)
                                    .child(model),
                            )
                        })
                        .when(can_cancel, |r| {
                            r.child(ov_sub_action_btn(
                                format!("ov-sub-stop-{idx}"),
                                "Stop",
                                palette.danger,
                                palette.fill_soft,
                                hover,
                                move |cx| {
                                    if let (Some(p), Some(c)) =
                                        (cancel_pid.clone(), cancel_cid.clone())
                                    {
                                        cancel_st.update(cx, |s, cx| {
                                            s.cancel_delegated_subthread(&p, &c, cx)
                                        });
                                    }
                                },
                            ))
                        }),
                )
            });

        if needs_approval {
            sec = sec.child(
                v_flex()
                    .rounded(px(7.0))
                    .bg(palette.subcard)
                    .border_1()
                    .border_color(palette.hairline)
                    .child(row)
                    .child(
                        h_flex()
                            .px(px(6.0))
                            .pb(px(5.0))
                            .gap(px(4.0))
                            .items_center()
                            .flex_wrap()
                            .child(ov_sub_action_btn(
                                format!("ov-sub-allow-{idx}"),
                                "Allow",
                                palette.accent_text,
                                palette.accent.opacity(0.16),
                                hover,
                                move |cx| {
                                    if let (Some(p), Some(c)) = (ap_pid.clone(), ap_cid.clone()) {
                                        ap_st.update(cx, |s, cx| {
                                            s.approve_delegated_spawn(&p, &c, false, cx)
                                        });
                                    }
                                },
                            ))
                            .when(!is_shared_write, |bar| {
                                bar.child(ov_sub_action_btn(
                                    format!("ov-sub-allow-chat-{idx}"),
                                    "Allow for this chat",
                                    palette.accent_text,
                                    palette.accent.opacity(0.16),
                                    hover,
                                    move |cx| {
                                        if let (Some(p), Some(c)) =
                                            (chat_pid.clone(), chat_cid.clone())
                                        {
                                            chat_st.update(cx, |s, cx| {
                                                s.approve_delegated_spawn(&p, &c, true, cx)
                                            });
                                        }
                                    },
                                ))
                            })
                            .child(ov_sub_action_btn(
                                format!("ov-sub-dec-{idx}"),
                                "Decline",
                                palette.danger,
                                palette.fill_soft,
                                hover,
                                move |cx| {
                                    if let (Some(p), Some(c)) = (dc_pid.clone(), dc_cid.clone()) {
                                        dc_st.update(cx, |s, cx| {
                                            s.decline_delegated_spawn(&p, &c, cx)
                                        });
                                    }
                                },
                            )),
                    ),
            );
        } else {
            sec = sec.child(row);
        }
    }
    sec
}
