//! Source Control top chrome: header with Tree/Flat toggle, pinned filter input, summary strip, and cap banner.

use gpui::{AnyElement, Context, FontWeight, MouseButton, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;

use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::git_rules::PartitionedChanges;
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_tree::{ScmViewMode, format_group_count, truncated_cap_banner_text};

pub(super) fn render_scm_header(
    header_title: String,
    view_mode: ScmViewMode,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let mode_tip = if view_mode == ScmViewMode::Tree {
        "Switch to Flat List"
    } else {
        "Switch to Folder Tree"
    };

    h_flex()
        .h(px(44.0))
        .px_3()
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .truncate()
                .child(header_title),
        )
        .child(
            h_flex()
                .gap(px(2.0))
                .flex_shrink_0()
                .child(
                    h_flex()
                        .id("rail-git-view-mode")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .when(view_mode == ScmViewMode::Tree, |d| {
                            d.bg(palette.row_selected)
                        })
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .tooltip(move |window, cx| Tooltip::new(mode_tip).build(window, cx))
                        .child(
                            Icon::new(if view_mode == ScmViewMode::Tree {
                                AssetIcon::ListTree
                            } else {
                                AssetIcon::Layers
                            })
                            .size(px(14.0))
                            .text_color(
                                if view_mode == ScmViewMode::Tree {
                                    palette.text_primary
                                } else {
                                    palette.text_muted
                                },
                            ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.toggle_view_mode(view_mode, cx);
                        })),
                )
                .child(
                    h_flex()
                        .id("rail-git-refresh")
                        .size(px(26.0))
                        .rounded(px(6.0))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .tooltip(|window, cx| Tooltip::new("Refresh Git status").build(window, cx))
                        .child(
                            Icon::new(AssetIcon::RefreshCw)
                                .size(px(14.0))
                                .text_color(palette.text_muted),
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.git.refresh_status(&this.state, cx)),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_scm_filter_bar(git: &GitRailState, palette: SagePalette) -> AnyElement {
    div()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .h(px(34.0))
                .px(px(10.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(
                    Icon::new(IconName::Search)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(palette.text_muted),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&git.filter_input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .text_size(px(13.0))
                            .p_0(),
                    ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_truncated_cap_strip(p: SagePalette) -> AnyElement {
    h_flex()
        .mx_2()
        .mb_1p5()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_center()
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(
            Icon::new(IconName::Info)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(p.warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child(truncated_cap_banner_text(MAX_GIT_CHANGES)),
        )
        .into_any_element()
}

#[expect(clippy::too_many_arguments, reason = "SCM summary strip renderer")]
pub(super) fn render_summary_strip(
    git: &GitRailState,
    root_idx: usize,
    root_id: &str,
    part: &PartitionedChanges<'_>,
    trunc_flags: (bool, bool, bool, bool),
    root_truncated: bool,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let (t_conf, t_staged, t_unstaged, t_untracked) = trunc_flags;
    let stage_res: Vec<ResourceRef> = part
        .unstaged_tracked
        .iter()
        .chain(part.untracked.iter())
        .map(|c| c.resource.clone())
        .collect();
    let unstage_res: Vec<ResourceRef> = part.staged.iter().map(|c| c.resource.clone()).collect();
    let rid_stage = root_id.to_owned();
    let rid_unstage = root_id.to_owned();

    let pill = |label: String, color: gpui::Hsla| {
        div()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .child(label)
    };

    let mut counts = h_flex().flex_1().min_w_0().flex_wrap().gap(px(4.0));
    if !part.conflicts.is_empty() {
        let n = format_group_count(part.conflicts.len(), part.conflicts.len(), t_conf, false);
        counts = counts.child(pill(format!("Conflicts {n}"), p.danger));
    }
    if !part.staged.is_empty() {
        let n = format_group_count(part.staged.len(), part.staged.len(), t_staged, false);
        counts = counts.child(pill(format!("Staged {n}"), p.success));
    }
    if !part.unstaged_tracked.is_empty() {
        let n = format_group_count(
            part.unstaged_tracked.len(),
            part.unstaged_tracked.len(),
            t_unstaged,
            false,
        );
        counts = counts.child(pill(format!("Modified {n}"), p.warning));
    }
    if !part.untracked.is_empty() {
        let n = format_group_count(
            part.untracked.len(),
            part.untracked.len(),
            t_untracked,
            false,
        );
        counts = counts.child(pill(format!("Untracked {n}"), p.text_secondary));
    }

    let mut actions = h_flex().gap(px(2.0)).flex_shrink_0();
    if !stage_res.is_empty() {
        let tip = if root_truncated {
            "Stage loaded changes"
        } else {
            "Stage all changes"
        };
        actions = actions.child(
            Button::new(("scm-sum-stage", root_idx))
                .xsmall()
                .ghost()
                .compact()
                .disabled(git.busy)
                .icon(IconName::Plus)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.git_batch_mutate(
                        &this.state,
                        rid_stage.clone(),
                        stage_res.clone(),
                        GitFileMutationAction::Stage,
                        cx,
                    );
                })),
        );
    }
    if !unstage_res.is_empty() {
        actions = actions.child(
            Button::new(("scm-sum-unstage", root_idx))
                .xsmall()
                .ghost()
                .compact()
                .disabled(git.busy)
                .icon(IconName::Minus)
                .tooltip("Unstage all changes")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.git_batch_mutate(
                        &this.state,
                        rid_unstage.clone(),
                        unstage_res.clone(),
                        GitFileMutationAction::Unstage,
                        cx,
                    );
                })),
        );
    }

    h_flex()
        .px_2()
        .pb_1p5()
        .gap_1()
        .items_center()
        .justify_between()
        .child(counts)
        .child(actions)
        .into_any_element()
}

pub(super) fn render_discard_all_confirm(
    git: &GitRailState,
    root_idx: usize,
    rid: String,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    v_flex()
        .mx_2()
        .mb_1p5()
        .p_2()
        .gap_1()
        .rounded(px(6.0))
        .bg(p.danger_surface)
        .border_1()
        .border_color(p.danger)
        .child(
            div()
                .text_xs()
                .text_color(p.text_primary)
                .child("Discard all tracked unstaged changes? Staged & untracked files stay."),
        )
        .child(
            h_flex()
                .gap_1()
                .child(
                    Button::new(("scm-disc-all-ok", root_idx))
                        .xsmall()
                        .danger()
                        .disabled(git.busy)
                        .label("Discard All")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git
                                .discard_all_safe_in_root(&this.state, rid.clone(), cx);
                        })),
                )
                .child(
                    Button::new(("scm-disc-all-no", root_idx))
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.confirm_discard_all_root = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}
