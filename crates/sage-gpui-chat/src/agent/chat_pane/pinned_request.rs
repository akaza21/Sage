use gpui::{
    Div, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::Button;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::ghost_icon_button;

pub(super) fn render_pin_button(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat_id: Option<&str>,
    slot_tag: &'static str,
    palette: &SagePalette,
) -> Option<Button> {
    let chat_id = chat_id?;
    let has_turns =
        |chat: &sage_gpui_core::state::LoadedChat| !chat.page.turns.as_slice().is_empty();
    if !s.chat_pages.get(chat_id).is_some_and(has_turns) {
        return None;
    }
    let (label, color) = if s.is_request_pinned(chat_id) {
        ("Unpin first request", palette.accent_text)
    } else {
        ("Pin first request", palette.text_secondary)
    };
    let icon = Icon::new(AssetIcon::Pin).text_color(color);
    let id = format!("hdr-pin-request-{slot_tag}");
    Some(toggle_button(id, icon, label, chat_id, state).small())
}

pub(super) fn render_pinned_request(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat_id: &str,
    slot_tag: &'static str,
    palette: &SagePalette,
) -> Option<Div> {
    let text = s.pinned_request(chat_id)?;
    let full = text.clone();
    let strip = h_flex()
        .debug_selector(move || format!("pinned-request-{slot_tag}"))
        .h(px(34.0))
        .flex_shrink_0()
        .pl(px(16.0))
        .pr(px(6.0))
        .gap(px(8.0))
        .bg(palette.surface_elevated)
        .border_b_1()
        .border_color(palette.hairline)
        .text_size(ui_px(12.0))
        .text_color(palette.text_secondary)
        .child(Icon::new(AssetIcon::Pin).size(px(12.0)).flex_shrink_0())
        .child(
            div()
                .id(SharedString::from(format!("pinned-text-{slot_tag}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .tooltip(move |window, cx| {
                    let full = full.clone();
                    Tooltip::element(move |_, _| div().max_w(px(480.0)).child(full.clone()))
                        .build(window, cx)
                })
                .child(text),
        )
        .child(toggle_button(
            format!("unpin-request-{slot_tag}"),
            Icon::new(IconName::Close),
            "Unpin first request",
            chat_id,
            state,
        ));
    Some(strip)
}

fn toggle_button(
    id: String,
    icon: Icon,
    label: &'static str,
    chat_id: &str,
    state: &Entity<WorkbenchState>,
) -> Button {
    let (state, chat_id, selector) = (state.clone(), chat_id.to_owned(), id.clone());
    ghost_icon_button(id, icon, label)
        .debug_selector(move || selector.clone())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |s, cx| s.toggle_pinned_request(&chat_id, cx));
        })
}
