//! Commit box, sequence Continue/Abort bar, primary transport button, and collapsible change groups.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_domain::resource::ResourceRef;

use crate::theme::SagePalette;

use super::git_rules::{
    ExclusiveSequence, PrimaryTransport, can_commit_root, has_conflicts, is_safe_discard,
    primary_transport_action,
};
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_folder_rows::render_tree_group_body;
use super::rail_git_rows::{ChangeGroupKind, render_change_row};
use super::rail_git_tree::{ScmViewMode, format_group_count};

pub(super) fn render_commit_and_transport(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    seq: Option<ExclusiveSequence>,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let mut box_el = v_flex().p_2().gap_1p5();

    if let Some(active_seq) = seq {
        let conflicted = has_conflicts(root);
        let rid_cont = rid.clone();
        let rid_abort = rid.clone();
        let status_txt = if conflicted {
            format!("Resolve conflicts to continue {}.", active_seq.label())
        } else {
            format!("{} in progress.", active_seq.label())
        };
        box_el = box_el.child(
            v_flex()
                .p_1p5()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.accent_surface)
                .child(div().text_xs().text_color(p.text_primary).child(status_txt))
                .child(
                    h_flex()
                        .gap_1()
                        .when(active_seq != ExclusiveSequence::Merge, |r| {
                            r.child(
                                Button::new(("scm-seq-cont", root_idx))
                                    .xsmall()
                                    .primary()
                                    .disabled(git.busy || conflicted)
                                    .label(format!("Continue {}", active_seq.label()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git.continue_sequence(
                                            &this.state,
                                            rid_cont.clone(),
                                            active_seq,
                                            cx,
                                        );
                                    })),
                            )
                        })
                        .child(
                            Button::new(("scm-seq-abort", root_idx))
                                .xsmall()
                                .danger()
                                .disabled(git.busy)
                                .label(format!("Abort {}", active_seq.label()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git.abort_sequence(
                                        &this.state,
                                        rid_abort.clone(),
                                        active_seq,
                                        cx,
                                    );
                                })),
                        ),
                ),
        );
    }

    if let Some(inp) = git.commit_inputs.get(&rid) {
        let has_msg = !inp.read(cx).value().trim().is_empty();
        let ready = !git.busy && has_msg && can_commit_root(root);
        let rid_commit = rid.clone();
        let label = if git.committing {
            "Committing…"
        } else if seq == Some(ExclusiveSequence::Merge) {
            "Commit Merge"
        } else {
            "Commit"
        };
        box_el = box_el
            .child(
                h_flex()
                    .min_h(px(36.0))
                    .w_full()
                    .px(px(10.0))
                    .py(px(4.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.hairline_strong)
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(inp)
                                .small()
                                .appearance(false)
                                .bordered(false)
                                .text_size(px(13.0))
                                .p_0(),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .id(("scm-commit-btn", root_idx))
                    .h(px(32.0))
                    .w_full()
                    .rounded(px(8.0))
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .when(ready, |b| {
                        b.bg(p.accent)
                            .text_color(p.text_inverse)
                            .cursor_pointer()
                            .hover(move |s| s.opacity(0.92))
                    })
                    .when(!ready, |b| {
                        b.bg(p.row_selected)
                            .border_1()
                            .border_color(p.hairline_strong)
                            .text_color(p.text_secondary)
                            .when(!git.busy && has_msg, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(p.fill_soft))
                            })
                    })
                    .when(!git.busy && has_msg, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.git
                                .commit_root(&this.state, rid_commit.clone(), false, cx);
                        }))
                    })
                    .child(label),
            );
    }

    if git.confirm_smart_commit_root.as_deref() == Some(rid.as_str()) {
        let rid_sc = rid.clone();
        box_el = box_el.child(
            v_flex()
                .p_1p5()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline_strong)
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .child("No staged changes. Stage all and commit?"),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(("scm-smart-ok", root_idx))
                                .xsmall()
                                .primary()
                                .disabled(git.busy)
                                .label("Stage & Commit")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git.commit_root(&this.state, rid_sc.clone(), true, cx);
                                })),
                        )
                        .child(
                            Button::new(("scm-smart-no", root_idx))
                                .xsmall()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git.confirm_smart_commit_root = None;
                                    cx.notify();
                                })),
                        ),
                ),
        );
    }

    if let Some(transport) = primary_transport_action(root) {
        let rid_t = rid.clone();
        let (lbl, disabled) = match &transport {
            PrimaryTransport::Publish { remote } => (format!("Publish Branch ({remote})"), false),
            PrimaryTransport::Push { ahead, .. } => (format!("Push (↑{ahead})"), false),
            PrimaryTransport::Pull { behind } => (format!("Pull (↓{behind})"), false),
            PrimaryTransport::SyncDiverged { ahead, behind } => (
                format!("Diverged (↑{ahead} ↓{behind}) — sync manually"),
                true,
            ),
        };
        box_el = box_el.child(
            Button::new(("scm-transport", root_idx))
                .xsmall()
                .secondary()
                .w_full()
                .disabled(git.busy || disabled)
                .label(lbl)
                .on_click(cx.listener(move |this, _, _, cx| match &transport {
                    PrimaryTransport::Pull { .. } => {
                        this.git.pull_root(&this.state, rid_t.clone(), cx);
                    }
                    PrimaryTransport::Push { remote, .. }
                    | PrimaryTransport::Publish { remote } => {
                        this.git.remote_transport(
                            &this.state,
                            rid_t.clone(),
                            remote.clone(),
                            true,
                            cx,
                        );
                    }
                    PrimaryTransport::SyncDiverged { .. } => {}
                })),
        );
    }

    box_el.into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "Collapsible change group renderer"
)]
pub(super) fn render_group(
    git: &GitRailState,
    root_idx: usize,
    root_id: &str,
    group_key: &'static str,
    title: &str,
    kind: ChangeGroupKind,
    entries: &[&FileChange],
    total_count: usize,
    group_truncated: bool,
    view_mode: ScmViewMode,
    filter_active: bool,
    active_res: Option<&ResourceRef>,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let collapsed = git
        .collapsed_groups
        .contains(&(root_id.to_owned(), group_key));
    let rid_toggle = root_id.to_owned();
    let batch_resources: Vec<ResourceRef> = entries.iter().map(|c| c.resource.clone()).collect();
    let rid_batch = root_id.to_owned();
    let rid_disc = root_id.to_owned();
    let has_safe_discard =
        kind == ChangeGroupKind::UnstagedTracked && entries.iter().any(|c| is_safe_discard(c));

    let hdr = h_flex()
        .px_2()
        .h(px(24.0))
        .gap_1()
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .id(SharedString::from(format!(
                    "scm-grp-{root_idx}-{group_key}"
                )))
                .flex_1()
                .min_w_0()
                .gap_1()
                .items_center()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.toggle_group(rid_toggle.clone(), group_key, cx);
                }))
                .child(
                    Icon::new(if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(px(11.0))
                    .text_color(p.text_muted),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if kind == ChangeGroupKind::Conflicts {
                            p.danger
                        } else {
                            p.text_muted
                        })
                        .truncate()
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(p.row_selected)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if kind == ChangeGroupKind::Conflicts {
                            p.danger
                        } else {
                            p.text_secondary
                        })
                        .flex_shrink_0()
                        .child(format_group_count(
                            entries.len(),
                            total_count,
                            group_truncated,
                            filter_active,
                        )),
                ),
        )
        .child(
            h_flex()
                .gap_0p5()
                .flex_shrink_0()
                .when(has_safe_discard, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("scm-g-disc-{root_idx}")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .disabled(git.busy)
                            .icon(IconName::Undo2)
                            .tooltip("Discard All Changes")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.confirm_discard_all_root = Some(rid_disc.clone());
                                cx.notify();
                            })),
                    )
                })
                .when(kind != ChangeGroupKind::Conflicts, |row| {
                    let is_unstage = kind == ChangeGroupKind::Staged;
                    let (icon, tip, act) = if is_unstage {
                        (
                            IconName::Minus,
                            "Unstage All",
                            GitFileMutationAction::Unstage,
                        )
                    } else {
                        (IconName::Plus, "Stage All", GitFileMutationAction::Stage)
                    };
                    row.child(
                        Button::new(SharedString::from(format!(
                            "scm-g-act-{root_idx}-{group_key}"
                        )))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(git.busy)
                        .icon(icon)
                        .tooltip(tip)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git.git_batch_mutate(
                                &this.state,
                                rid_batch.clone(),
                                batch_resources.clone(),
                                act,
                                cx,
                            );
                        })),
                    )
                }),
        );

    let mut grp = v_flex().w_full().child(hdr);
    if !collapsed {
        if view_mode == ScmViewMode::Tree {
            grp = grp.children(render_tree_group_body(
                git,
                root_idx,
                root_id,
                group_key,
                kind,
                entries,
                filter_active,
                active_res,
                p,
                cx,
            ));
        } else {
            for (idx, ch) in entries.iter().enumerate() {
                grp = grp.child(render_change_row(
                    git, root_idx, group_key, idx, ch, kind, 0, active_res, p, cx,
                ));
            }
        }
    }
    grp.into_any_element()
}
