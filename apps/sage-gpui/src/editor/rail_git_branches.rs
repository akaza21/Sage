//! The branch list of a repository: find, switch, and create.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::RootRepositoryStatus;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::git_rules::{MAX_LOCAL_BRANCHES, admit_local_branch_name, current_local_branch};
use super::rail::EditorRail;
use super::rail_git::GitRailState;

pub(super) fn render_branch_drawer(
    git: &GitRailState,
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
                Button::new("scm-br-create")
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
                            Button::new("scm-br-sw-ok")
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
                            Button::new("scm-br-sw-no")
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
                .id(SharedString::from(format!("scm-br-{idx}")))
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
        div().absolute().top_full().mt(px(4.0)).when_else(
            git.bar_is_right,
            |menu| menu.right(px(8.0)),
            |menu| menu.left(px(8.0)),
        ),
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
