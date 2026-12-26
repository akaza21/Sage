//! `Subagents` section renderer for the floating `Overview` popover (`PR-16b` R5 + F1).

use gpui::{
    AnyElement, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::HostId;
use sage_ui_model::{SubagentOrigin, SubagentUiState};

use super::super::overview_tasks::count_pill;
use super::OverviewSubagent;
use crate::agent::chat_pane::subagent_tooltip;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{Status, status_mark, subagent_status_text};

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
    computer: &str,
    host_id: HostId,
    host_connected: bool,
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
                .child(count_pill(subagents.len().to_string(), palette))
                .when(host_id.is_remote(), |hdr| {
                    let dot = if host_connected {
                        palette.success
                    } else {
                        palette.text_dim
                    };
                    hdr.child(
                        h_flex()
                            .px(px(5.0))
                            .h(px(16.0))
                            .gap(px(4.0))
                            .items_center()
                            .rounded(px(4.0))
                            .bg(palette.row_hover)
                            .child(
                                Icon::new(AssetIcon::Cpu)
                                    .size(px(10.0))
                                    .text_color(palette.text_muted),
                            )
                            .child(div().size(px(5.0)).rounded(px(2.5)).bg(dot))
                            .child(
                                div()
                                    .max_w(px(90.0))
                                    .truncate()
                                    .text_size(px(10.0))
                                    .text_color(palette.text_muted)
                                    .child(computer.to_owned()),
                            ),
                    )
                }),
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
        let tip = subagent_tooltip(
            &sub.identity,
            sub.ui_state,
            sub.state_reason.as_deref(),
            sub.duration_tag.as_deref(),
        );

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
        let (status, stalled_now) = (
            subagent_status_text(sub.ui_state),
            stalled && ui_state.is_active(),
        );
        let mark_id = SharedString::from(format!("ov-sub-mark-{}", sub.item_id));
        let row_id = format!("ov-sub-{}-{:?}", sub.item_id, sub.ui_state);
        let row = h_flex()
            .id(SharedString::from(row_id.clone()))
            .debug_selector(move || row_id.clone())
            .h(px(28.0))
            .px(px(6.0))
            .gap(px(8.0))
            .rounded(px(7.0))
            .aria_label(format!("{}, {status}", sub.role_label))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .child(status_mark(
                mark_id,
                Status::of_subagent(sub.ui_state),
                &palette,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child(sub.role_label.clone()),
            )
            .child(
                div()
                    .max_w(px(110.0))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(if stalled_now {
                        palette.warning
                    } else {
                        palette.text_muted
                    })
                    .child(if stalled_now {
                        "No output for 2m".to_owned()
                    } else {
                        computer.to_owned()
                    }),
            )
            .when(clickable, |r| {
                r.cursor_pointer()
                    .role(Role::Button)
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
            .when(can_cancel, |r| {
                r.child(ov_sub_action_btn(
                    format!("ov-sub-stop-{idx}"),
                    "Stop",
                    palette.danger,
                    palette.fill_soft,
                    hover,
                    move |cx| {
                        if let (Some(p), Some(c)) = (cancel_pid.clone(), cancel_cid.clone()) {
                            cancel_st.update(cx, |s, cx| s.cancel_delegated_subthread(&p, &c, cx));
                        }
                    },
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
