use gpui::{
    App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Stateful, Styled as _, div, prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::loading::render_load_error_box;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::icon_button;

pub(super) const PAGE_MAX_PX: f32 = 780.0;
pub(super) const PAGE_INSET_PX: f32 = 24.0;

pub(super) fn page_column(content: impl IntoElement) -> Div {
    div().w_full().px(px(PAGE_INSET_PX)).child(
        div()
            .w_full()
            .max_w(px(PAGE_MAX_PX))
            .mx_auto()
            .child(content),
    )
}

pub(super) fn page_frame(
    name: &'static str,
    title: &'static str,
    action: Option<impl IntoElement>,
    palette: SagePalette,
) -> Div {
    let header = h_flex()
        .h(px(38.0))
        .gap(px(16.0))
        .items_center()
        .justify_between()
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(30.0))
                .line_height(px(38.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_primary)
                .child(title),
        )
        .children(action);
    v_flex()
        .debug_selector(move || format!("surface-page-{name}"))
        .relative()
        .size_full()
        .pt(px(66.0))
        .child(page_column(header).flex_shrink_0())
}

pub(super) fn search_field(search: &Entity<InputState>, palette: SagePalette) -> Div {
    h_flex()
        .w(px(360.0))
        .min_w_0()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(9.0))
        .bg(palette.input_bg)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(
            Icon::new(IconName::Search)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(palette.text_muted),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(search)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(true),
            ),
        )
}

pub(super) fn page_note(line: impl Into<SharedString>, palette: SagePalette) -> Div {
    div()
        .pt(px(26.0))
        .text_size(px(13.0))
        .text_color(palette.text_secondary)
        .child(line.into())
}

pub(super) fn row_text(
    title: impl IntoElement,
    detail: impl IntoElement,
    palette: &SagePalette,
) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .text_size(px(14.0))
                .line_height(px(21.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_primary)
                .child(title),
        )
        .child(
            h_flex()
                .gap(px(6.0))
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(palette.text_muted)
                .child(detail),
        )
}

pub(super) fn page_error(
    id: &'static str,
    message: String,
    palette: SagePalette,
    retry: impl Fn(&mut App) + 'static,
) -> Div {
    div()
        .debug_selector(move || id.to_owned())
        .pt(px(26.0))
        .child(render_load_error_box(
            id,
            message,
            palette,
            Some(Box::new(retry)),
        ))
}

pub(super) fn threads_error(
    id: &'static str,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &App,
) -> Option<Div> {
    let error = state.read(cx).thread_list().error()?;
    let message = format!("Couldn't load your threads: {error}");
    let state = state.clone();
    Some(page_error(id, message, palette, move |cx| {
        state.update(cx, |state, cx| state.ensure_thread_list(cx));
    }))
}

pub(super) fn selectable_row(
    id: impl Into<SharedString>,
    height: f32,
    selected: bool,
    focused: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    h_flex()
        .id(id.clone())
        .debug_selector(move || selector.to_string())
        .group(id)
        .relative()
        .w_full()
        .h(px(height))
        .items_center()
        .cursor_pointer()
        .hover(move |style| style.bg(palette.row_hover).rounded(px(8.0)))
        .when(selected, |row| {
            row.bg(palette.row_selected).rounded(px(8.0))
        })
        .when(focused, |row| {
            row.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(palette.accent),
            )
        })
}

pub(super) fn row_action(
    id: String,
    icon: impl Into<Icon>,
    label: &'static str,
    tab_stop: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let id = SharedString::from(id);
    let selector = id.clone();
    icon_button(id, icon.into().size(px(15.0)), label)
        .text_color(palette.text_secondary)
        .debug_selector(move || selector.to_string())
        .border_1()
        .border_color(transparent_black())
        .hover(move |style| style.bg(palette.fill_soft))
        .when(tab_stop, |button| button.tab_index(0))
        .focus_visible(move |style| style.border_color(palette.accent))
}
