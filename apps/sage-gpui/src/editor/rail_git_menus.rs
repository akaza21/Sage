//! Inline Branch Switcher / Creator and More Git Actions (Pull, Fetch, Push, Discard All, Recent Commits).

use gpui::{AnyElement, ClipboardItem, Context, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::RootRepositoryStatus;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::git_rules::{
    MAX_LOCAL_BRANCHES, admit_local_branch_name, current_local_branch, has_conflicts,
    is_safe_discard, visible_remotes,
};
use super::rail::EditorRail;
use super::rail_git::GitRailState;

pub(super) fn render_branch_drawer(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let current = current_local_branch(root.branch.as_deref());
    let query = git.branch_input.read(cx).value().trim().to_owned();
    let query_lower = query.to_ascii_lowercase();
    let dirty = !root.changes.is_empty() || root.changes_overflowed;
    let branches: Vec<&String> = root
        .branches
        .iter()
        .take(MAX_LOCAL_BRANCHES)
        .filter(|b| query_lower.is_empty() || b.to_ascii_lowercase().contains(&query_lower))
        .take(40)
        .collect();
    let can_create = admit_local_branch_name(&query) && !root.branches.iter().any(|b| b == &query);
    let rid_create = rid.clone();

    let mut box_el = popover_surface(&p).w(px(276.0)).p_2().gap_1p5().child(
        h_flex()
            .gap_1p5()
            .items_center()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(34.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.hairline_strong)
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(14.0))
                            .flex_shrink_0()
                            .text_color(p.text_muted),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&git.branch_input)
                                .small()
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true)
                                .text_size(px(13.0))
                                .p_0(),
                        ),
                    ),
            )
            .child(
                Button::new(("scm-br-create", root_idx))
                    .small()
                    .primary()
                    .disabled(git.busy || !can_create)
                    .icon(IconName::Plus)
                    .label("Create")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.create_branch(&this.state, rid_create.clone(), cx);
                    })),
            ),
    );

    if let Some((ref c_rid, ref target)) = git.branch_confirm_switch
        && c_rid == &rid
    {
        let (r_go, b_go) = (rid.clone(), target.clone());
        box_el = box_el.child(
            v_flex()
                .p_1p5()
                .gap_1()
                .rounded(px(6.0))
                .bg(p.danger_surface)
                .border_1()
                .border_color(p.warning)
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(format!("Switch to `{target}` with uncommitted changes?")),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(("scm-br-sw-ok", root_idx))
                                .xsmall()
                                .primary()
                                .disabled(git.busy)
                                .label("Switch")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.git.checkout_branch(
                                        &this.state,
                                        r_go.clone(),
                                        b_go.clone(),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new(("scm-br-sw-no", root_idx))
                                .xsmall()
                                .ghost()
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git.branch_confirm_switch = None;
                                    cx.notify();
                                })),
                        ),
                ),
        );
    }

    let mut list = v_flex().gap(px(1.0)).max_h(px(180.0));
    for (idx, name) in branches.into_iter().enumerate() {
        let is_cur = current == Some(name.as_str());
        let (r_sw, b_sw) = (rid.clone(), name.clone());
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("scm-br-{root_idx}-{idx}")))
                .h(px(24.0))
                .px_2()
                .gap_1p5()
                .items_center()
                .rounded(px(5.0))
                .when(is_cur, |d| d.bg(p.row_selected))
                .when(!is_cur && !git.busy, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if dirty {
                                this.git.branch_confirm_switch = Some((r_sw.clone(), b_sw.clone()));
                                cx.notify();
                            } else {
                                this.git.checkout_branch(
                                    &this.state,
                                    r_sw.clone(),
                                    b_sw.clone(),
                                    cx,
                                );
                            }
                        }))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(if is_cur {
                            p.text_primary
                        } else {
                            p.text_secondary
                        })
                        .truncate()
                        .child(name.clone()),
                )
                .when(is_cur, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(12.0))
                            .text_color(p.accent),
                    )
                }),
        );
    }
    box_el = box_el.child(list);
    if root.branches_truncated {
        box_el = box_el.child(
            div()
                .text_size(px(10.5))
                .text_color(p.text_muted)
                .child(format!("Branch list capped at {MAX_LOCAL_BRANCHES}.")),
        );
    }
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        format!("scm-branch-{rid}"),
        div().absolute().top_full().left(px(8.0)).mt(px(4.0)),
        box_el.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let open = this.git.branch_picker_root.take().is_some();
                if open {
                    this.git.branch_create_mode = false;
                    this.git.branch_confirm_switch = None;
                    cx.notify();
                }
                open
            })
        },
        cx,
    )
}

