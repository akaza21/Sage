//! Shared Agent Mode & Workbench calm widgets: flat tool rows with muted non-alarming errors,
//! calm Linear dark error cards, and calm semantic header strips.

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement as _, Styled, Window, div, prelude::*,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::lifecycle::ToolState;
use sage_acp_store::ToolPresentation;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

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

/// Target mode for the single shared "Open in Editor" action (`R1`/`U6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpenInEditorMode {
    /// Opens a plain File tab in Editor mode with a Back-to-chat origin.
    File,
    /// Enters the Editor review session (Diff tab + review bar/popover) from a Diff/Changes context.
    Review,
}

/// Single shared "Open in Editor" icon button used across Changes, Diff view, and File Edit rows (`R1`/`U6`).
pub(crate) fn open_in_editor_button(
    id: impl Into<SharedString>,
    resource: Option<ResourceRef>,
    mode: OpenInEditorMode,
    state: Entity<WorkbenchState>,
) -> Button {
    let id = id.into();
    let dbg = id.to_string();
    Button::new(id)
        .debug_selector(move || dbg.clone())
        .icon(IconName::FileText)
        .ghost()
        .xsmall()
        .compact()
        .tooltip("Open in Editor")
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            let res = resource.clone();
            state.update(cx, |s, cx| match (res, mode) {
                (Some(r), OpenInEditorMode::Review) => s.enter_editor_review_for_file(r, cx),
                (Some(r), OpenInEditorMode::File) => s.open_file_in_editor(r, cx),
                (None, _) => s.set_window_mode(WorkbenchWindowMode::Editor, cx),
            });
        })
}

/// Renders a quiet flat tool call row with a 6px status dot and muted grey error styling.
pub(crate) fn render_tool_row(
    p: &ToolPresentation,
    state: Option<ToolState>,
    palette: &SagePalette,
) -> impl IntoElement {
    let (kind, label) = match p {
        ToolPresentation::Read { label, .. } => ("Read", label.as_str()),
        ToolPresentation::Edit { label, .. } => ("Edit", label.as_str()),
        ToolPresentation::Create { label, .. } => ("Create", label.as_str()),
        ToolPresentation::Delete { label, .. } => ("Delete", label.as_str()),
        ToolPresentation::Move { label, .. } => ("Move", label.as_str()),
        ToolPresentation::List { label, .. } => ("List", label.as_str()),
        ToolPresentation::Search { label, .. } => ("Search", label.as_str()),
        ToolPresentation::Execute { label, .. } => ("Run", label.as_str()),
        ToolPresentation::Fetch { label, .. } => ("Fetch", label.as_str()),
        ToolPresentation::WebSearch { label, .. } => ("Web", label.as_str()),
        ToolPresentation::ImageView { label, .. } => ("Image", label.as_str()),
        ToolPresentation::Think { label, .. } => ("Think", label.as_str()),
        ToolPresentation::SwitchMode { label, .. } => ("Mode", label.as_str()),
        ToolPresentation::Mcp { label, .. } => ("MCP", label.as_str()),
        ToolPresentation::Subagent { label, .. } => ("Agent", label.as_str()),
        ToolPresentation::Other { label, .. } => ("Tool", label.as_str()),
    };
    let (dot_color, badge) = match state {
        Some(ToolState::Completed) => (palette.success, ""),
        Some(ToolState::Failed) => (palette.text_muted, "failed"),
        Some(ToolState::InProgress | ToolState::Pending) => (palette.accent, "running"),
        Some(ToolState::WaitingForApproval) => (palette.warning, "approval"),
        Some(ToolState::Declined | ToolState::Cancelled) => (palette.text_dim, "stopped"),
        None => (palette.text_dim, ""),
    };
    let one_line = label.lines().next().unwrap_or(label).trim().to_owned();
    h_flex()
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(7.0))
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .size(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(dot_color),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(kind),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(palette.text_secondary)
                .child(one_line),
        )
        .when(!badge.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(badge),
            )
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

/// Calm single-line editor/workbench banner strip (`surface_elevated` + soft semantic hairline).
pub(crate) fn render_calm_banner_strip(
    message: String,
    border_color: Hsla,
    icon_color: Hsla,
    actions: AnyElement,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .px_3()
        .py_1p5()
        .justify_between()
        .gap_2()
        .bg(palette.surface_elevated)
        .border_b_1()
        .border_color(border_color)
        .child(
            h_flex()
                .flex_1()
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
        .id(SharedString::from(id))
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
