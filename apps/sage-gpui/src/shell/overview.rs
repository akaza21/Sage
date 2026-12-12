//! Right-side docked `310px` Overview drawer (`Ctrl+Alt+O`).
//!
//! Displays only non-empty chat sections (plan progress, changed files), workspace
//! tool shortcuts, and session metadata with harness brand icon & non-zero tool counts.

use gpui::{
    App, ClickEvent, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_store::{ItemContent, ToolPresentation};

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::overview_sections::{
    SessionSummary, render_changed_files, render_progress, render_session, render_workspace_tools,
};

pub(super) fn render_overview_dialog(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let active_chat = snap
        .active_chat_id
        .as_deref()
        .and_then(|id| snap.chat_pages.get(id));

    let mut plan_steps = Vec::new();
    let (mut reads, mut edits, mut shells) = (0usize, 0usize, 0usize);
    if let Some(chat) = active_chat {
        // `page.turns` is ordered newest-first; read Progress strictly from the latest turn.
        if let Some(latest) = chat.page.turns.as_slice().first() {
            for item in latest.items.as_slice() {
                if let ItemContent::Plan { entries } = &item.content {
                    plan_steps = entries.as_slice().to_vec();
                }
            }
        }
        for turn in chat.page.turns.as_slice() {
            for item in turn.items.as_slice() {
                if let ItemContent::ToolCall { presentation, .. } = &item.content {
                    match presentation {
                        ToolPresentation::Read { .. } | ToolPresentation::Search { .. } => {
                            reads += 1;
                        }
                        ToolPresentation::Edit { .. }
                        | ToolPresentation::Delete { .. }
                        | ToolPresentation::Move { .. } => edits += 1,
                        ToolPresentation::Execute { .. } => shells += 1,
                        _ => {}
                    }
                }
            }
        }
    }

    let selected = snap.selected_harness();
    let harness_brand = selected.and_then(|h| h.brand);
    let harness_name = selected
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "None".to_owned());
    let model_label = format!(
        "{} · {}",
        snap.selected_model_id.as_deref().unwrap_or("Default"),
        snap.effective_access_label()
    );
    let workspace_label = if snap.is_active_project_private() {
        "Local".to_owned()
    } else {
        snap.active_project
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "No workspace".to_owned())
    };
    let chat_files = match (
        snap.active_project.as_ref().map(|p| p.id.as_str()),
        active_chat,
    ) {
        (Some(pid), Some(chat)) => {
            crate::state::chat_edited_files(pid, chat, false, &snap.turn_changes)
        }
        _ => Vec::new(),
    };
    let changed_count = chat_files.len();
    let changed_files: Vec<_> = chat_files.into_iter().take(12).collect();

    v_flex()
        .size_full()
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .h(px(40.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px_3p5()
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_semibold()
                        .text_color(palette.text_primary)
                        .child("Overview"),
                )
                .child(
                    Button::new("overview-close-btn")
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Close)
                        .tooltip("Close overview (Ctrl+Alt+O)")
                        .on_click(on_close),
                ),
        )
        .child(
            v_flex()
                .id("overview-scroll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px_3()
                .py_3()
                .gap_3p5()
                .when(!plan_steps.is_empty(), |el| {
                    el.child(render_progress(&plan_steps, palette))
                })
                .child(render_workspace_tools(state, changed_count, palette))
                .child(render_session(
                    &SessionSummary {
                        brand: harness_brand,
                        harness: &harness_name,
                        model: &model_label,
                        workspace: &workspace_label,
                        reads,
                        edits,
                        shells,
                    },
                    palette,
                ))
                .when(!changed_files.is_empty(), |el| {
                    el.child(render_changed_files(
                        state,
                        &changed_files,
                        changed_count,
                        palette,
                    ))
                }),
        )
}
