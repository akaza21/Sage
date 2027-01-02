use gpui::{
    App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, div, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

use sage_gpui_core::loading::render_load_error_box;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{tinted_icon, words};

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
            words(30.0, palette.text_primary, title)
                .flex_shrink_0()
                .line_height(ui_px(38.0))
                .font_weight(FontWeight::SEMIBOLD),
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
        .debug_selector(|| "page-search".to_owned())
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
        .child(tinted_icon(IconName::Search, 14.0, palette.text_muted).flex_shrink_0())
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
    words(13.0, palette.text_secondary, line.into()).pt(px(26.0))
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
            words(14.0, palette.text_primary, title)
                .truncate()
                .line_height(ui_px(21.0))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            h_flex()
                .gap(px(6.0))
                .text_size(ui_px(12.0))
                .line_height(ui_px(18.0))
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
    let message = format!("Could not load your threads: {error}");
    let state = state.clone();
    Some(page_error(id, message, palette, move |cx| {
        state.update(cx, |state, cx| state.ensure_thread_list(cx));
    }))
}
