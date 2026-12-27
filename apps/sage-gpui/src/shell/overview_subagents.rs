//! `Subagents` section renderer for `Overview` (`PR-16b` R5 + F1).

use gpui::{
    Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, h_flex, v_flex};
use sage_host_protocol::id::HostId;
use sage_ui_model::{SubagentOrigin, SubagentUiState};

use super::super::overview_parts::{counted_section, row_label, small_button};
use super::OverviewSubagent;
use crate::agent::chat_pane::subagent_tooltip;
use crate::state::{SubagentTranscriptRequest, WorkbenchState};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{
    KeyboardStop as _, Status, picks, status_mark, subagent_status_text, tinted_icon, words,
};

type Child = (String, String);

pub(in super::super) fn render_subagents_section(
    state: &Entity<WorkbenchState>,
    parent_chat_id: Option<&str>,
    subagents: &[OverviewSubagent],
    computer: &str,
    host_id: HostId,
    host_connected: bool,
    palette: SagePalette,
) -> Option<impl IntoElement + use<>> {
    let rows = subagents.iter().take(6).enumerate().map(|(idx, sub)| {
        let child = parent_chat_id
            .map(str::to_owned)
            .zip(sub.child_thread_id.clone());
        render_subagent(
            state,
            idx,
            sub,
            child,
            computer,
            host_id,
            host_connected,
            palette,
        )
    });
    counted_section("Subagents", subagents.len(), rows, palette)
}

#[expect(
    clippy::too_many_arguments,
    reason = "subagent overview row renders host, child, and theme state"
)]
fn render_subagent(
    state: &Entity<WorkbenchState>,
    idx: usize,
    sub: &OverviewSubagent,
    child: Option<Child>,
    computer: &str,
    host_id: HostId,
    host_connected: bool,
    palette: SagePalette,
) -> Div {
    let from_sage = child
        .clone()
        .filter(|_| sub.identity.origin == SubagentOrigin::SageRun);
    let waits = sub.ui_state == SubagentUiState::WaitingSpawnApproval;
    let button =
        |name: &str,
         label: &'static str,
         color: Hsla,
         (parent, child): Child,
         run: fn(&mut WorkbenchState, &str, &str, &mut Context<WorkbenchState>)| {
            let act = picks(state, move |state, _, cx| run(state, &parent, &child, cx));
            small_button(
                format!("ov-sub-{name}-{idx}"),
                label,
                format!("{label}, {}", sub.role_label),
                palette,
            )
            .px(px(5.0))
            .h(px(18.0))
            .text_size(ui_px(9.5))
            .bg(palette.fill_soft)
            .text_color(color)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                act(event, window, cx);
            })
        };
    let stop = from_sage
        .clone()
        .filter(|_| sub.ui_state.is_active() && !waits);
    let stop = stop.map(|child| {
        let run = WorkbenchState::cancel_delegated_subthread;
        button("stop", "Stop", palette.danger, child, run)
    });
    let is_stalled = sub.stalled && sub.ui_state.is_active();
    let (place, place_color) = if is_stalled {
        ("No output for 2m", palette.warning)
    } else {
        (computer, palette.text_muted)
    };
    let row_id = format!("ov-sub-{}-{:?}", sub.item_id, sub.ui_state);
    let status = subagent_status_text(sub.ui_state);
    let tip = subagent_tooltip(
        &sub.identity,
        sub.ui_state,
        sub.state_reason.as_deref(),
        sub.duration_tag.as_deref(),
    );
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
            SharedString::from(format!("ov-sub-mark-{}", sub.item_id)),
            Status::of_subagent(sub.ui_state),
            &palette,
        ))
        .child(row_label(sub.role_label.clone(), palette))
        .when(host_id.is_remote() && !is_stalled, |r| {
            let dot = if host_connected {
                palette.success
            } else {
                palette.text_dim
            };
            r.child(div().size(px(5.0)).rounded(px(2.5)).flex_shrink_0().bg(dot))
        })
        .child(
            words(11.0, place_color, place.to_owned())
                .max_w(px(110.0))
                .truncate(),
        )
        .children(stop)
        .when_some(child, |row, (parent_chat_id, child_thread_id)| {
            let request = SubagentTranscriptRequest {
                parent_chat_id,
                item_id: sub.item_id.clone(),
                child_thread_id,
                role_label: sub.role_label.clone(),
                identity: sub.identity.clone(),
                ui_state: sub.ui_state,
                state_reason: sub.state_reason.clone(),
                stalled: sub.stalled,
            };
            row.cursor_pointer()
                .role(Role::Button)
                .keyboard_stop(&palette)
                .hover(move |row| row.bg(palette.row_hover))
                .on_click(picks(state, move |state, _, cx| {
                    state.open_subagent(request.clone(), cx);
                }))
                .child(tinted_icon(IconName::ChevronRight, 11.0, palette.text_dim).flex_shrink_0())
        });
    let Some(child) = from_sage.filter(|_| waits) else {
        return div().child(row);
    };
    let accent = palette.accent_text;
    let once = |state: &mut WorkbenchState, parent: &str, child: &str, cx: &mut Context<_>| {
        state.approve_delegated_spawn(parent, child, false, cx);
    };
    let always = |state: &mut WorkbenchState, parent: &str, child: &str, cx: &mut Context<_>| {
        state.approve_delegated_spawn(parent, child, true, cx);
    };
    let allow = button("allow", "Allow", accent, child.clone(), once);
    let allow_chat = (!sub.is_shared_write).then(|| {
        let label = "Allow for this chat";
        button("allow-chat", label, accent, child.clone(), always)
    });
    let no = WorkbenchState::decline_delegated_spawn;
    let decline = button("dec", "Decline", palette.danger, child, no);
    let allow_bg = palette.accent.opacity(0.16);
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
                .flex_wrap()
                .child(allow.bg(allow_bg))
                .children(allow_chat.map(|button| button.bg(allow_bg)))
                .child(decline),
        )
}
