//! Floating `Overview` dialog (`C13`, `Ctrl+Alt+O`, `App.dc.html` lines 51–76).
//!
//! Displays active chat progress plan steps, workspace tools, session metadata
//! & tool counts, changed files, subagents, and background tasks in a `360px`
//! `#262624` popover surface.

use gpui::{
    App, ClickEvent, Entity, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_acp_store::{ItemContent, PlanEntryState, ToolPresentation};

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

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
        for turn in chat.page.turns.as_slice() {
            for item in turn.items.as_slice() {
                match &item.content {
                    ItemContent::Plan { entries } => {
                        plan_steps = entries.as_slice().to_vec();
                    }
                    ItemContent::ToolCall { presentation, .. } => match presentation {
                        ToolPresentation::Read { .. } | ToolPresentation::Search { .. } => {
                            reads += 1;
                        }
                        ToolPresentation::Edit { .. }
                        | ToolPresentation::Delete { .. }
                        | ToolPresentation::Move { .. } => {
                            edits += 1;
                        }
                        ToolPresentation::Execute { .. } => {
                            shells += 1;
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
        }
    }

    let harness_name = snap
        .selected_harness_id
        .as_deref()
        .and_then(|id| snap.harnesses.iter().find(|h| h.id == id))
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "None".to_owned());
    let model_label = format!(
        "{} · {}",
        snap.selected_model_id.as_deref().unwrap_or("Default"),
        snap.effective_access_label()
    );
    let workspace_label = snap
        .active_project
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "No workspace".to_owned());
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

    let open_changes_state = state.clone();
    let open_files_state = state.clone();
    let open_term_state = state.clone();

    v_flex()
        .w(px(360.0))
        .max_h(px(740.0))
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .h(px(44.0))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px_3p5()
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    div()
                        .text_sm()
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
                .px_3p5()
                .py_3()
                .gap_3p5()
                .child(render_progress_section(&plan_steps, palette))
                .child(render_workspace_tools_section(
                    changed_count,
                    open_changes_state,
                    open_files_state,
                    open_term_state,
                    palette,
                ))
                .child(render_session_section(
                    &harness_name,
                    &model_label,
                    &workspace_label,
                    reads,
                    edits,
                    shells,
                    palette,
                ))
                .child(render_changed_files_section(state, &changed_files, palette)),
        )
}

fn section_label(text: &'static str, palette: SagePalette) -> impl IntoElement {
    div()
        .text_xs()
        .font_semibold()
        .text_color(palette.text_muted)
        .child(text)
}

fn render_progress_section(
    steps: &[sage_acp_store::PlanEntry],
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(section_label("Progress", palette))
        .when(steps.is_empty(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child("No active plan steps for this turn."),
            )
        })
        .children(steps.iter().map(|step| {
            let (icon, color, tag) = match step.state {
                PlanEntryState::Completed => (IconName::CircleCheck, palette.success, "Completed"),
                PlanEntryState::InProgress => {
                    (IconName::LoaderCircle, palette.accent, "In progress")
                }
                PlanEntryState::Failed => (IconName::CircleX, palette.danger, "Failed"),
                PlanEntryState::Pending => (IconName::Square, palette.text_muted, "Pending"),
                PlanEntryState::Skipped => (IconName::Square, palette.text_muted, "Skipped"),
            };
            h_flex()
                .h(px(26.0))
                .items_center()
                .gap_2()
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_body)
                        .truncate()
                        .child(step.label.as_str().to_owned()),
                )
                .child(div().text_xs().text_color(palette.text_muted).child(tag))
        }))
}

fn render_workspace_tools_section(
    changed_count: usize,
    changes_state: Entity<WorkbenchState>,
    files_state: Entity<WorkbenchState>,
    term_state: Entity<WorkbenchState>,
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(section_label("Workspace tools", palette))
        .child(tool_action_row(
            "ov-tool-changes",
            IconName::FileText,
            "Changes",
            format!("{changed_count} files"),
            palette,
            move |_, _, cx| {
                changes_state.update(cx, |s, cx| {
                    s.overlay = None;
                    s.right_pane_lens = RightPaneLens::Changes;
                    s.set_right_pane(true, s.right_pane_expanded, cx);
                    cx.notify();
                });
            },
        ))
        .child(tool_action_row(
            "ov-tool-files",
            IconName::File,
            "Files & preview",
            "Open".to_owned(),
            palette,
            move |_, _, cx| {
                files_state.update(cx, |s, cx| {
                    s.overlay = None;
                    s.right_pane_lens = RightPaneLens::NewTab;
                    s.set_right_pane(true, s.right_pane_expanded, cx);
                    cx.notify();
                });
            },
        ))
        .child(tool_action_row(
            "ov-tool-terminal",
            IconName::SquareTerminal,
            "Terminal",
            "Ctrl+`".to_owned(),
            palette,
            move |_, _, cx| {
                term_state.update(cx, |s, cx| {
                    s.overlay = None;
                    s.terminal_open = !s.terminal_open;
                    cx.notify();
                });
            },
        ))
}

fn tool_action_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    tail: String,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(30.0))
        .items_center()
        .gap_2()
        .px_2()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(on_click)
        .child(Icon::new(icon).xsmall().text_color(palette.text_muted))
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(palette.text_body)
                .child(label),
        )
        .child(div().text_xs().text_color(palette.text_muted).child(tail))
}

fn render_session_section(
    harness: &str,
    model: &str,
    workspace: &str,
    reads: usize,
    edits: usize,
    shells: usize,
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(section_label("Session", palette))
        .child(meta_row("Harness", harness, palette))
        .child(meta_row("Model", model, palette))
        .child(meta_row("Workspace", workspace, palette))
        .child(
            h_flex()
                .gap_1p5()
                .pt_1()
                .child(stat_pill(format!("Read {reads}"), palette))
                .child(stat_pill(format!("Edit {edits}"), palette))
                .child(stat_pill(format!("Shell {shells}"), palette)),
        )
}

fn meta_row(label: &'static str, value: &str, palette: SagePalette) -> impl IntoElement {
    h_flex()
        .gap_2()
        .text_xs()
        .child(
            div()
                .w(px(82.0))
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(palette.text_body)
                .truncate()
                .child(value.to_owned()),
        )
}

fn stat_pill(label: String, palette: SagePalette) -> impl IntoElement {
    div()
        .px_2()
        .py(px(2.0))
        .rounded_full()
        .bg(palette.fill_soft)
        .text_xs()
        .text_color(palette.text_secondary)
        .child(label)
}

fn render_changed_files_section(
    state: &Entity<WorkbenchState>,
    files: &[sage_domain::repository::FileChange],
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(section_label("Changed files", palette))
        .when(files.is_empty(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child("No changed files in this turn."),
            )
        })
        .children(files.iter().take(12).enumerate().map(|(ix, change)| {
            let res = change.resource.clone();
            let click_state = state.clone();
            h_flex()
                .id(("ov-file", ix))
                .h(px(26.0))
                .items_center()
                .gap_2()
                .px_1p5()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(move |_, _, cx| {
                    let r = res.clone();
                    click_state.update(cx, |s, cx| {
                        s.overlay = None;
                        s.enter_editor_review_for_file(r, cx);
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(MONO_FONT_FAMILY)
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .truncate()
                        .child(change.resource.relative_path.clone()),
                )
        }))
}
