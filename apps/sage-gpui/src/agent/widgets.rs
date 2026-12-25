//! Shared Agent Mode & Workbench calm widgets: flat tool rows with muted non-alarming errors,
//! calm Linear dark error cards, and calm semantic header strips.

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use super::ChatSlot;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, active_conversation_width};
use crate::ui::ghost_icon_button;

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
            .text_size(px(10.0))
            .text_color(palette.text_muted)
            .child(label)
    })
}

/// Quiet muted inline row replacing a stale `AuthRequired` card once that harness has signed in
/// again (`O3`), with zero Sign-in or Open Settings action buttons.
pub(super) fn render_recovered_auth_row(turn_id: &str, palette: &SagePalette) -> AnyElement {
    let dbg_id = turn_id.to_owned();
    h_flex()
        .debug_selector(move || format!("err-auth-recovered-{dbg_id}"))
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(7.0))
        .py(px(2.0))
        .child(
            Icon::new(AssetIcon::Lock)
                .size(px(12.0))
                .text_color(palette.text_dim),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child("Sign-in needed then; signed in since"),
        )
        .into_any_element()
}

/// Single shared "Open in Editor" icon button used across Changes and Diff view (`R1`/`U6`).
/// Opens a per-file Diff tab in Editor review mode when a resource is supplied.
pub(crate) fn open_in_editor_button(
    id: impl Into<SharedString>,
    resource: Option<ResourceRef>,
    state: Entity<WorkbenchState>,
) -> Button {
    let id = id.into();
    let dbg = id.to_string();
    ghost_icon_button(id, IconName::FileText, "Open in Editor")
        .debug_selector(move || dbg.clone())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let res = resource.clone();
            state.update(cx, |s, cx| match res {
                Some(r) => {
                    let chat = s.active_chat_id.clone();
                    let turn = s.active_right_pane_pinned_turn().map(str::to_owned);
                    s.enter_editor_review_for_file_in_chat(chat, turn, r, cx);
                }
                None => s.set_window_mode(WorkbenchWindowMode::Editor, cx),
            });
        })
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
    let selector = id.clone();
    let icon = Icon::new(IconName::FileText).text_color(palette.text_secondary);
    let (state, chat_id) = (state.clone(), chat_id.map(str::to_owned));
    let button = ghost_icon_button(id, icon, "Open in Editor")
        .small()
        .debug_selector(move || selector.clone())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            state.update(cx, |s, cx| s.open_chat_in_editor(chat_id.as_deref(), cx));
        });
    Some(button)
}

/// Opens a per-file Diff tab in Editor review mode scoped to `(chat_id, turn_id, resource)`.
pub(crate) fn open_review_in_editor_button_for_turn(
    id: impl Into<SharedString>,
    resource: ResourceRef,
    chat_id: Option<String>,
    turn_id: String,
    state: Entity<WorkbenchState>,
) -> Button {
    let id = id.into();
    let dbg = id.to_string();
    ghost_icon_button(id, IconName::FileText, "Open diff in Editor")
        .debug_selector(move || dbg.clone())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let (res, cid, tid) = (resource.clone(), chat_id.clone(), turn_id.clone());
            state.update(cx, |s, cx| {
                s.enter_editor_review_for_file_in_chat(cid, Some(tid), res, cx);
            });
        })
}

/// Reusable calm Linear dark error card (`surface_elevated` + `danger.opacity(0.28)` hairline).
pub(crate) fn render_calm_error_card(
    title: &str,
    detail: Option<&str>,
    palette: &SagePalette,
) -> AnyElement {
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px(px(12.0))
        .py(px(10.0))
        .gap(px(4.0))
        .rounded(px(10.0))
        .bg(palette.surface_elevated)
        .border_1()
        .border_color(palette.danger.opacity(0.28))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap(px(9.0))
                .child(
                    div().pt(px(2.0)).flex_shrink_0().child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(14.0))
                            .text_color(palette.danger.opacity(0.85)),
                    ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.0))
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .child(title.to_owned()),
                        )
                        .when_some(detail, |col, text| {
                            col.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .line_height(px(17.0))
                                    .text_color(palette.text_secondary)
                                    .child(text.to_owned()),
                            )
                        }),
                ),
        )
        .into_any_element()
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
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(13.0))
                        .text_color(icon_color)
                        .flex_shrink_0(),
                )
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

pub(super) fn render_banner_action_button(
    id: String,
    icon: AnyElement,
    label: &'static str,
    style: BannerActionStyle,
    palette: &SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fg, hover_fg, hover_bg, weight, is_pill) = match style {
        BannerActionStyle::Pill => (
            palette.text_primary,
            palette.text_primary,
            palette.fill_active,
            FontWeight::MEDIUM,
            true,
        ),
        BannerActionStyle::GhostPrimary => (
            palette.text_secondary,
            palette.text_primary,
            palette.row_hover,
            FontWeight::MEDIUM,
            false,
        ),
        BannerActionStyle::GhostMuted => (
            palette.text_muted,
            palette.text_secondary,
            palette.row_hover,
            FontWeight::NORMAL,
            false,
        ),
    };
    h_flex()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id)
        .h(px(24.0))
        .px(px(if is_pill { 8.0 } else { 6.5 }))
        .gap(px(4.0))
        .items_center()
        .rounded(px(6.0))
        .when(is_pill, |b| {
            b.bg(palette.fill_soft)
                .border_1()
                .border_color(palette.hairline_strong)
        })
        .cursor_pointer()
        .text_color(fg)
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
        .on_click(on_click)
        .child(icon)
        .child(div().text_size(px(11.5)).font_weight(weight).child(label))
        .into_any_element()
}