pub(super) fn render_more_drawer(
    git: &GitRailState,
    root_idx: usize,
    root: &RootRepositoryStatus,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    let rid = root.root_id.clone();
    let show_commits = git.recent_commits_root.as_deref() == Some(rid.as_str());
    let remotes = visible_remotes(&root.remotes);
    let can_remote = !git.busy && !root.truncated && !has_conflicts(root);
    let has_branch = current_local_branch(root.branch.as_deref()).is_some();
    let has_safe_discard = !root.truncated && root.changes.iter().any(is_safe_discard);

    let mut panel = popover_surface(&p).w(px(240.0)).p_2().gap_1();

    if show_commits {
        panel = panel.child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child("Recent commits"),
                )
                .child(
                    Button::new(("scm-commits-back", root_idx))
                        .xsmall()
                        .ghost()
                        .label("Back")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.recent_commits_root = None;
                            cx.notify();
                        })),
                ),
        );
        if root.recent_commits.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(p.text_muted)
                    .child("No commits yet."),
            );
        } else {
            for (idx, c) in root.recent_commits.iter().take(12).enumerate() {
                let short: String = c.sha.chars().take(7).collect();
                let full_sha = c.sha.clone();
                panel = panel.child(
                    h_flex()
                        .id(SharedString::from(format!("scm-rc-{root_idx}-{idx}")))
                        .px_1p5()
                        .py_0p5()
                        .gap_1p5()
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.row_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(full_sha.clone()));
                            this.state.update(cx, |st, cx| {
                                st.push_toast("Copied commit SHA.", false);
                                cx.notify();
                            });
                        }))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(p.accent_text)
                                .flex_shrink_0()
                                .child(short),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(p.text_secondary)
                                .truncate()
                                .child(c.subject.clone()),
                        ),
                );
            }
        }
    } else {
        let rid_pull = rid.clone();
        panel = panel.child(
            Button::new(("scm-m-pull", root_idx))
                .xsmall()
                .ghost()
                .w_full()
                .disabled(!can_remote || root.upstream.is_none())
                .label("Pull (Fast-Forward)")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.pull_root(&this.state, rid_pull.clone(), cx);
                })),
        );
        for (r_idx, remote) in remotes.into_iter().enumerate() {
            let (r_f, rem_f) = (rid.clone(), remote.clone());
            let (r_p, rem_p) = (rid.clone(), remote.clone());
            panel = panel.child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("scm-fetch-{root_idx}-{r_idx}")))
                            .xsmall()
                            .ghost()
                            .flex_1()
                            .disabled(!can_remote)
                            .label(format!("Fetch {remote}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.remote_transport(
                                    &this.state,
                                    r_f.clone(),
                                    rem_f.clone(),
                                    false,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scm-push-{root_idx}-{r_idx}")))
                            .xsmall()
                            .ghost()
                            .flex_1()
                            .disabled(!can_remote || !has_branch)
                            .label(format!("Push {remote}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.git.remote_transport(
                                    &this.state,
                                    r_p.clone(),
                                    rem_p.clone(),
                                    true,
                                    cx,
                                );
                            })),
                    ),
            );
        }
        if has_safe_discard {
            let rid_da = rid.clone();
            panel = panel.child(
                Button::new(("scm-m-discall", root_idx))
                    .xsmall()
                    .ghost()
                    .w_full()
                    .disabled(git.busy)
                    .label("Discard All Changes…")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.more_menu_root = None;
                        this.git.confirm_discard_all_root = Some(rid_da.clone());
                        cx.notify();
                    })),
            );
        }
        let rid_rc = rid.clone();
        panel = panel.child(
            Button::new(("scm-m-commits", root_idx))
                .xsmall()
                .ghost()
                .w_full()
                .label(format!("Recent Commits ({})", root.recent_commits.len()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.git.recent_commits_root = Some(rid_rc.clone());
                    cx.notify();
                })),
        );
    }
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        format!("scm-more-{rid}"),
        div().absolute().top_full().right(px(8.0)).mt(px(4.0)),
        panel.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let open = this.git.more_menu_root.take().is_some();
                if open {
                    this.git.recent_commits_root = None;
                    cx.notify();
                }
                open
            })
        },
        cx,
    )
}
