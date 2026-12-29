use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathBuilder, Pixels, SharedString, Styled as _, Window, canvas, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};
use sage_host_protocol::id::HostId;

use super::ThreadsPage;
use super::details::one_line;
use super::rows::{RowLook, age_cell, group_row_shell, update_cell};
use super::table::{LAST_SUB_THREAD_ROW_PX, SUB_THREAD_ROW_PX, TableThread};
use crate::state::{SideChat, WorkbenchState};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Status, host_icon_for, status_label, unread_dot, words};

pub(super) const GROUP_RADIUS_PX: f32 = 10.0;
pub(super) const INNER_RADIUS_PX: f32 = 9.0;
pub(super) const GROUP_PAD_PX: f32 = 4.0;
pub(super) const TRUNK_X_PX: f32 = 16.5;
const ELBOW_R_PX: f32 = 8.0;
const CONNECTOR_END_X_PX: f32 = 31.0;
const KAPPA: f32 = 0.55228475;

pub(super) fn open_side_thread(page: &ThreadsPage, side: &SideChat, cx: &mut Context<ThreadsPage>) {
    let (host_id, project_id, chat_id) =
        (side.host_id, side.project_id.clone(), side.chat_id.clone());
    page.state.update(cx, |state, cx| {
        state.open_chat_of_host(host_id, &project_id, chat_id, cx);
    });
}

pub(super) fn host_cell(
    width: f32,
    host_id: HostId,
    host_name: SharedString,
    offline_cached: bool,
    palette: SagePalette,
) -> Div {
    h_flex()
        .w(px(width))
        .flex_shrink_0()
        .min_w_0()
        .gap(px(6.0))
        .items_center()
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .child(
            Icon::new(host_icon_for(&host_id))
                .size(px(13.0))
                .flex_shrink_0(),
        )
        .child(div().min_w_0().truncate().child(host_name))
        .when(offline_cached, |cell| {
            cell.child(
                div()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .bg(palette.row_hover)
                    .text_size(ui_px(10.0))
                    .text_color(palette.text_muted)
                    .child("Cached"),
            )
        })
}

pub(super) fn parent_trunk_tail(trunk_x: f32, start_y: f32, palette: SagePalette) -> AnyElement {
    let color = connector_color(palette);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let bottom = f32::from(bounds.size.height);
            if bottom <= start_y {
                return;
            }
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            paint_stroke(window, px(1.25), color, |path| {
                path.move_to(at(trunk_x, start_y));
                path.line_to(at(trunk_x, bottom));
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

pub(super) fn tree_connector(
    trunk_x: f32,
    mid_y: f32,
    elbow_r: f32,
    end_x: f32,
    last: bool,
    palette: SagePalette,
) -> AnyElement {
    let color = connector_color(palette);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let height = f32::from(bounds.size.height);
            let r = elbow_r.min(mid_y).min((end_x - trunk_x).max(0.0));
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            let draw_elbow = |path: &mut PathBuilder| {
                path.cubic_bezier_to(
                    at(trunk_x + r, mid_y),
                    at(trunk_x, mid_y - r + KAPPA * r),
                    at(trunk_x + r - KAPPA * r, mid_y),
                );
                path.line_to(at(end_x, mid_y));
            };
            paint_stroke(window, px(1.25), color, |path| {
                if last {
                    path.move_to(at(trunk_x, 0.0));
                    path.line_to(at(trunk_x, mid_y - r));
                    draw_elbow(path);
                } else {
                    path.move_to(at(trunk_x, 0.0));
                    path.line_to(at(trunk_x, height));
                    path.move_to(at(trunk_x, mid_y - r));
                    draw_elbow(path);
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn connector_color(palette: SagePalette) -> Hsla {
    palette
        .text_muted
        .opacity(if palette.is_dark { 0.48 } else { 0.42 })
}

fn paint_stroke(
    window: &mut Window,
    width: Pixels,
    color: Hsla,
    draw: impl FnOnce(&mut PathBuilder),
) {
    let mut path = PathBuilder::stroke(width);
    draw(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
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
