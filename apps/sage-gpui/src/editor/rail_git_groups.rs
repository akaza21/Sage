//! Per-root Source Control header, drawers, and root section layout.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::RootRepositoryStatus;
use sage_domain::resource::ResourceRef;

use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::git_rules::{
    ExclusiveSequence, exclusive_sequence, partition_root_changes, root_display_labels,
};
use super::rail::{EditorRail, active_tab_resource, section_header};
use super::rail_git::GitRailState;
use super::rail_git_menus::{render_branch_drawer, render_more_drawer};
use super::rail_git_rows::ChangeGroupKind;
use super::rail_git_sections::{render_commit_and_transport, render_group};

pub(super) fn render_git_rail(
    git: &GitRailState,
    rail: &EditorRail,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let st = rail.state.read(cx);
    let active_res = active_tab_resource(st);
    let labels = st
        .active_project
        .as_ref()
        .map(|p| root_display_labels(&p.roots))
        .unwrap_or_default();
    let roots = st.repositories.roots.clone();
    let total_changes: usize = roots.iter().map(|r| r.changes.len()).sum();
    let multi_root = roots.len() > 1;
    let header = section_header(
        &format!("SOURCE CONTROL ({})", total_changes.min(MAX_GIT_CHANGES)),
        "rail-git-refresh",
        "Refresh Git status",
        palette,
        cx.listener(|this, _, _, cx| this.git.refresh_status(&this.state, cx)),
    );

    let mut body = v_flex().flex_1().min_h_0().pb_2().gap_2();
    if roots.is_empty() {
        body = body.child(
            div()
                .p_3()
                .text_xs()
                .text_color(palette.text_muted)
                .child("No Git repository detected in the active project."),
        );
    } else {
        for (root_idx, root) in roots.iter().enumerate() {
            let label = labels
                .get(&root.root_id)
                .cloned()
                .unwrap_or_else(|| root.root_id.clone());
            body = body.child(render_root_section(
                git,
                root_idx,
                root,
                &label,
                multi_root,
                active_res.as_ref(),
                palette,
                cx,
            ));
        }
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .child(header)
        .child(body.overflow_y_scrollbar().id("rail-git-scroll"))
        .into_any_element()
}

#[expect(clippy::too_many_arguments, reason = "Root section UI renderer")]
fn render_root_section(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    root_label: &str,
    show_root_name: bool,
    active_res: Option<&ResourceRef>,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    if root.state != "repository" {
        let msg = root
            .message
            .clone()
            .unwrap_or_else(|| "Folder is not a Git repository.".into());
        return v_flex()
            .px_2p5()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(p.hairline)
            .when(show_root_name, |d| {
                d.child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(root_label.to_owned()),
                )
            })
            .child(div().text_xs().text_color(p.text_muted).child(msg))
            .into_any_element();
    }

    let part = partition_root_changes(&root.changes);
    let seq = exclusive_sequence(root);
    let branch_label = root.branch.as_deref().unwrap_or("detached");
    let ab = match (root.ahead, root.behind) {
        (0, 0) => String::new(),
        (a, 0) => format!(" ↑{a}"),
        (0, b) => format!(" ↓{b}"),
        (a, b) => format!(" ↑{a} ↓{b}"),
    };
    let branch_open = git.branch_picker_root.as_deref() == Some(rid.as_str());
    let more_open = git.more_menu_root.as_deref() == Some(rid.as_str());
    let stage_all_res: Vec<ResourceRef> = part
        .unstaged_tracked
        .iter()
        .chain(part.untracked.iter())
        .map(|c| c.resource.clone())
        .collect();

    let rid_br = rid.clone();
    let rid_stage = rid.clone();
    let rid_more = rid.clone();
    let root_header = h_flex()
        .px_2()
        .py_1()
        .gap_1()
        .items_center()
        .justify_between()
        .bg(p.subcard)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .items_center()
                .when(show_root_name, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .truncate()
                            .child(root_label.to_owned()),
                    )
                })
                .child(
                    h_flex()
                        .id(("scm-branch-chip", root_idx))
                        .px_1p5()
                        .h(px(22.0))
                        .gap_1()
                        .items_center()
                        .rounded(px(5.0))
                        .bg(if branch_open {
                            p.fill_soft
                        } else {
                            p.row_hover
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.toggle_branch_picker(rid_br.clone(), cx);
                        }))
                        .child(
                            Icon::new(AssetIcon::GitBranch)
                                .size(px(11.0))
                                .text_color(p.accent_text),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_primary)
                                .truncate()
                                .child(format!("{branch_label}{ab}")),
                        ),
                ),
        )
        .child(
            h_flex()
                .gap_0p5()
                .flex_shrink_0()
                .when(!stage_all_res.is_empty(), |row| {
                    let res = stage_all_res.clone();
                    row.child(
                        Button::new(("scm-stage-all-hdr", root_idx))
                            .xsmall()
                            .ghost()
                            .compact()
                            .disabled(git.busy || root.truncated)
                            .icon(IconName::Plus)
                            .tooltip("Stage All Changes")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.git_batch_mutate(
                                    &this.state,
                                    rid_stage.clone(),
                                    res.clone(),
                                    GitFileMutationAction::Stage,
                                    cx,
                                );
                            })),
                    )
                })
                .child(
                    Button::new(("scm-more", root_idx))
                        .xsmall()
                        .ghost()
                        .compact()
                        .icon(IconName::Ellipsis)
                        .tooltip("More Git Actions (Pull, Fetch, Push, Discard All, Commits)")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.toggle_more_menu(rid_more.clone(), cx);
                        })),
                ),
        );

    let mut sec = v_flex()
        .w_full()
        .border_b_1()
        .border_color(p.hairline)
        .child(root_header);

    if branch_open {
        sec = sec.child(render_branch_drawer(git, root_idx, root, p, cx));
    }
    if more_open {
        sec = sec.child(render_more_drawer(git, root_idx, root, p, cx));
    }

    sec = sec.child(render_commit_and_transport(git, root_idx, root, seq, p, cx));

    if git.confirm_discard_all_root.as_deref() == Some(rid.as_str()) {
        let rid_c = rid.clone();
        sec =
            sec.child(
                v_flex()
                    .mx_2()
                    .mb_1p5()
                    .p_2()
                    .gap_1()
                    .rounded(px(6.0))
                    .bg(p.danger_surface)
                    .border_1()
                    .border_color(p.danger)
                    .child(div().text_xs().text_color(p.text_primary).child(
                        "Discard all tracked unstaged changes? Staged & untracked files stay.",
                    ))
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
                                        this.git.discard_all_safe_in_root(
                                            &this.state,
                                            rid_c.clone(),
                                            cx,
                                        );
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
                    ),
            );
    }

    if !part.conflicts.is_empty() {
        let title = seq.map_or("Conflicts", ExclusiveSequence::conflict_group_title);
        sec = sec.child(render_group(
            git,
            root_idx,
            &rid,
            "conflicts",
            title,
            ChangeGroupKind::Conflicts,
            &part.conflicts,
            active_res,
            p,
            cx,
        ));
    }
    if !part.staged.is_empty() {
        sec = sec.child(render_group(
            git,
            root_idx,
            &rid,
            "staged",
            "Staged Changes",
            ChangeGroupKind::Staged,
            &part.staged,
            active_res,
            p,
            cx,
        ));
    }
    if !part.unstaged_tracked.is_empty() {
        sec = sec.child(render_group(
            git,
            root_idx,
            &rid,
            "unstaged",
            "Changes",
            ChangeGroupKind::UnstagedTracked,
            &part.unstaged_tracked,
            active_res,
            p,
            cx,
        ));
    }
    if !part.untracked.is_empty() {
        sec = sec.child(render_group(
            git,
            root_idx,
            &rid,
            "untracked",
            "Untracked",
            ChangeGroupKind::Untracked,
            &part.untracked,
            active_res,
            p,
            cx,
        ));
    }
    if root.changes.is_empty() && seq.is_none() {
        sec = sec.child(
            div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(p.text_muted)
                .child("Working tree clean."),
        );
    }
    if root.truncated || root.changes_overflowed {
        sec = sec.child(
            div()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(p.warning)
                .child(format!("Showing first {MAX_GIT_CHANGES} Git changes.")),
        );
    }
    sec.into_any_element()
}
