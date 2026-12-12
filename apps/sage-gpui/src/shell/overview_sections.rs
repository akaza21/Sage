//! Section renderers for the docked `310px` Overview drawer.

use gpui::{
    App, ClickEvent, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_acp_store::{PlanEntry, PlanEntryState};
use sage_domain::harness::HarnessBrand;

use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, harness_brand_icon};

pub(super) struct SessionSummary<'a> {
    pub brand: Option<HarnessBrand>,
    pub harness: &'a str,
    pub model: &'a str,
    pub workspace: &'a str,
    pub reads: usize,
    pub edits: usize,
    pub shells: usize,
}

fn section_label(text: &'static str, palette: SagePalette) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .font_semibold()
        .text_color(palette.text_muted)
        .child(text)
}

pub(super) fn render_progress(steps: &[PlanEntry], palette: SagePalette) -> impl IntoElement {
    let done = steps
        .iter()
        .filter(|s| s.state == PlanEntryState::Completed)
        .count();
    v_flex()
        .gap_1p5()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(section_label("Progress", palette))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(format!("{done}/{}", steps.len())),
                ),
        )
        .children(steps.iter().map(|step| {
            let (icon, color) = match step.state {
                PlanEntryState::Completed => (IconName::CircleCheck, palette.success),
                PlanEntryState::InProgress => (IconName::LoaderCircle, palette.accent),
                PlanEntryState::Failed => (IconName::CircleX, palette.danger),
                PlanEntryState::Pending | PlanEntryState::Skipped => {
                    (IconName::Square, palette.text_muted)
                }
            };
            h_flex()
                .h(px(24.0))
                .items_center()
                .gap_2()
                .child(Icon::new(icon).size(px(13.0)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_body)
                        .truncate()
                        .child(step.label.as_str().to_owned()),
                )
        }))
}

pub(super) fn render_workspace_tools(
    state: &Entity<WorkbenchState>,
    changed_count: usize,
    palette: SagePalette,
) -> impl IntoElement {
    let changes_st = state.clone();
    let files_st = state.clone();
    let term_st = state.clone();
    let changes_tail = match changed_count {
        0 => "Open".to_owned(),
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    v_flex()
        .gap(px(2.0))
        .child(
            div()
                .pb(px(4.0))
                .child(section_label("Workspace tools", palette)),
        )
        .child(tool_row(
            "ov-tool-changes",
            IconName::Replace,
            "Changes",
            changes_tail,
            palette,
            move |_, _, cx| {
                changes_st.update(cx, |s, cx| {
                    s.overlay = None;
                    s.open_right_pane_lens(RightPaneLens::Changes, cx);
                });
            },
        ))
        .child(tool_row(
            "ov-tool-files",
            IconName::File,
            "Files & preview",
            "Open".to_owned(),
            palette,
            move |_, _, cx| {
                files_st.update(cx, |s, cx| {
                    s.overlay = None;
                    s.open_right_pane_lens(RightPaneLens::NewTab, cx);
                });
            },
        ))
        .child(tool_row(
            "ov-tool-terminal",
            IconName::SquareTerminal,
            "Terminal",
            "Ctrl+J".to_owned(),
            palette,
            move |_, _, cx| {
                term_st.update(cx, |s, cx| {
                    s.overlay = None;
                    s.terminal_open = !s.terminal_open;
                    cx.notify();
                });
            },
        ))
}

fn tool_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    tail: String,
    palette: SagePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(28.0))
        .items_center()
        .gap_2()
        .px_2()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(on_click)
        .child(
            Icon::new(icon)
                .size(px(14.0))
                .text_color(palette.text_muted),
        )
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(palette.text_body)
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(tail),
        )
}

pub(super) fn render_session(
    summary: &SessionSummary<'_>,
    palette: SagePalette,
) -> impl IntoElement {
    let chips: Vec<String> = [
        (summary.reads, "Read"),
        (summary.edits, "Edit"),
        (summary.shells, "Shell"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, lbl)| format!("{lbl} {n}"))
    .collect();

    v_flex()
        .gap_1p5()
        .child(section_label("Session", palette))
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .text_xs()
                .child(
                    div()
                        .w(px(74.0))
                        .text_color(palette.text_muted)
                        .child("Harness"),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(summary.brand, |el, brand| {
                            el.child(harness_brand_icon(
                                Some(brand),
                                13.0,
                                palette.text_secondary,
                            ))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(palette.text_body)
                                .truncate()
                                .child(summary.harness.to_owned()),
                        ),
                ),
        )
        .child(meta_row("Model", summary.model, palette))
        .child(meta_row("Workspace", summary.workspace, palette))
        .when(!chips.is_empty(), |el| {
            el.child(
                h_flex()
                    .gap_1p5()
                    .pt_1()
                    .flex_wrap()
                    .children(chips.into_iter().map(|lbl| {
                        div()
                            .px_2()
                            .py(px(2.0))
                            .rounded_full()
                            .bg(palette.fill_soft)
                            .text_size(px(11.0))
                            .text_color(palette.text_secondary)
                            .child(lbl)
                    })),
            )
        })
}

fn meta_row(label: &'static str, value: &str, palette: SagePalette) -> impl IntoElement {
    h_flex()
        .gap_2()
        .text_xs()
        .child(
            div()
                .w(px(74.0))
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

pub(super) fn render_changed_files(
    state: &Entity<WorkbenchState>,
    files: &[sage_domain::repository::FileChange],
    total_count: usize,
    palette: SagePalette,
) -> impl IntoElement {
    v_flex()
        .gap(px(2.0))
        .child(
            h_flex()
                .pb(px(4.0))
                .items_center()
                .justify_between()
                .child(section_label("Changed files", palette))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(total_count.to_string()),
                ),
        )
        .children(files.iter().take(12).enumerate().map(|(ix, change)| {
            let res = change.resource.clone();
            let click_state = state.clone();
            let adds = change.additions.unwrap_or(0);
            let dels = change.deletions.unwrap_or(0);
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
                .when(adds > 0 || dels > 0, |el| {
                    el.child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(4.0))
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(px(10.5))
                            .when(adds > 0, |s| {
                                s.child(div().text_color(palette.success).child(format!("+{adds}")))
                            })
                            .when(dels > 0, |s| {
                                s.child(div().text_color(palette.danger).child(format!("-{dels}")))
                            }),
                    )
                })
        }))
}
