//! Per-root Source Control header, drawers, and root section layout.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::RootRepositoryStatus;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorValue;

use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::git_rules::{
    ExclusiveSequence, exclusive_sequence, partition_root_changes, root_display_labels,
};
use super::rail::{EditorRail, active_tab_resource};
use super::rail_git::GitRailState;
use super::rail_git_chrome::{
    render_discard_all_confirm, render_scm_filter_bar, render_scm_header,
    render_truncated_cap_strip,
};
use super::rail_git_menus::{render_branch_drawer, render_more_drawer};
use super::rail_git_rows::ChangeGroupKind;
use super::rail_git_sections::{render_commit_and_transport, render_group};
use super::rail_git_tree::{
    ScmViewMode, filter_change_refs, format_scm_header_title, is_root_truncated,
    resolve_scm_view_mode, truncated_group_flags,
};
use crate::ui::ghost_icon_button;

impl GitRailState {
    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        render_git_rail(self, rail, palette, cx)
    }
}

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
    let project_truncated = st.repositories.truncated;
    let multi_root = roots.len() > 1;
    let all_changes: Vec<&sage_domain::repository::FileChange> =
        roots.iter().flat_map(|r| r.changes.iter()).collect();
    let view_mode = resolve_scm_view_mode(
        git.view_mode_override
            .or(match st.editor_settings.get("scm.defaultViewMode") {
                Some(EditorValue::Text("tree")) => Some(ScmViewMode::Tree),
                Some(EditorValue::Text("list")) => Some(ScmViewMode::Flat),
                _ => None,
            }),
        &all_changes,
    );
    let filter_query = git.filter_input.read(cx).value().trim().to_owned();
    let header_title = format_scm_header_title(&roots, project_truncated, MAX_GIT_CHANGES);
    let header = render_scm_header(header_title, view_mode, palette, cx);
    let filter_bar = (!roots.is_empty()).then(|| render_scm_filter_bar(git, palette));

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
                view_mode,
                &filter_query,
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
        .when_some(filter_bar, |v, bar| v.child(bar))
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
    view_mode: ScmViewMode,
    filter_query: &str,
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
                        .on_click(cx.listener(move |this, _, win, cx| {
                            this.git.toggle_branch_picker(rid_br.clone(), win, cx);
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
                        ghost_icon_button(
                            ("scm-stage-all-hdr", root_idx),
                            IconName::Plus,
                            "Stage All Changes",
                        )
                        .disabled(git.busy || root.truncated)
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
                    ghost_icon_button(
                        ("scm-more", root_idx),
                        IconName::Ellipsis,
                        "More Git Actions (Pull, Fetch, Push, Discard All, Commits)",
                    )
                    .on_click(cx.listener(move |this, _, win, cx| {
                        this.git.toggle_more_menu(rid_more.clone(), win, cx);
                    })),
                ),
        );

    let mut header_host = div().relative().w_full().child(root_header);
    if branch_open {
        header_host = header_host.child(render_branch_drawer(git, root_idx, root, p, cx));
    }
    if more_open {
        header_host = header_host.child(render_more_drawer(git, root_idx, root, p, cx));
    }

    let mut sec = v_flex()
        .w_full()
        .border_b_1()
        .border_color(p.hairline)
        .child(header_host);

    sec = sec.child(render_commit_and_transport(git, root_idx, root, seq, p, cx));

    if git.confirm_discard_all_root.as_deref() == Some(rid.as_str()) {
        sec = sec.child(render_discard_all_confirm(
            git,
            root_idx,
            rid.clone(),
            p,
            cx,
        ));
    }

    let root_truncated = is_root_truncated(root);
    let trunc_flags = truncated_group_flags(
        root_truncated,
        part.conflicts.len(),
        part.staged.len(),
        part.unstaged_tracked.len(),
        part.untracked.len(),
    );
    let filter_active = !filter_query.is_empty();
    let f_conflicts = filter_change_refs(&part.conflicts, filter_query);
    let f_staged = filter_change_refs(&part.staged, filter_query);
    let f_unstaged = filter_change_refs(&part.unstaged_tracked, filter_query);
    let f_untracked = filter_change_refs(&part.untracked, filter_query);

    if root_truncated {
        sec = sec.child(render_truncated_cap_strip(p));
    }

    let conflict_title = seq.map_or("Conflicts", ExclusiveSequence::conflict_group_title);
    let groups = [
        (
            "conflicts",
            conflict_title,
            ChangeGroupKind::Conflicts,
            &f_conflicts,
            part.conflicts.len(),
            trunc_flags.0,
        ),
        (
            "staged",
            "Staged Changes",
            ChangeGroupKind::Staged,
            &f_staged,
            part.staged.len(),
            trunc_flags.1,
        ),
        (
            "unstaged",
            "Changes",
            ChangeGroupKind::UnstagedTracked,
            &f_unstaged,
            part.unstaged_tracked.len(),
            trunc_flags.2,
        ),
        (
            "untracked",
            "Untracked",
            ChangeGroupKind::Untracked,
            &f_untracked,
            part.untracked.len(),
            trunc_flags.3,
        ),
    ];
    let mut any_visible = false;
    for (gkey, title, kind, entries, total_count, truncated) in groups {
        if entries.is_empty() {
            continue;
        }
        any_visible = true;
        sec = sec.child(render_group(
            git,
            root_idx,
            &rid,
            gkey,
            title,
            kind,
            entries,
            total_count,
            truncated,
            view_mode,
            filter_active,
            active_res,
            p,
            cx,
        ));
    }
    if filter_active && !root.changes.is_empty() && !any_visible {
        sec = sec.child(
            div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(p.text_muted)
                .child(format!("No changed files match \"{filter_query}\".")),
        );
    } else if root.changes.is_empty() && seq.is_none() {
        sec = sec.child(
            div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(p.text_muted)
                .child("Working tree clean."),
        );
    }
    sec.into_any_element()
}
