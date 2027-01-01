//! Shared Agent Mode & Workbench calm widgets: flat tool rows with muted non-alarming errors,
//! calm Linear dark error cards, and calm semantic header strips.

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Styled, div, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use super::ChatSlot;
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
    open: impl Fn(&mut WorkbenchState, &mut Context<WorkbenchState>) + 'static,
) -> Button {
    let (id, state) = (id.into(), state.clone());
    let selector = id.clone();
    ghost_icon_button(id, icon, label)
        .debug_selector(move || selector.to_string())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |s, cx| open(s, cx));
        })
}

/// Single shared "Open in Editor" icon button used across Changes and Diff view (`R1`/`U6`).
/// Opens a per-file Diff tab in Editor review mode when a resource is supplied.
pub(crate) fn open_in_editor_button(
    id: impl Into<SharedString>,
    resource: Option<ResourceRef>,
    state: Entity<WorkbenchState>,
) -> Button {
    let open = move |s: &mut WorkbenchState, cx: &mut Context<WorkbenchState>| match &resource {
        Some(resource) => {
            let chat = s.active_chat_id.clone();
            let turn = s.active_right_pane_pinned_turn().map(str::to_owned);
            s.enter_editor_review_for_file_in_chat(chat, turn, resource.clone(), cx);
        }
        None => s.set_window_mode(WorkbenchWindowMode::Editor, cx),
    };
    editor_button(id, IconName::FileText, "Open in Editor", &state, open)
}

pub(super) fn open_chat_in_editor_button(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat_id: Option<&str>,
    slot: ChatSlot,
    palette: &SagePalette,
) -> Option<Button> {
    if slot == ChatSlot::Editor || s.active_project.is_none() || s.is_active_project_private() {
        return None;
    }
    let id = format!("hdr-open-editor-{}", slot.tag());
    let icon = Icon::new(IconName::FileText).text_color(palette.text_secondary);
    let chat_id = chat_id.map(str::to_owned);
    let open = move |s: &mut WorkbenchState, cx: &mut Context<WorkbenchState>| {
        s.open_chat_in_editor(chat_id.as_deref(), cx);
    };
    Some(editor_button(id, icon, "Open in Editor", state, open).small())
}

/// Opens a per-file Diff tab in Editor review mode scoped to `(chat_id, turn_id, resource)`.
pub(crate) fn open_review_in_editor_button_for_turn(
    id: impl Into<SharedString>,
    resource: ResourceRef,
    chat_id: Option<String>,
    turn_id: String,
    state: Entity<WorkbenchState>,
) -> Button {
    let label = "Open diff in Editor";
    editor_button(id, IconName::FileText, label, &state, move |s, cx| {
        let (chat, turn) = (chat_id.clone(), Some(turn_id.clone()));
        s.enter_editor_review_for_file_in_chat(chat, turn, resource.clone(), cx);
    })
}

pub(super) use sage_gpui_core::ui::{BannerActionStyle, banner_button, calm_card};
