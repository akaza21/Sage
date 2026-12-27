//! Shared Agent Mode & Workbench calm widgets: flat tool rows with muted non-alarming errors,
//! calm Linear dark error cards, and calm semantic header strips.

use gpui::{
    AnyElement, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Stateful, Styled, div, prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use super::ChatSlot;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, active_conversation_width, ui_px};
use crate::ui::{KeyboardStop as _, Named as _, ghost_icon_button, tinted_icon, words};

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

/// Reusable calm Linear dark error card (`surface_elevated` + `danger.opacity(0.28)` hairline).
pub(crate) fn render_calm_error_card(
    title: &str,
    detail: Option<&str>,
    palette: &SagePalette,
) -> Div {
    let icon = tinted_icon(IconName::CircleAlert, 14.0, palette.danger.opacity(0.85));
    calm_card(icon, title, detail, palette.danger.opacity(0.28), palette)
}

pub(super) fn calm_card(
    icon: Icon,
    title: &str,
    detail: Option<&str>,
    border: Hsla,
    palette: &SagePalette,
) -> Div {
    let line = |size, color, text: &str| {
        words(size, color, text.to_owned())
            .w_full()
            .min_w_0()
            .whitespace_normal()
    };
    let title = line(12.5, palette.text_primary, title).font_medium();
    let detail =
        detail.map(|text| line(12.0, palette.text_secondary, text).line_height(ui_px(17.0)));
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(9.0))
                .child(div().pt(px(2.0)).flex_shrink_0().child(icon))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(title)
                        .children(detail),
                ),
        )
}

const BANNER_TEXT_WIDTH: f32 = 280.0;

/// Calm editor/workbench banner strip (`surface_elevated` + soft semantic hairline).
pub(crate) fn render_calm_banner_strip(
    message: String,
    border_color: Hsla,
    icon_color: Hsla,
    actions: AnyElement,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .flex_shrink_0()
        .flex_wrap()
        .px_3()
        .py_1p5()
        .justify_end()
        .gap_2()
        .bg(palette.surface_elevated)
        .border_b_1()
        .border_color(border_color)
        .child(
            h_flex()
                .flex_grow(1.0)
                .flex_basis(px(BANNER_TEXT_WIDTH))
                .min_w_0()
                .items_center()
                .gap(px(7.0))
                .child(tinted_icon(IconName::CircleAlert, 13.0, icon_color).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_primary)
                        .child(message),
                ),
        )
        .child(actions)
        .into_any_element()
}

#[derive(Clone, Copy)]
pub(super) enum BannerActionStyle {
    Pill,
    GhostPrimary,
    GhostMuted,
}

pub(super) fn banner_button(
    id: String,
    icon: Icon,
    label: &'static str,
    style: BannerActionStyle,
    palette: &SagePalette,
) -> Stateful<Div> {
    let is_pill = matches!(style, BannerActionStyle::Pill);
    let (color, hover_color) = match style {
        BannerActionStyle::Pill => (palette.text_primary, palette.text_primary),
        BannerActionStyle::GhostPrimary => (palette.text_secondary, palette.text_primary),
        BannerActionStyle::GhostMuted => (palette.text_muted, palette.text_secondary),
    };
    let hover_fill = if is_pill {
        palette.fill_active
    } else {
        palette.row_hover
    };
    h_flex()
        .named(id)
        .h(px(24.0))
        .px(px(if is_pill { 8.0 } else { 6.5 }))
        .gap(px(4.0))
        .items_center()
        .rounded(px(6.0))
        .when(is_pill, |button| {
            button
                .bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
        })
        .cursor_pointer()
        .button_stop(label, palette)
        .hover(move |button| button.bg(hover_fill).text_color(hover_color))
        .text_size(ui_px(11.5))
        .text_color(color)
        .when(!matches!(style, BannerActionStyle::GhostMuted), |button| {
            button.font_medium()
        })
        .child(icon)
        .child(label)
}
