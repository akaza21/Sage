use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};

use super::ThreadsPage;
use super::connector::{
    CONNECTOR_END_X_PX, ELBOW_R_PX, GROUP_PAD_PX, GROUP_RADIUS_PX, TRUNK_X_PX, host_cell,
    tree_connector,
};
use super::details::one_line;
use super::rows::{RowLook, age_cell, group_row_shell, update_cell};
use super::table::{LAST_SUB_THREAD_ROW_PX, SUB_THREAD_ROW_PX, TableThread};
use crate::state::{SideChat, WorkbenchState};
use crate::theme::ui_px;
use crate::ui::{Status, host_icon_for, status_label, unread_dot, words};

pub(super) fn open_side_thread(page: &ThreadsPage, side: &SideChat, cx: &mut Context<ThreadsPage>) {
    let (host_id, project_id, chat_id) =
        (side.host_id, side.project_id.clone(), side.chat_id.clone());
    page.state.update(cx, |state, cx| {
        state.open_chat_of_host(host_id, &project_id, chat_id, cx);
    });
}

fn latest_side_update(
    page: &ThreadsPage,
    state: &WorkbenchState,
    owner: &TableThread,
    side: &SideChat,
    status: Option<Status>,
) -> SharedString {
    if status == Some(Status::NeedsInput)
        && let Some(q) = state.open_requests_question_in(side.host_id, &side.work.chat_ids)
    {
        return one_line(q);
    }
    if let Some(text) = page
        .details
        .get(&owner.row.thread.thread_id)
        .and_then(|d| d.chat_results.get(&side.chat_id))
    {
        return text.clone();
    }
    if let Some(res) = state
        .thread_summary(&side.chat_id)
        .and_then(|s| s.result.as_ref())
    {
        return one_line(&res.text);
    }
    if status == Some(Status::Running) {
        return "Working…".into();
    }
    state
        .unsent_side_text(side)
        .map(Into::into)
        .unwrap_or_default()
}

pub(super) fn render_side_thread(
    page: &ThreadsPage,
    owner: &TableThread,
    side: &SideChat,
    last: bool,
    look: &RowLook,
    cx: &Context<ThreadsPage>,
) -> AnyElement {
    let state = page.state.read(cx);
    let (palette, columns) = (look.palette, look.layout.columns());
    let show_host_col = columns.host.is_some() && look.details.computer;
    let title: SharedString = state
        .unsent_side_text(side)
        .filter(|_| side.title.trim().is_empty() || side.title == "New chat")
        .unwrap_or_else(|| state.shown_chat_title(&side.chat_id))
        .into();
    let host_name: SharedString = state.host_display_name(&side.host_id).into();
    let status = state.side_chat_status(side.host_id, side);
    let update = latest_side_update(page, state, owner, side, status);
    let age = (side.updated_at > 0)
        .then(|| look.details.age(side.updated_at, look.now_ms))
        .flatten();
    let words_without_status = if side.offline_cached && !state.is_host_connected(&side.host_id) {
        "Not loaded"
    } else {
        "Not started"
    };
    let host_selector = format!("side-thread-host-{}", side.chat_id);
    let inner = group_row_shell(
        &side.chat_id,
        title.clone(),
        SUB_THREAD_ROW_PX,
        false,
        last,
        look,
        cx,
    )
    .child(tree_connector(
        TRUNK_X_PX,
        SUB_THREAD_ROW_PX / 2.0,
        ELBOW_R_PX,
        CONNECTOR_END_X_PX,
        last,
        palette,
    ))
    .child(
        h_flex()
            .flex_1()
            .min_w_0()
            .pl(px(31.0))
            .gap(px(7.0))
            .items_center()
            .child(words(13.5, palette.text_body, title).min_w_0().truncate())
            .children(unread_dot(
                &side.chat_id,
                side.work.unread && look.details.status,
                &palette,
            ))
            .when(!show_host_col && look.details.computer, |cell| {
                cell.child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(px(4.0))
                        .items_center()
                        .text_size(ui_px(11.5))
                        .text_color(palette.text_muted)
                        .child(Icon::new(host_icon_for(&side.host_id)).size(px(12.0)))
                        .child(div().max_w(px(96.0)).truncate().child(host_name.clone())),
                )
            }),
    )
    .children(show_host_col.then(|| {
        let width = columns.host.unwrap_or(0.0);
        host_cell(width, side.host_id, host_name, side.offline_cached, palette)
            .debug_selector(move || host_selector)
    }))
    .children(columns.update.map(|width| {
        update_cell(width, update)
            .text_size(ui_px(12.5))
            .text_color(palette.text_muted)
    }))
    .children(look.details.status.then(|| {
        div()
            .w(px(columns.status))
            .flex_shrink_0()
            .text_size(ui_px(12.0))
            .text_color(palette.text_muted)
            .map(|cell| match status {
                Some(status) => cell.child(status_label(status, &palette)),
                None => cell.child(words_without_status),
            })
    }))
    .children(
        look.details
            .age
            .then(|| age_cell(columns.updated, age.unwrap_or_default(), palette)),
    )
    .child(div().w(px(columns.actions)).flex_shrink_0());

    let slice = div()
        .h(px(SUB_THREAD_ROW_PX))
        .w_full()
        .bg(palette.surface_elevated)
        .border_l_1()
        .border_r_1()
        .when(last, |s| s.border_b_1().rounded_b(px(GROUP_RADIUS_PX)))
        .border_color(palette.hairline_strong)
        .overflow_hidden()
        .child(inner);

    if last {
        div()
            .h(px(LAST_SUB_THREAD_ROW_PX))
            .w_full()
            .pb(px(GROUP_PAD_PX))
            .child(slice)
            .into_any_element()
    } else {
        slice.into_any_element()
    }
}
