use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_host_protocol::id::HostId;

use super::ThreadsPage;
use super::details::SubagentLine;
use super::rows::{RowLook, age_cell, row_shell, update_cell};
use super::table::SUBAGENT_ROW_PX;
use crate::state::SubagentTranscriptRequest;
use crate::surface::host_popover::host_icon_for;
use crate::ui::status_label;

pub(super) fn open_thread_subagent(
    page: &ThreadsPage,
    project_id: &str,
    thread_id: &str,
    line: &SubagentLine,
    cx: &mut Context<ThreadsPage>,
) {
    let delegated = line.delegated.as_ref();
    let parent = delegated
        .filter(|agent| agent.depth <= 1)
        .map_or(thread_id, |agent| agent.parent_chat_id.as_str());
    page.state.update(cx, |state, cx| {
        if !state.open_chat_in_agent(project_id, parent.to_owned(), cx) {
            return;
        }
        let Some(agent) = delegated else {
            return;
        };
        let request = SubagentTranscriptRequest {
            parent_chat_id: agent.parent_chat_id.clone(),
            item_id: agent.subthread_id.clone(),
            child_thread_id: agent.subthread_id.clone(),
            role_label: agent.title.clone(),
            identity: state.resolve_sagerun_subagent_identity(agent),
            ui_state: sage_ui_model::SubagentUiState::from_sagerun(
                agent.state.as_str(),
                agent.wait_reason.map(|reason| reason.as_str()),
            ),
            state_reason: agent.state_reason.clone(),
            stalled: agent.stalled,
        };
        state.open_subagent(request, cx);
    });
}

pub(super) fn render_subagent(
    line: &SubagentLine,
    host_id: HostId,
    host_name: &SharedString,
    last: bool,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> AnyElement {
    let (palette, columns) = (look.palette, look.layout.columns());
    let age = look.details.age(line.updated_at, look.now_ms);
    let branch = palette.text_muted.opacity(0.5);
    row_shell(&line.id, SUBAGENT_ROW_PX, look, cx)
        .when(!look.selected, |row| {
            row.bg(palette.surface_elevated.opacity(0.4))
        })
        .border_b_1()
        .border_color(palette.hairline)
        .when(!last, |row| {
            row.child(
                div()
                    .absolute()
                    .left(px(22.0))
                    .top_0()
                    .bottom(px(-1.0))
                    .w(px(1.0))
                    .bg(branch),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(22.0))
                .top_0()
                .w(px(12.0))
                .h(px(23.0))
                .border_l_1()
                .border_b_1()
                .border_color(branch),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(38.0))
                .truncate()
                .text_size(px(13.5))
                .text_color(palette.text_body)
                .child(line.name.clone()),
        )
        .children(columns.subagents.map(|width| {
            h_flex()
                .w(px(width))
                .flex_shrink_0()
                .min_w_0()
                .gap(px(6.0))
                .items_center()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .when(look.details.computer, |cell| {
                    cell.child(
                        Icon::new(host_icon_for(&host_id))
                            .size(px(13.0))
                            .flex_shrink_0(),
                    )
                    .child(div().min_w_0().truncate().child(host_name.clone()))
                })
        }))
        .children(columns.update.map(|width| {
            update_cell(width, line.update.clone())
                .text_size(px(12.0))
                .text_color(palette.text_muted)
        }))
        .children(look.details.status.then(|| {
            div()
                .w(px(columns.status))
                .flex_shrink_0()
                .child(status_label(
                    SharedString::from(format!("thread-status-{}", line.id)),
                    line.status,
                    &palette,
                ))
        }))
        .children(age.map(|age| age_cell(columns.updated, age, palette)))
        .child(
            h_flex()
                .w(px(columns.actions))
                .flex_shrink_0()
                .justify_end()
                .pr(px(8.0))
                .child(
                    Icon::new(AssetIcon::ArrowUpRight)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                ),
        )
        .into_any_element()
}
