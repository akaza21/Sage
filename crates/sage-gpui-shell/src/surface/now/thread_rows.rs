use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::HarnessMark;

use super::model::ThreadRow;
use sage_gpui_chat::agent::format_relative_age;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, harness_mark, ui_px};
use sage_gpui_core::ui::{Status, status_mark};

pub(super) fn open_thread(state: &Entity<WorkbenchState>, thread: &ThreadRow, cx: &mut App) {
    if let Some(project_id) = &thread.project_id {
        state.update(cx, |s, cx| {
            s.open_chat_in_agent(project_id, thread.opens.clone(), cx);
        });
    }
}

pub(super) fn open_in_agent(
    id: &'static str,
    state: &Entity<WorkbenchState>,
    thread: &ThreadRow,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let (state, thread) = (state.clone(), thread.clone());
    let hover = palette.text_primary;
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label("Open in Agent")
        .tab_index(0)
        .flex_shrink_0()
        .gap(px(6.0))
        .items_center()
        .whitespace_nowrap()
        .cursor_pointer()
        .font_medium()
        .text_color(palette.accent_text)
        .hover(move |s| s.text_color(hover))
        .focus_visible(move |s| s.text_color(hover))
        .on_click(move |_, _, cx| open_thread(&state, &thread, cx))
        .child("Open in Agent")
        .child(Icon::new(AssetIcon::ArrowUpRight).size(px(13.0)))
}

fn status_tile(thread: &ThreadRow, size: f32, palette: &SagePalette) -> impl IntoElement + use<> {
    let tint = match thread.status {
        Status::Running => palette.accent,
        Status::Failed => palette.danger,
        Status::Interrupted | Status::Waiting => palette.text_muted,
        _ => palette.success,
    };
    h_flex()
        .size(px(size))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint.opacity(0.12))
        .child(status_mark(thread.status, palette))
}

pub(super) fn thread_list(
    state: &Entity<WorkbenchState>,
    threads: &[ThreadRow],
    now_ms: i64,
    show_host: bool,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    let last = threads.len().saturating_sub(1);
    v_flex()
        .mt(px(6.0))
        .children(threads.iter().enumerate().map(|(index, thread)| {
            v_flex()
                .child(thread_row(state, thread, now_ms, show_host, palette))
                .when(index < last, |item| {
                    item.child(div().mx(px(10.0)).h(px(1.0)).bg(palette.hairline))
                })
        }))
}

pub(super) fn title_and_place(thread: &ThreadRow, palette: &SagePalette) -> gpui::Div {
    let title = div().min_w_0().flex_shrink(10.0).truncate();
    h_flex()
        .min_w_0()
        .gap(px(8.0))
        .text_color(palette.text_muted)
        .child(title.child(thread.title.clone()))
        .children(thread.host_id.is_remote().then(|| {
            let place = format!("{} · {}", thread.project, thread.host_name);
            div()
                .min_w_0()
                .truncate()
                .text_color(palette.text_dim)
                .child(place)
        }))
}

fn thread_row(
    state: &Entity<WorkbenchState>,
    thread: &ThreadRow,
    now_ms: i64,
    show_host: bool,
    palette: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let meta = if show_host || thread.host_id.is_remote() {
        format!("{} · {}", thread.project, thread.host_name)
    } else {
        thread.project.clone()
    };
    let line = if thread.line.is_empty() {
        meta
    } else {
        format!("{meta} · {}", thread.line)
    };
    let (hover, focus) = (palette.row_hover, palette.accent);
    let id = SharedString::from(format!("now-row-{}", thread.id));
    let row = h_flex()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .h(px(63.0))
        .flex_shrink_0()
        .px(px(10.0))
        .rounded(px(8.0))
        .gap(px(14.0))
        .items_center()
        .child(status_tile(thread, 28.0, palette))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(ui_px(14.0))
                        .line_height(ui_px(20.0))
                        .font_medium()
                        .text_color(palette.text_primary)
                        .child(thread.title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(ui_px(13.0))
                        .line_height(ui_px(19.0))
                        .text_color(palette.text_secondary)
                        .child(line),
                ),
        )
        .children(brand_mark(thread, 13.0, palette))
        .child(
            div()
                .flex_shrink_0()
                .min_w(ui_px(28.0))
                .text_right()
                .text_size(ui_px(12.0))
                .text_color(palette.text_muted)
                .child(format_relative_age(thread.at, now_ms)),
        );
    if thread.project_id.is_none() {
        return row;
    }
    let (state, target) = (state.clone(), thread.clone());
    row.role(Role::Button)
        .aria_label(thread.title.clone())
        .tab_index(0)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .focus_visible(move |s| s.border_1().border_color(focus))
        .on_click(move |_, _, cx| open_thread(&state, &target, cx))
}

fn brand_mark(thread: &ThreadRow, size: f32, palette: &SagePalette) -> Option<AnyElement> {
    thread
        .brand
        .map(|brand| harness_mark(&HarnessMark::Brand(brand), size, palette))
}

pub(super) fn only_thread(
    state: &Entity<WorkbenchState>,
    thread: &ThreadRow,
    palette: &SagePalette,
) -> impl IntoElement + use<> {
    v_flex()
        .mt(px(12.0))
        .gap(px(14.0))
        .child(
            h_flex()
                .debug_selector(|| "now-only-thread".to_owned())
                .px(px(22.0))
                .py(px(20.0))
                .gap(px(16.0))
                .items_center()
                .rounded(px(14.0))
                .bg(palette.surface_elevated)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(status_tile(thread, 34.0, palette))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(ui_px(16.0))
                                .line_height(ui_px(24.0))
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .child(thread.title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(ui_px(13.0))
                                .text_color(palette.text_secondary)
                                .child(if thread.line.is_empty() {
                                    thread.host_name.clone()
                                } else {
                                    format!("{} · {}", thread.host_name, thread.line)
                                }),
                        ),
                )
                .children(brand_mark(thread, 14.0, palette))
                .when(thread.project_id.is_some(), |card| {
                    card.child(div().text_size(ui_px(13.0)).child(open_in_agent(
                        "now-only-open",
                        state,
                        thread,
                        palette,
                    )))
                }),
        )
        .child(
            h_flex()
                .px(px(6.0))
                .gap_x(px(22.0))
                .gap_y(px(8.0))
                .flex_wrap()
                .text_size(ui_px(12.5))
                .text_color(palette.text_secondary)
                .children(thread.subagents.iter().map(|(id, title, status)| {
                    let selector = format!("now-subagent-{id}");
                    h_flex()
                        .debug_selector(move || selector)
                        .gap(px(7.0))
                        .items_center()
                        .child(status_mark(*status, palette))
                        .child(title.clone())
                })),
        )
}
