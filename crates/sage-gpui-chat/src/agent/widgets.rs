//! Shared Agent Mode & Workbench calm widgets: flat tool rows with muted non-alarming errors,
//! calm Linear dark error cards, and calm semantic header strips.

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, active_conversation_width, ui_px};
use sage_gpui_core::ui::{ghost_icon_button, tinted_icon, words};

pub(super) fn conversation_column() -> Div {
    div()
        .w_full()
        .max_w(active_conversation_width())
        .mx_auto()
        .px(px(16.0))
}

pub(super) fn file_badges(
    root: Option<String>,
    by_command: bool,
    palette: &SagePalette,
) -> impl Iterator<Item = Div> {
    let command = by_command.then(|| "by command".to_owned());
    let palette = *palette;
    root.into_iter().chain(command).map(move |label| {
        div()
            .px(px(4.0))
            .py(px(1.0))
            .flex_shrink_0()
            .rounded(px(4.0))
            .bg(palette.fill_soft)
            .text_size(ui_px(10.0))
            .text_color(palette.text_muted)
            .child(label)
    })
}

/// Quiet muted inline row replacing a stale `AuthRequired` card once that harness has signed in
/// again (`O3`), with zero Sign-in or Open Settings action buttons.
pub(super) fn render_recovered_auth_row(turn_id: &str, palette: &SagePalette) -> AnyElement {
    let selector = format!("err-auth-recovered-{turn_id}");
    h_flex()
        .debug_selector(move || selector)
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(7.0))
        .py(px(2.0))
        .child(tinted_icon(AssetIcon::Lock, 12.0, palette.text_dim))
        .child(words(
            12.0,
            palette.text_muted,
            "Sign-in needed then; signed in since",
        ))
        .into_any_element()
}

fn editor_button(
    id: impl Into<SharedString>,
    icon: impl Into<Icon>,
    label: &'static str,
    state: &Entity<WorkbenchState>,
    open: impl Fn(&mut WorkbenchState, f32, &mut Context<WorkbenchState>) + 'static,
) -> Button {
    let (id, state) = (id.into(), state.clone());
    let selector = id.clone();
    ghost_icon_button(id, icon, label)
        .debug_selector(move || selector.to_string())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let width = f32::from(window.viewport_size().width);
            state.update(cx, |s, cx| open(s, width, cx));
        })
}

/// Opens a per-file Review tab in Editor mode scoped to `(chat_id, turn_id, resource)`.
pub(crate) fn open_review_in_editor_button_for_turn(
    id: impl Into<SharedString>,
    resource: ResourceRef,
    chat_id: Option<String>,
    turn_id: String,
    state: Entity<WorkbenchState>,
) -> Button {
    let label = "Open diff in Editor";
    editor_button(
        id,
        IconName::FileText,
        label,
        &state,
        move |s, width, cx| {
            let (chat, turn) = (chat_id.clone(), Some(turn_id.clone()));
            s.enter_editor_review_for_file_in_chat_with_width(
                chat,
                turn,
                resource.clone(),
                Some(width),
                cx,
            );
        },
    )
}

pub(super) use sage_gpui_core::ui::{BannerActionStyle, banner_button, calm_card};
