//! Folder-grouped tree rows and folder-level stage/discard/trash confirmations.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use crate::theme::SagePalette;

use super::git_rules::is_safe_discard;
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_rows::{ChangeGroupKind, render_change_row};
use super::rail_git_tree::{ScmFolderGroup, build_folder_groups, effective_folder_collapsed};

#[expect(
    clippy::too_many_arguments,
    reason = "Folder-grouped SCM group body renderer"
)]
pub(super) fn render_tree_group_body(
    git: &GitRailState,
    root_idx: usize,
    root_id: &str,
    group_key: &'static str,
    kind: ChangeGroupKind,
    entries: &[&FileChange],
    filter_active: bool,
    active_res: Option<&ResourceRef>,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Vec<AnyElement> {
    let partition = build_folder_groups(entries);
    let mut rows = Vec::new();
    let mut file_idx = 0usize;

    for (folder_idx, folder) in partition.folders.iter().enumerate() {
        let override_state = git
            .folder_collapse_overrides
            .get(&(root_id.to_owned(), group_key, folder.dir.clone()))
            .copied();
        let collapsed =
            effective_folder_collapsed(folder.default_collapsed, override_state, filter_active);
        rows.push(render_folder_row(
            git, root_idx, root_id, group_key, folder_idx, folder, kind, collapsed, p, cx,
        ));
        if !collapsed {
            for ch in &folder.files {
                rows.push(render_change_row(
                    git, root_idx, group_key, file_idx, ch, kind, true, active_res, p, cx,
                ));
                file_idx += 1;
            }
        }
    }

    for ch in &partition.root_files {
        rows.push(render_change_row(
            git, root_idx, group_key, file_idx, ch, kind, false, active_res, p, cx,
        ));
        file_idx += 1;
    }

    rows
}

#[expect(
    clippy::too_many_arguments,
    reason = "Collapsible SCM folder row with batch actions"
)]
fn render_folder_row(
    git: &GitRailState,
    root_idx: usize,
    root_id: &str,
    group_key: &'static str,
    folder_idx: usize,
    folder: &ScmFolderGroup<'_>,
    kind: ChangeGroupKind,
    collapsed: bool,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let folder_key = format!("{root_id}:{group_key}:{}", folder.dir);
    let confirming = git.confirm_discard_folder.as_deref() == Some(folder_key.as_str());
    let id_prefix = format!("scm-dir-{root_idx}-{group_key}-{folder_idx}");
    let all_resources: Vec<ResourceRef> = folder.files.iter().map(|c| c.resource.clone()).collect();
    let safe_discard_resources: Vec<ResourceRef> = folder
        .files
        .iter()
        .filter(|c| is_safe_discard(c))
        .map(|c| c.resource.clone())
        .collect();

    let (rid_tog, dir_tog) = (root_id.to_owned(), folder.dir.clone());
    let label = h_flex()
        .id(SharedString::from(format!("{id_prefix}-toggle")))
        .flex_1()
        .min_w_0()
        .gap_1()
        .items_center()
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.git
                .toggle_folder(rid_tog.clone(), group_key, dir_tog.clone(), collapsed, cx);
        }))
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(11.0))
            .flex_shrink_0()
            .text_color(p.text_muted),
        )
        .child(
            Icon::new(if collapsed {
                IconName::Folder
            } else {
                IconName::FolderOpen
            })
            .size(px(13.0))
            .flex_shrink_0()
            .text_color(p.accent_text),
        )
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .truncate()
                .child(folder.display_label.clone()),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(p.text_muted)
                .flex_shrink_0()
                .child(format!("({})", folder.files.len())),
        );

    if confirming {
        let is_untracked = kind == ChangeGroupKind::Untracked;
        let rid_ok = root_id.to_owned();
        let target_res = if is_untracked {
            all_resources
        } else {
            safe_discard_resources
        };
        let prompt = if is_untracked {
            format!(
                "Move {} untracked files in {} to Trash?",
                target_res.len(),
                folder.display_label
            )
        } else {
            format!(
                "Discard {} changes in {}?",
                target_res.len(),
                folder.display_label
            )
        };
        return v_flex()
            .mx_1()
            .my_0p5()
            .px_2()
            .py_1p5()
            .gap_1()
            .rounded(px(6.0))
            .bg(p.danger_surface)
            .border_1()
            .border_color(p.danger)
            .child(h_flex().w_full().child(label))
            .child(div().text_xs().text_color(p.danger).child(prompt))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("{id_prefix}-disc-ok")))
                            .xsmall()
                            .danger()
                            .disabled(git.busy || target_res.is_empty())
                            .label(if is_untracked {
                                "Move to Trash"
                            } else {
                                "Discard"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if is_untracked {
                                    this.git.trash_untracked_files(
                                        &this.state,
                                        target_res.clone(),
                                        cx,
                                    );
                                } else {
                                    this.git.git_batch_mutate(
                                        &this.state,
                                        rid_ok.clone(),
                                        target_res.clone(),
                                        GitFileMutationAction::Discard,
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id_prefix}-disc-no")))
                            .xsmall()
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git.confirm_discard_folder = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
    }

    let mut actions = h_flex().gap_0p5().flex_shrink_0();
    match kind {
        ChangeGroupKind::Staged => {
            let rid_act = root_id.to_owned();
            actions = actions.child(
                Button::new(SharedString::from(format!("{id_prefix}-unstage")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .disabled(git.busy)
                    .icon(IconName::Minus)
                    .tooltip("Unstage Folder")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.git_batch_mutate(
                            &this.state,
                            rid_act.clone(),
                            all_resources.clone(),
                            GitFileMutationAction::Unstage,
                            cx,
                        );
                    })),
            );
        }
        ChangeGroupKind::UnstagedTracked => {
            let rid_act = root_id.to_owned();
            actions = actions.child(
                Button::new(SharedString::from(format!("{id_prefix}-stage")))
                    .xsmall()
                    .ghost()
                    .compact()
                    .disabled(git.busy)
                    .icon(IconName::Plus)
                    .tooltip("Stage Folder")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.git_batch_mutate(
                            &this.state,
                            rid_act.clone(),
                            all_resources.clone(),
                            GitFileMutationAction::Stage,
                            cx,
                        );
                    })),
            );
            if !safe_discard_resources.is_empty() {
                let fk = folder_key.clone();
                actions = actions.child(
                    Button::new(SharedString::from(format!("{id_prefix}-disc")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Undo2)
                        .tooltip("Discard Folder Changes")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.confirm_discard_folder = Some(fk.clone());
                            cx.notify();
                        })),
                );
            }
        }
        ChangeGroupKind::Untracked => {
            let rid_act = root_id.to_owned();
            let fk = folder_key.clone();
            actions = actions
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-stage")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Plus)
                        .tooltip("Stage Folder")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.git_batch_mutate(
                                &this.state,
                                rid_act.clone(),
                                all_resources.clone(),
                                GitFileMutationAction::Stage,
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{id_prefix}-trash")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(IconName::Delete)
                        .tooltip("Trash Folder Files")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.confirm_discard_folder = Some(fk.clone());
                            cx.notify();
                        })),
                );
        }
        ChangeGroupKind::Conflicts => {}
    }

    h_flex()
        .mx_1()
        .px_2()
        .h(px(26.0))
        .gap_1()
        .items_center()
        .rounded(px(6.0))
        .hover(move |s| s.bg(p.row_hover))
        .child(label)
        .child(actions)
        .into_any_element()
}
